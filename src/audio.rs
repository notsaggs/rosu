//! Audio decoding, mixing and output.
//!
//! Output goes straight to WASAPI instead of through a cross-platform crate for two reasons: the
//! game clock needs to know exactly which sample is being heard, and the session has to opt out of
//! "ducking", or Windows would turn the song down every time a voice call is active.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::library::read_limited;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject,
};
use windows::core::{Interface, w};

/// Decoded audio, always stereo.
pub struct Pcm {
    pub rate: u32,
    pub frames: Vec<[i16; 2]>,
}

/// An hour and a half at 48 kHz, which takes about a gigabyte. Longer songs end there: a small
/// file of silence could go on for days.
const MAX_FRAMES: usize = 48_000 * 60 * 90;

impl Pcm {
    pub fn decode(path: &Path) -> Result<Self, String> {
        let bytes = read_limited(path, 1 << 30).map_err(|e| e.to_string())?;
        Self::decode_bytes(bytes, path.extension().and_then(|e| e.to_str()))
    }

    pub fn decode_bytes(bytes: Vec<u8>, extension: Option<&str>) -> Result<Self, String> {
        use symphonia::core::codecs::audio::AudioDecoderOptions;
        use symphonia::core::errors::Error;
        use symphonia::core::formats::{TrackType, probe::Hint};
        use symphonia::core::io::MediaSourceStream;

        let text = |e: Error| e.to_string();
        let stream =
            MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = extension {
            hint.with_extension(ext);
        }
        let mut format = symphonia::default::get_probe()
            .probe(&hint, stream, Default::default(), Default::default())
            .map_err(text)?;
        let track = format.default_track(TrackType::Audio).ok_or("no audio track")?;
        let id = track.id;
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("no audio codec")?;
        let mut decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(text)?;

        let mut pcm = Pcm { rate: 0, frames: Vec::new() };
        let mut samples: Vec<i16> = Vec::new();
        // A damaged file ends early instead of failing: whatever decoded is still playable.
        while let Ok(Some(packet)) = format.next_packet() {
            if packet.track_id != id {
                continue;
            }
            let buffer = match decoder.decode(&packet) {
                Ok(buffer) => buffer,
                Err(Error::DecodeError(_)) => continue,
                Err(_) => break,
            };
            if buffer.frames() == 0 {
                continue;
            }
            pcm.rate = buffer.spec().rate();
            buffer.copy_to_vec_interleaved(&mut samples);
            match samples.len() / buffer.frames() {
                0 => break,
                1 => pcm.frames.extend(samples.iter().map(|s| [*s, *s])),
                n => pcm.frames.extend(samples.chunks_exact(n).map(|c| [c[0], c[1]])),
            }
            if pcm.frames.len() > MAX_FRAMES {
                break;
            }
        }
        // The rate divides later on, and a damaged file can claim anything.
        let sound = !pcm.frames.is_empty() && (1_000..=768_000).contains(&pcm.rate);
        if sound { Ok(pcm) } else { Err("no audio decoded".into()) }
    }

    pub fn duration_ms(&self) -> f64 {
        self.frames.len() as f64 * 1000.0 / f64::from(self.rate)
    }

    /// Four-point interpolation; anything outside the recording is silence.
    fn sample(&self, position: f64) -> [f32; 2] {
        let base = position.floor();
        let t = (position - base) as f32;
        let i = base as i64;
        if i < -2 || i > self.frames.len() as i64 {
            return [0.0; 2];
        }
        let at = |k: i64| {
            usize::try_from(i + k).ok().and_then(|k| self.frames.get(k)).copied().unwrap_or([0; 2])
        };
        let (a, b, c, d) = (at(-1), at(0), at(1), at(2));
        std::array::from_fn(|ch| {
            let [a, b, c, d] = [a, b, c, d].map(|f| f32::from(f[ch]) / 32768.0);
            let c1 = 0.5 * (c - a);
            let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
            let c3 = 0.5 * (d - a) + 1.5 * (b - c);
            ((c3 * t + c2) * t + c1) * t + b
        })
    }
}

enum Command {
    Play { id: u64, track: Arc<Pcm>, at_ms: f64, fade_ms: f32 },
    Pause(bool),
    Stop,
    Sample { pcm: Arc<Pcm>, volume: f32 },
    Volume { music: f32, effects: f32 },
}

