//! The borderless, transparent, always-on-top window.
//!
//! It lives on its own thread that does nothing but wait for messages. That way every key press is
//! timestamped the moment it arrives, no matter how busy or how slow the renderer is, and dragging
//! the window never stalls the game.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

#[derive(Clone, Debug)]
pub enum Input {
    /// Virtual-key code. `repeat` marks auto-repeat while a key is held.
    KeyDown {
        key: u16,
        repeat: bool,
        at: Instant,
    },
    KeyUp {
        key: u16,
        at: Instant,
    },
    Char(char),
    /// Client coordinates in physical pixels.
    MouseMove(i32, i32),
    MouseLeave,
    MouseDown(i32, i32),
    MouseUp(i32, i32),
    /// Another window took the mouse, for example with Alt+Tab in the middle of a drag.
    CaptureLost,
    Wheel(f32),
    Focus(bool),
    Dropped(Vec<PathBuf>),
    /// The global show/hide shortcut.
    Toggle,
    Close,
    /// Mouse input on one of the panes beside the window.
    Pane(usize, Box<Input>),
}

/// Panes that float beside the window: the line of light that opens into the menu.
pub const PANES: usize = 1;

/// Fixed so that pressing it during a call never collides with a Teams shortcut.
const TOGGLE_ID: i32 = 1;
/// Declared here because the bindings keep it in a module full of common controls.
const WM_MOUSELEAVE: u32 = 0x02a3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Cursor {
    Arrow,
    Hand,
    Move,
    /// ↔
    Horizontal,
    /// ↕
    Vertical,
    /// ⤡
    Falling,
    /// ⤢
    Rising,
    Text,
}

struct Shared {
    sender: Mutex<Sender<Input>>,
    wake: HANDLE,
    cursor: AtomicU32,
    /// Last known pointer position on the screen: x in the high half, y in the low one.
    pointer: AtomicU64,
}

// The event handle may be signalled from any thread.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

static SHARED: OnceLock<Shared> = OnceLock::new();

impl Shared {
    fn send(&self, input: Input) {
        let _ = self.sender.lock().unwrap().send(input);
        unsafe {
            let _ = SetEvent(self.wake);
        }
    }
}

/// Makes [`Window::wait`] return, from any thread.
pub fn wake() {
    if let Some(shared) = SHARED.get() {
        unsafe {
            let _ = SetEvent(shared.wake);
        }
    }
}

pub struct Window {
    pub hwnd: HWND,
    pub panes: [HWND; PANES],
    pub input: Receiver<Input>,
    wake: HANDLE,
}

pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

impl Window {
    /// `area` is x, y, width, height in physical pixels.
    pub fn open(title: &str, area: [i32; 4], topmost: bool) -> Result<Self> {
        let (sender, input) = channel();
        let wake = unsafe { CreateEventW(None, false, false, None)? };
        let shared = Shared {
            sender: Mutex::new(sender),
            wake,
            cursor: AtomicU32::new(0),
            pointer: AtomicU64::new(0),
        };
        if SHARED.set(shared).is_err() {
            panic!("only one window can be opened");
        }
        let title = HSTRING::from(title);
        let (ready, opened) = channel();
        std::thread::Builder::new()
            .name("window".into())
            .spawn(move || match unsafe { create(&title, area, topmost) } {
                Ok(windows) => {
                    let _ = ready.send(Ok(windows.map(|w| w.0 as isize)));
                    unsafe { pump() }
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                }
            })
            .expect("could not start the window thread");
        let [hwnd, panes @ ..] = opened
            .recv()
            .expect("the window thread always answers")?
            .map(|handle| HWND(handle as *mut _));
        Ok(Self { hwnd, panes, input, wake })
    }

    /// Waits for input, for `other` to be signalled, or for the timeout.
    /// Returns true when `other` was signalled.
    pub fn wait(&self, other: Option<HANDLE>, timeout_ms: Option<u32>) -> bool {
        let timeout = timeout_ms.unwrap_or(INFINITE);
        let result = match other {
            // The lowest signalled index wins, and a fast mouse signals `wake` all the time: `other`
            // goes first, or no frame would be drawn until the mouse rests.
            Some(other) => unsafe { WaitForMultipleObjects(&[other, self.wake], false, timeout) },
            None => unsafe { WaitForMultipleObjects(&[self.wake], false, timeout) },
        };
        other.is_some() && result == WAIT_OBJECT_0
    }

