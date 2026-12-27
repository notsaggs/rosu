//! Shows in Discord what is being played.
//!
//! Discord listens on a named pipe on this computer, and passes on what it is told to whoever may
//! see the player's activity. Nothing here uses the network. Talking to it happens on a thread of
//! its own, so that a slow or missing Discord never holds up a song.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The application "ROSU" on Discord's developer site. Public: every presence carries it.
const APP: &str = "1586772182334177523";
const PIPE: &str = r"\\.\pipe\discord-ipc-";
/// The moving logo. Discord fetches pictures itself, and only those from the web can move.
const LOGO: &str = "https://raw.githubusercontent.com/notsaggs/rosu/main/docs/discord.gif";
const HOME: &str = "https://github.com/notsaggs/rosu";

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// Discord takes five updates every twenty seconds.
const UPDATES: usize = 5;
const WINDOW: Duration = Duration::from_secs(20);
/// How often to look for Discord, and to check that it is still there.
const LOOK: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Presence {
    pub details: String,
    pub state: String,
    /// Said by the picture when the mouse is over it.
    pub about: String,
    /// When it began and will end, in milliseconds since 1970.
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// Number of the beatmap set on osu!'s site, for its cover and a link.
    pub set: Option<i64>,
}

impl Presence {
    /// The same thing, except for the clock being read at another moment.
    pub fn same(&self, other: &Self) -> bool {
        let near = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() < 1500,
            (a, b) => a == b,
        };
        near(self.start, other.start)
            && near(self.end, other.end)
            && Self { start: None, end: None, ..self.clone() }
                == Self { start: None, end: None, ..other.clone() }
    }

    fn activity(&self) -> Value {
        let mut buttons = Vec::new();
        let mut assets = json!({ "large_image": LOGO, "large_text": fit(&self.about) });
        if let Some(set) = self.set {
            assets["large_image"] =
                format!("https://assets.ppy.sh/beatmaps/{set}/covers/list@2x.jpg").into();
            assets["small_image"] = LOGO.into();
            assets["small_text"] = "ROSU".into();
            let map = format!("https://osu.ppy.sh/beatmapsets/{set}");
            buttons.push(json!({ "label": "See the map", "url": map }));
        }
        buttons.push(json!({ "label": "Get ROSU", "url": HOME }));
        let mut activity = json!({
            "type": 0,
            "details": fit(&self.details),
            "state": fit(&self.state),
            "assets": assets,
            "buttons": buttons,
        });
        if let Some(start) = self.start {
            activity["timestamps"] = json!({ "start": start });
            if let Some(end) = self.end {
                activity["timestamps"]["end"] = end.into();
            }
        }
        activity
    }
}

/// Discord refuses texts of less than 2 or more than 128 characters.
fn fit(text: &str) -> String {
    let count = text.chars().count();
    if count > 128 {
        return text.chars().take(127).chain(['…']).collect();
    }
    let missing = 2_usize.saturating_sub(count);
    text.chars().chain(std::iter::repeat_n('\u{2800}', missing)).collect()
}

pub struct Discord {
    wanted: Sender<Option<Presence>>,
    last: Option<Presence>,
}

impl Discord {
    /// `None` when there is no application to speak for.
    pub fn start() -> Option<Self> {
        (!APP.is_empty()).then(|| Self::with(PIPE.into(), APP.into(), LOOK))
    }

    fn with(pipe: String, app: String, every: Duration) -> Self {
        let (wanted, orders) = channel();
        let _ = std::thread::Builder::new()
            .name("discord".into())
            .spawn(move || run(&orders, &pipe, &app, every));
        Self { wanted, last: None }
    }