struct Track {
    id: u64,
    pcm: Arc<Pcm>,
    /// In source frames; negative during the lead-in.
    position: f64,
    paused: bool,
}

struct Voice {
    pcm: Arc<Pcm>,
    position: f64,
    volume: f32,
}

const MAX_VOICES: usize = 48;

struct Mixer {
    commands: Receiver<Command>,
    track: Option<Track>,
    voices: Vec<Voice>,
    music_volume: f32,
    effects_volume: f32,
    /// Ramps towards 1 so that starting and resuming never click.
    fade: f32,
    fade_step: f32,
    closed: bool,
}

impl Mixer {
    fn new(commands: Receiver<Command>) -> Self {
        Self {
            commands,
            track: None,
            voices: Vec::new(),
            music_volume: 0.5,
            effects_volume: 0.5,
            fade: 1.0,
            fade_step: 1.0,
            closed: false,
        }
    }

    fn run_commands(&mut self) {
        loop {
            match self.commands.try_recv() {
                Ok(Command::Play { id, track, at_ms, fade_ms }) => {
                    let position = at_ms * f64::from(track.rate) / 1000.0;
                    self.fade = 0.0;
                    self.fade_step = 1.0 / (fade_ms.max(5.0) * 48.0);
                    self.track = Some(Track { id, pcm: track, position, paused: false });
                }
                Ok(Command::Pause(paused)) => {
                    if let Some(track) = &mut self.track {
                        track.paused = paused;
                    }
                }
                Ok(Command::Stop) => self.track = None,
                Ok(Command::Sample { pcm, volume }) => {
                    if self.voices.len() >= MAX_VOICES {
                        self.voices.remove(0);
                    }
                    self.voices.push(Voice { pcm, position: 0.0, volume });
                }
                Ok(Command::Volume { music, effects }) => {
                    self.music_volume = music;
                    self.effects_volume = effects;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.closed = true;
                    return;
                }
            }
        }
    }

    /// Fills interleaved float output and advances everything by that much time.
    fn fill(&mut self, out: &mut [f32], channels: usize, rate: u32) {
        out.fill(0.0);
        let rate = f64::from(rate);
        if let Some(track) = self.track.as_mut().filter(|t| !t.paused) {
            let step = f64::from(track.pcm.rate) / rate;
            for frame in out.chunks_exact_mut(channels) {
                self.fade = (self.fade + self.fade_step).min(1.0);
                put(frame, track.pcm.sample(track.position), self.music_volume * self.fade);
                track.position += step;
            }
        }
        for voice in &mut self.voices {
            let step = f64::from(voice.pcm.rate) / rate;
            for frame in out.chunks_exact_mut(channels) {
                put(frame, voice.pcm.sample(voice.position), self.effects_volume * voice.volume);
                voice.position += step;
            }
        }
        self.voices.retain(|v| v.position < v.pcm.frames.len() as f64);
        for sample in out {
            *sample = sample.clamp(-1.0, 1.0);
        }
    }

    /// Song state at the write position, to be corrected by the output latency.
    fn clock(&self, latency_ms: f64, at: Instant) -> Clock {
        match &self.track {
            None => Clock { id: 0, position_ms: 0.0, at, running: false },
            Some(t) => Clock {
                id: t.id,
                position_ms: t.position * 1000.0 / f64::from(t.pcm.rate)
                    - if t.paused { 0.0 } else { latency_ms },
                at,
                running: !t.paused,
            },
        }
    }
}

fn put(frame: &mut [f32], sample: [f32; 2], volume: f32) {
    match frame {
        [mono] => *mono += (sample[0] + sample[1]) * 0.5 * volume,
        [left, right, ..] => {
            *left += sample[0] * volume;
            *right += sample[1] * volume;
        }
        [] => {}
    }
}

/// Which song position was audible at a given instant.
#[derive(Clone, Copy)]
struct Clock {
    id: u64,
    position_ms: f64,
    at: Instant,
    running: bool,
}

/// Handle to the audio thread, which stops when this is dropped.
pub struct Audio {
    commands: Sender<Command>,
    clock: Arc<Mutex<Clock>>,
    last_id: u64,
}