    pub fn area(&self) -> [i32; 4] {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        [r.left, r.top, r.right - r.left, r.bottom - r.top]
    }

    pub fn set_area(&self, [x, y, w, h]: [i32; 4]) {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, flags);
        }
    }

    /// Moves windows together, so that none trails behind the others. Without an area a window
    /// is hidden.
    pub fn arrange(&self, moves: &[(HWND, Option<[i32; 4]>)]) {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
        unsafe {
            let Ok(mut batch) = BeginDeferWindowPos(moves.len() as i32) else { return };
            for (hwnd, area) in moves {
                let [x, y, w, h] = area.unwrap_or_default();
                let flags = match area {
                    Some(_) if *hwnd == self.hwnd => flags,
                    Some(_) => flags | SWP_SHOWWINDOW,
                    None => flags | SWP_NOMOVE | SWP_NOSIZE | SWP_HIDEWINDOW,
                };
                match DeferWindowPos(batch, *hwnd, None, x, y, w, h, flags) {
                    Ok(next) => batch = next,
                    Err(_) => return,
                }
            }
            let _ = EndDeferWindowPos(batch);
        }
    }

    pub fn set_topmost(&self, topmost: bool) {
        let after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, flags);
        }
    }

    pub fn minimize(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
        }
    }

    pub fn restore(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn minimized(&self) -> bool {
        unsafe { IsIconic(self.hwnd).as_bool() }
    }

    pub fn focused(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    pub fn set_cursor(&self, cursor: Cursor) {
        if let Some(shared) = SHARED.get() {
            shared.cursor.store(cursor as u32, Ordering::Relaxed);
        }
    }

    /// Usable area (without the taskbar) of the monitor the window is on.
    pub fn work_area(&self) -> [i32; 4] {
        monitor_work_area(unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) })
    }

    /// Whether no taskbar reserves space: it is hidden, or replaced by a floating one that
    /// Windows knows nothing about.
    pub fn taskbar_floats(&self) -> bool {
        let monitor = unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) };
        let info = monitor_info(monitor);
        info.rcWork == info.rcMonitor
    }

    pub fn dpi_scale(&self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd) as f32 / 96.0 }
    }

    /// Asks for a folder; blocks, so call it from its own thread.
    pub fn pick_folder(title: &str) -> Option<PathBuf> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok();
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
            dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
            dialog.SetTitle(&HSTRING::from(title)).ok()?;
            dialog.Show(None).ok()?;
            let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let text = path.to_string().ok();
            CoTaskMemFree(Some(path.0 as *const _));
            text.map(PathBuf::from)
        }
    }
}

fn monitor_info(monitor: HMONITOR) -> MONITORINFO {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(monitor, &mut info);
    }
    info
}

fn monitor_work_area(monitor: HMONITOR) -> [i32; 4] {
    let r = monitor_info(monitor).rcWork;
    [r.left, r.top, r.right - r.left, r.bottom - r.top]
}

pub fn primary_work_area() -> [i32; 4] {
    monitor_work_area(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
}

/// Whether enough of the area is on a connected monitor to grab the window.
pub fn is_reachable([x, y, w, _]: [i32; 4]) -> bool {
    let grip = POINT { x: x + w / 2, y: y + 20 };
    unsafe { !MonitorFromPoint(grip, MONITOR_DEFAULTTONULL).is_invalid() }
}

/// Pointer position on the screen in physical pixels, as of the last mouse message.
pub fn cursor_position() -> (i32, i32) {
    let packed = SHARED.get().map_or(0, |s| s.pointer.load(Ordering::Relaxed));
    ((packed >> 32) as i32, packed as i32)
}

fn remember_pointer(shared: &Shared, hwnd: HWND, (x, y): (i32, i32)) {
    let mut p = POINT { x, y };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
    }
    let packed = (p.x as u32 as u64) << 32 | p.y as u32 as u64;
    shared.pointer.store(packed, Ordering::Relaxed);
}

/// Goes off after times that are too short for the timeouts of `Window::wait`.
pub struct Alarm(HANDLE);