    /// Shows this from now on, or nothing at all.
    pub fn show(&mut self, presence: Option<Presence>) {
        let same = match (&self.last, &presence) {
            (Some(a), Some(b)) => a.same(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            self.last = presence.clone();
            let _ = self.wanted.send(presence);
        }
    }
}

fn run(orders: &Receiver<Option<Presence>>, pipe: &str, app: &str, every: Duration) {
    let mut wanted: Option<Presence> = None;
    let mut line: Option<File> = None;
    // Whether Discord shows something else than what is wanted.
    let mut stale = false;
    let mut look = Instant::now();
    let mut sent: VecDeque<Instant> = VecDeque::new();
    loop {
        let now = Instant::now();
        while sent.front().is_some_and(|at| now.duration_since(*at) >= WINDOW) {
            sent.pop_front();
        }
        let pause = match (&line, stale) {
            // Of several changes in a short time only the last one counts.
            (Some(_), true) if sent.len() >= UPDATES => WINDOW - now.duration_since(sent[0]),
            (Some(_), true) => Duration::ZERO,
            _ => look.saturating_duration_since(now),
        };
        match orders.recv_timeout(pause) {
            Ok(presence) => {
                if wanted.is_none() {
                    // The first thing to say does not wait for the next look.
                    look = Instant::now();
                }
                wanted = presence;
                stale = true;
                if wanted.is_none() {
                    // Hanging up clears it at once.
                    line = None;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let Some(presence) = &wanted else {
            look = Instant::now() + every;
            continue;
        };
        if line.is_none() {
            line = connect(pipe, app);
            stale = true;
            look = Instant::now() + every;
        }
        let Some(open) = &mut line else { continue };
        let result = if stale {
            sent.push_back(Instant::now());
            let args = json!({ "pid": std::process::id(), "activity": presence.activity() });
            let order = json!({ "cmd": "SET_ACTIVITY", "args": args, "nonce": "rosu" });
            ask(open, FRAME, &order)
        } else {
            look = Instant::now() + every;
            ask(open, PING, &json!({}))
        };
        match result {
            Ok(_) => stale = false,
            Err(_) => {
                line = None;
                look = Instant::now() + every;
            }
        }
    }
}

/// Several versions of Discord can be open, each with a pipe of its own.
fn connect(pipe: &str, app: &str) -> Option<File> {
    // Whoever is at the other end may know who is calling, but not act in their name.
    const IDENTIFICATION: u32 = 1 << 16;
    (0..10).find_map(|i| {
        let mut options = OpenOptions::new();
        options.read(true).write(true).security_qos_flags(IDENTIFICATION);
        let mut line = options.open(format!("{pipe}{i}")).ok()?;
        ask(&mut line, HANDSHAKE, &json!({ "v": 1, "client_id": app })).ok()?;
        Some(line)
    })
}

/// Sends a message and waits for the answer to it.
fn ask(line: &mut File, kind: u32, message: &Value) -> io::Result<Value> {
    write(line, kind, message.to_string().as_bytes())?;
    loop {
        let (answer, body) = read(line)?;
        match answer {
            PING => write(line, PONG, &body)?,
            CLOSE => return Err(io::ErrorKind::ConnectionAborted.into()),
            _ => return Ok(serde_json::from_slice(&body).unwrap_or_default()),
        }
    }
}

fn write(line: &mut File, kind: u32, body: &[u8]) -> io::Result<()> {
    // In one piece, as Discord may read the head and the body together.
    let mut message = Vec::with_capacity(8 + body.len());
    message.extend(kind.to_le_bytes());
    message.extend((body.len() as u32).to_le_bytes());
    message.extend(body);
    line.write_all(&message)
}

fn read(line: &mut File) -> io::Result<(u32, Vec<u8>)> {
    let mut head = [0; 8];
    line.read_exact(&mut head)?;
    let [kind, length] = [0, 4].map(|i| u32::from_le_bytes(head[i..i + 4].try_into().unwrap()));
    if length > 1 << 20 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length as usize];
    line.read_exact(&mut body)?;
    Ok((kind, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_fit_what_discord_takes() {
        assert_eq!(fit("Aoi - Song"), "Aoi - Song");
        assert_eq!(fit("♪").chars().count(), 2);
        assert_eq!(fit(&"あ".repeat(300)).chars().count(), 128);
    }

    #[test]
    fn songs_have_their_cover_and_the_menu_has_the_logo() {
        let menu = Presence::default().activity();
        assert_eq!(menu["assets"]["large_image"], LOGO);
        assert_eq!(menu["buttons"].as_array().unwrap().len(), 1);
        assert!(menu.get("timestamps").is_none());

        let song =
            Presence { set: Some(39804), start: Some(1), end: Some(2), ..Default::default() };
        let activity = song.activity();
        assert!(activity["assets"]["large_image"].as_str().unwrap().contains("/39804/"));
        assert_eq!(activity["assets"]["small_image"], LOGO);
        assert_eq!(activity["timestamps"], json!({ "start": 1, "end": 2 }));
        // A clock read a moment later is no news; a jump in the song is.
        assert!(song.same(&Presence { start: Some(900), end: Some(901), ..song.clone() }));
        assert!(!song.same(&Presence { start: Some(9000), end: Some(9001), ..song.clone() }));
        assert!(!song.same(&Presence { state: "Paused".into(), ..song.clone() }));
    }

    /// Plays the part of Discord: takes one caller, answers `answers` times and hangs up.
    fn answer(name: &str, answers: usize) -> Vec<(u32, Value)> {
        use std::os::windows::io::FromRawHandle;
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::*;
        use windows::core::HSTRING;
        let name = HSTRING::from(format!("{name}0"));
        let mut line = unsafe {
            let pipe =
                CreateNamedPipeW(&name, PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE, 1, 4096, 4096, 0, None);
            let _ = ConnectNamedPipe(pipe, None);
            File::from_raw_handle(pipe.0)
        };
        let mut heard = Vec::new();
        for _ in 0..answers {
            let Ok((kind, body)) = read(&mut line) else { break };
            heard.push((kind, serde_json::from_slice(&body).unwrap()));
            // Discord may ask whether the caller is still there before it answers.
            write(&mut line, PING, b"{}").unwrap();
            assert_eq!(read(&mut line).unwrap().0, PONG);
            write(&mut line, if kind == PING { PONG } else { FRAME }, b"{}").unwrap();
        }
        heard
    }

    #[test]
    fn tells_discord_and_finds_it_again() {
        let pipe = format!(r"\\.\pipe\rosu-test-{}-", std::process::id());
        let name = pipe.clone();
        let begin = Instant::now();
        let server = std::thread::spawn(move || {
            let first = answer(&name, 2);
            (begin.elapsed(), first, answer(&name, 3))
        });
        let mut discord = Discord::with(pipe, "123".into(), Duration::from_millis(800));
        // As in the app, which has nothing to say yet when it starts.
        std::thread::sleep(Duration::from_millis(100));
        discord.show(Some(Presence { details: "Aoi - Song".into(), ..Default::default() }));
        let (took, first, second) = server.join().unwrap();
        assert!(took < Duration::from_millis(600), "called Discord after {took:?}");
        let kinds = |heard: &[(u32, Value)]| heard.iter().map(|(k, _)| *k).collect::<Vec<_>>();
        assert_eq!(kinds(&first), [HANDSHAKE, FRAME]);
        assert_eq!(first[0].1, json!({ "v": 1, "client_id": "123" }));
        assert_eq!(first[1].1["args"]["activity"]["details"], "Aoi - Song");
        // Discord was closed and opened again, and is told once more.
        assert_eq!(kinds(&second), [HANDSHAKE, FRAME, PING]);
        assert_eq!(second[1].1, first[1].1);
    }
}