impl Audio {
    pub fn start() -> Self {
        let (commands, receiver) = channel();
        let idle = Clock { id: 0, position_ms: 0.0, at: Instant::now(), running: false };
        let clock = Arc::new(Mutex::new(idle));
        let shared = clock.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || run(Mixer::new(receiver), &shared))
            .expect("could not start the audio thread");
        Self { commands, clock, last_id: 0 }
    }

    fn send(&self, command: Command) {
        // The thread only ends when `self` is dropped, so this cannot fail in practice.
        let _ = self.commands.send(command);
    }

    /// Replaces the current track. `at_ms` may be negative for a silent lead-in.
    /// The returned id is what [`Audio::position`] expects.
    pub fn play(&mut self, track: Arc<Pcm>, at_ms: f64, fade_ms: f32) -> u64 {
        self.last_id += 1;
        self.send(Command::Play { id: self.last_id, track, at_ms, fade_ms });
        self.last_id
    }

    pub fn pause(&self, paused: bool) {
        self.send(Command::Pause(paused));
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    pub fn sample(&self, pcm: Arc<Pcm>, volume: f32) {
        self.send(Command::Sample { pcm, volume });
    }

    pub fn set_volume(&self, music: f32, effects: f32) {
        // Squared so that the slider feels even to the ear.
        self.send(Command::Volume { music: music * music, effects: effects * effects });
    }

    /// The song position being heard at `now`, or `None` until that track has started.
    pub fn position(&self, id: u64, now: Instant) -> Option<f64> {
        let clock = *self.clock.lock().unwrap();
        if clock.id != id {
            return None;
        }
        if !clock.running {
            return Some(clock.position_ms);
        }
        let ahead = now.saturating_duration_since(clock.at).as_secs_f64();
        let behind = clock.at.saturating_duration_since(now).as_secs_f64();
        Some(clock.position_ms + (ahead - behind) * 1000.0)
    }
}

fn run(mut mixer: Mixer, clock: &Mutex<Clock>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
        let mut index = 0;
        let _ = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index);
    }
    while !mixer.closed {
        // Fails when there is no output device or it was unplugged. Keep time silently and retry,
        // so that losing a headset mid-song does not freeze the game.
        if run_device(&mut mixer, clock).is_err() {
            run_silent(&mut mixer, clock, Duration::from_millis(1000));
        }
    }
}

fn run_silent(mixer: &mut Mixer, clock: &Mutex<Clock>, duration: Duration) {
    let start = Instant::now();
    let mut done = 0;
    while start.elapsed() < duration && !mixer.closed {
        std::thread::sleep(Duration::from_millis(10));
        mixer.run_commands();
        let due = (start.elapsed().as_secs_f64() * 48_000.0) as usize;
        mixer.fill(&mut vec![0.0; (due - done) * 2], 2, 48_000);
        done = due;
        *clock.lock().unwrap() = mixer.clock(0.0, Instant::now());
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct MixFormat(*mut WAVEFORMATEX);

impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) }
    }
}

fn device_id(device: &IMMDevice) -> windows::core::Result<String> {
    unsafe {
        let id = device.GetId()?;
        let text = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text)
    }
}