impl Alarm {
    pub fn new() -> Option<Self> {
        let access = TIMER_ALL_ACCESS.0;
        let precise = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
        // Windows before 10 1803 only has the coarse kind.
        unsafe {
            CreateWaitableTimerExW(None, None, precise, access)
                .or_else(|_| CreateWaitableTimerExW(None, None, 0, access))
                .ok()
                .map(Self)
        }
    }

    /// Something to wait on that is signalled once `time` has passed.
    pub fn after(&self, time: Duration) -> Option<HANDLE> {
        // Negative times count from now, in steps of 100 ns.
        let time = -(time.as_nanos() as i64 / 100).max(1);
        unsafe { SetWaitableTimer(self.0, &time, 0, None, None, false).ok()? };
        Some(self.0)
    }
}

impl Drop for Alarm {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Human-readable name of a key in the user's keyboard layout.
pub fn key_name(key: u16) -> String {
    match key {
        0x20 => return "Space".into(),
        0xa0 => return "Left Shift".into(),
        0xa1 => return "Right Shift".into(),
        0xa2 => return "Left Ctrl".into(),
        0xa3 => return "Right Ctrl".into(),
        0x41..=0x5a | 0x30..=0x39 => return char::from(key as u8).into(),
        _ => {}
    }
    unsafe {
        let scan = MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC_EX);
        let extended = if scan & 0xe000 != 0 { 1 << 24 } else { 0 };
        let mut buffer = [0u16; 32];
        let n = GetKeyNameTextW(((scan & 0xff) << 16 | extended) as i32, &mut buffer);
        if n > 0 { String::from_utf16_lossy(&buffer[..n as usize]) } else { format!("#{key}") }
    }
}

unsafe fn create(
    title: &HSTRING,
    [x, y, w, h]: [i32; 4],
    topmost: bool,
) -> Result<[HWND; 1 + PANES]> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("ROSUWindow");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))
                .unwrap_or_default(),
            ..Default::default()
        });
        let topmost = if topmost { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW | topmost,
            class,
            title,
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        DragAcceptFiles(hwnd, true);
        // Another program may own the shortcut already; the app works fine without it.
        let modifiers = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
        let _ = RegisterHotKey(Some(hwnd), TOGGLE_ID, modifiers, u32::from(b'O'));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let class = w!("ROSUPane");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(pane_proc),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        let mut windows = [hwnd; 1 + PANES];
        for (i, pane) in windows[1..].iter_mut().enumerate() {
            // Owned by the main window: always in front of it, and minimised along with it.
            *pane = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | topmost,
                class,
                title,
                WS_POPUP,
                x,
                y,
                64,
                64,
                Some(hwnd),
                None,
                Some(instance),
                None,
            )?;
            SetWindowLongPtrW(*pane, GWLP_USERDATA, i as isize);
        }
        Ok(windows)
    }
}

unsafe fn pump() {
    unsafe {
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn apply_cursor(index: u32) {
    let name = match index {
        1 => IDC_HAND,
        2 => IDC_SIZEALL,
        3 => IDC_SIZEWE,
        4 => IDC_SIZENS,
        5 => IDC_SIZENWSE,
        6 => IDC_SIZENESW,
        7 => IDC_IBEAM,
        _ => IDC_ARROW,
    };
    unsafe {
        SetCursor(LoadCursorW(None, name).ok());
    }
}

fn client_point(l: LPARAM) -> (i32, i32) {
    ((l.0 & 0xffff) as i16 as i32, (l.0 >> 16 & 0xffff) as i16 as i32)
}

fn watch_leaving(hwnd: HWND) {
    unsafe {
        let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        });
    }
}