/// Plays through the default device until it changes, disappears or the app quits.
fn run_device(mixer: &mut Mixer, clock: &Mutex<Clock>) -> windows::core::Result<()> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id = device_id(&device)?;
        let client: IAudioClient3 = device.Activate(CLSCTX_ALL, None)?;
        client.SetClientProperties(&AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            eCategory: AudioCategory_GameMedia,
            ..Default::default()
        })?;

        // Shared mode always mixes in 32-bit float.
        let format = MixFormat(client.GetMixFormat()?);
        if (*format.0).wBitsPerSample != 32 {
            // Writing floats into anything smaller would run past the end of the buffer.
            return Err(windows::core::Error::from(AUDCLNT_E_UNSUPPORTED_FORMAT));
        }
        let (rate, channels) = ((*format.0).nSamplesPerSec, usize::from((*format.0).nChannels));
        let (mut default, mut unit, mut min, mut max) = (0, 0, 0, 0);
        client.GetSharedModeEnginePeriod(format.0, &mut default, &mut unit, &mut min, &mut max)?;
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        client.InitializeSharedAudioStream(flags, min, format.0, None)?;

        let event = Event(CreateEventW(None, false, false, None)?);
        client.SetEventHandle(event.0)?;
        if let Ok(session) = client.GetService::<IAudioSessionControl>()
            && let Ok(session) = session.cast::<IAudioSessionControl2>()
        {
            let _ = session.SetDuckingPreference(true);
        }
        let render: IAudioRenderClient = client.GetService()?;
        let position: IAudioClock = client.GetService()?;
        let frequency = position.GetFrequency()? as f64;
        let mut qpc_frequency = 0;
        QueryPerformanceFrequency(&mut qpc_frequency)?;

        let capacity = client.GetBufferSize()?;
        // Two periods, but never less than 6 ms: enough to survive a busy CPU, still tight.
        let target = (min * 2).max(rate * 6 / 1000).min(capacity);
        let mut written = 0u64;
        let mut last_check = Instant::now();
        let mut started = false;

        loop {
            mixer.run_commands();
            if mixer.closed {
                let _ = client.Stop();
                return Ok(());
            }
            let frames = target.saturating_sub(client.GetCurrentPadding()?);
            if frames > 0 {
                let data = render.GetBuffer(frames)?;
                let out = std::slice::from_raw_parts_mut(data.cast(), frames as usize * channels);
                mixer.fill(out, channels, rate);
                render.ReleaseBuffer(frames, 0)?;
                written += u64::from(frames);
            }
            if !started {
                client.Start()?;
                started = true;
            }

            let (mut played, mut played_at, mut qpc) = (0u64, 0u64, 0i64);
            position.GetPosition(&mut played, Some(&mut played_at))?;
            QueryPerformanceCounter(&mut qpc)?;
            let now = Instant::now();
            // `played_at` is in 100 ns units of the same counter that `Instant` uses.
            let age_ms = (qpc as f64 / qpc_frequency as f64 - played_at as f64 / 1e7) * 1000.0;
            let played_ms = played as f64 / frequency * 1000.0 + age_ms.clamp(0.0, 50.0);
            let latency = written as f64 * 1000.0 / f64::from(rate) - played_ms;
            *clock.lock().unwrap() = mixer.clock(latency.clamp(0.0, 500.0), now);

            if WaitForSingleObject(event.0, 500).0 != 0 {
                return Err(windows::core::Error::from(AUDCLNT_E_DEVICE_INVALIDATED));
            }
            if last_check.elapsed() > Duration::from_secs(1) {
                last_check = Instant::now();
                let current = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
                if device_id(&current)? != id {
                    return Ok(());
                }
            }
        }
    }
}

/// Built-in hit sound, synthesised so that nothing has to be bundled or borrowed.
pub fn builtin_hit() -> Pcm {
    const RATE: u32 = 48_000;
    let (length_ms, tone, noise, decay) = (45, 950.0f32, 0.22, 110.0);
    let mut seed = 0x2545_f491u32;
    let frames = (0..RATE * length_ms / 1000)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let hiss = (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * noise;
            let wave = (t * tone * std::f32::consts::TAU).sin() * 0.45;
            // Half a millisecond of attack avoids a click.
            let envelope = (-t * decay).exp() * (t * 2000.0).min(1.0);
            let v = ((wave + hiss) * envelope * 32767.0) as i16;
            [v, v]
        })
        .collect();
    Pcm { rate: RATE, frames }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_with_lead_in_and_resampling() {
        let (tx, rx) = channel();
        let mut mixer = Mixer::new(rx);
        let track = Arc::new(Pcm { rate: 24_000, frames: vec![[16_384, 16_384]; 24_000] });
        tx.send(Command::Volume { music: 1.0, effects: 1.0 }).unwrap();
        tx.send(Command::Play { id: 7, track, at_ms: -100.0, fade_ms: 0.0 }).unwrap();
        mixer.run_commands();
        let mut out = vec![0.0; 9_600 * 2];
        mixer.fill(&mut out, 2, 48_000);
        // 100 ms of silence at 48 kHz, then the signal at half scale.
        assert!(out[..4_790 * 2].iter().all(|s| *s == 0.0));
        assert!((out[4_900 * 2] - 0.5).abs() < 1e-3);
        let clock = mixer.clock(10.0, Instant::now());
        assert_eq!(clock.id, 7);
        assert!((clock.position_ms - 90.0).abs() < 1e-6);
    }

    #[test]
    fn voices_end() {
        let (tx, rx) = channel();
        let mut mixer = Mixer::new(rx);
        let pcm = Arc::new(builtin_hit());
        tx.send(Command::Sample { pcm, volume: 1.0 }).unwrap();
        mixer.run_commands();
        let mut out = vec![0.0; 4_800 * 2];
        mixer.fill(&mut out, 2, 48_000);
        assert!(out.iter().any(|s| s.abs() > 0.01));
        assert!(mixer.voices.is_empty());
    }
}