/// Panes only take the mouse; the keyboard stays with the main window.
unsafe extern "system" fn pane_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(shared) = SHARED.get() else {
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    };
    let index = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as usize;
    let send = |input| shared.send(Input::Pane(index, Box::new(input)));
    let (x, y) = client_point(l);
    match message {
        WM_MOUSEMOVE => {
            watch_leaving(hwnd);
            apply_cursor(shared.cursor.load(Ordering::Relaxed));
            send(Input::MouseMove(x, y));
        }
        WM_MOUSELEAVE => send(Input::MouseLeave),
        WM_LBUTTONDOWN => {
            unsafe {
                SetCapture(hwnd);
                if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                    let _ = SetForegroundWindow(owner);
                }
            }
            send(Input::MouseDown(x, y));
        }
        WM_LBUTTONUP => {
            send(Input::MouseUp(x, y));
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        WM_CAPTURECHANGED => send(Input::CaptureLost),
        WM_MOUSEWHEEL => {
            send(Input::Wheel(f32::from((w.0 >> 16) as i16) / WHEEL_DELTA as f32));
        }
        WM_SETCURSOR => {
            apply_cursor(shared.cursor.load(Ordering::Relaxed));
            return LRESULT(1);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => shared.send(Input::Close),
        WM_ERASEBKGND => return LRESULT(1),
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

unsafe extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let at = Instant::now();
    let Some(shared) = SHARED.get() else {
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    };
    let point = || client_point(l);
    // Shift, Ctrl and Alt arrive without saying which of the two it is.
    let key = match w.0 as u16 {
        0x10..=0x12 => {
            let scan = (l.0 >> 16 & 0xff) as u32;
            let extended = if l.0 & (1 << 24) != 0 { 0xe000 } else { 0 };
            unsafe { MapVirtualKeyW(scan | extended, MAPVK_VSC_TO_VK_EX) as u16 }
        }
        key => key,
    };
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let repeat = l.0 & (1 << 30) != 0;
            shared.send(Input::KeyDown { key, repeat, at });
            // Alt+F4 still has to close the window; F10 and Alt must not open a menu.
            if message == WM_SYSKEYDOWN && key == VK_F4.0 {
                return unsafe { DefWindowProcW(hwnd, message, w, l) };
            }
        }
        WM_KEYUP | WM_SYSKEYUP => shared.send(Input::KeyUp { key, at }),
        WM_CHAR => {
            // Characters outside the basic plane arrive in two halves; search does not need them.
            if let Some(c) = char::from_u32(w.0 as u32) {
                shared.send(Input::Char(c));
            }
        }
        WM_MOUSEMOVE => {
            let (x, y) = point();
            watch_leaving(hwnd);
            remember_pointer(shared, hwnd, (x, y));
            apply_cursor(shared.cursor.load(Ordering::Relaxed));
            shared.send(Input::MouseMove(x, y));
        }
        WM_MOUSELEAVE => shared.send(Input::MouseLeave),
        WM_LBUTTONDOWN => {
            let (x, y) = point();
            // Keeps a drag going when the pointer outruns the window.
            unsafe { SetCapture(hwnd) };
            remember_pointer(shared, hwnd, (x, y));
            shared.send(Input::MouseDown(x, y));
        }
        WM_LBUTTONUP => {
            let (x, y) = point();
            remember_pointer(shared, hwnd, (x, y));
            shared.send(Input::MouseUp(x, y));
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        WM_CAPTURECHANGED => shared.send(Input::CaptureLost),
        WM_MOUSEWHEEL => {
            shared.send(Input::Wheel(f32::from((w.0 >> 16) as i16) / WHEEL_DELTA as f32));
        }
        WM_SETCURSOR => {
            apply_cursor(shared.cursor.load(Ordering::Relaxed));
            return LRESULT(1);
        }
        WM_SETFOCUS => shared.send(Input::Focus(true)),
        WM_KILLFOCUS => shared.send(Input::Focus(false)),
        WM_HOTKEY if w.0 as i32 == TOGGLE_ID => shared.send(Input::Toggle),
        WM_DROPFILES => {
            let drop = HDROP(w.0 as *mut _);
            let mut files = Vec::new();
            unsafe {
                for i in 0..DragQueryFileW(drop, u32::MAX, None) {
                    let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                    let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                    files.push(PathBuf::from(String::from_utf16_lossy(&name[..n])));
                }
                DragFinish(drop);
            }
            shared.send(Input::Dropped(files));
        }
        // The app decides when to quit, so that settings are saved first.
        WM_CLOSE => shared.send(Input::Close),
        WM_ERASEBKGND => return LRESULT(1),
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

pub fn show_error(text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("ROSU"), MB_OK | MB_ICONERROR);
    }
}

/// Shows a page in the browser. Takes a moment, so not for the thread of the window.
pub fn open_page(address: &'static str) {
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let address = HSTRING::from(address);
        ShellExecuteW(None, w!("open"), &address, None, None, SW_SHOWNORMAL);
        if started {
            CoUninitialize();
        }
    }
}
