//! The few Win32 calls dropflash needs, declared by hand rather than adding a
//! bindings crate for a handful of functions. Windows only. (The tray icon's
//! own calls live in `tray.rs`.)

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::ptr::null_mut;

type Handle = *mut c_void;
const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

const PIPE_ACCESS_INBOUND: u32 = 0x1;
const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
const PIPE_TYPE_BYTE_WAIT: u32 = 0x0;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x8;
const PIPE_UNLIMITED_INSTANCES: u32 = 255;
const ERROR_PIPE_CONNECTED: i32 = 535;
const ERROR_NO_DATA: i32 = 232;
pub const ERROR_ACCESS_DENIED: i32 = 5;
const MONITOR_DEFAULTTONULL: u32 = 0;
const MONITOR_DEFAULTTOPRIMARY: u32 = 1;

/// A rectangle in physical screen pixels.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MonitorInfo {
    cb_size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        pipe_mode: u32,
        max_instances: u32,
        out_buffer: u32,
        in_buffer: u32,
        default_timeout_ms: u32,
        security: *mut c_void,
    ) -> Handle;
    fn ConnectNamedPipe(pipe: Handle, overlapped: *mut c_void) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn AllowSetForegroundWindow(process_id: u32) -> i32;
    fn MonitorFromPoint(pt: Point, flags: u32) -> *mut c_void;
    fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    fn GetCursorPos(p: *mut Point) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn FindWindowExW(parent: Handle, after: Handle, class: *const u16, title: *const u16) -> Handle;
    fn GetWindowThreadProcessId(hwnd: Handle, pid: *mut u32) -> u32;
    fn SetWindowPos(hwnd: Handle, after: Handle, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: *mut c_void, kind: u32, dpi_x: *mut u32, dpi_y: *mut u32) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegSetKeyValueW(key: Handle, subkey: *const u16, value: *const u16, kind: u32, data: *const c_void, len: u32) -> i32;
    fn RegDeleteKeyValueW(key: Handle, subkey: *const u16, value: *const u16) -> i32;
    fn RegGetValueW(
        key: Handle,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        len: *mut u32,
    ) -> i32;
}

const HKEY_CURRENT_USER: Handle = 0x8000_0001u32 as isize as Handle;
const REG_SZ: u32 = 1;
const RRF_RT_REG_SZ: u32 = 0x2;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The command line under `value` in the user's Run key (what Windows starts
/// at sign-in), if there is one.
pub fn run_at_login(value: &str) -> Option<String> {
    let (key, name) = (wide(RUN_KEY), wide(value));
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated strings and a buffer whose size in bytes is `len`.
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut len)
    };
    if r != 0 {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..chars]);
    Some(s.trim_end_matches('\0').to_string())
}

/// Set (`Some`) or remove (`None`) the user's Run-key entry `value`.
pub fn set_run_at_login(value: &str, command: Option<&str>) -> io::Result<()> {
    let (key, name) = (wide(RUN_KEY), wide(value));
    // SAFETY: NUL-terminated strings; `data` outlives the call and `len` is its size in bytes.
    let r = unsafe {
        match command {
            Some(c) => {
                let data = wide(c);
                RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
            }
            None => match RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) {
                ERROR_FILE_NOT_FOUND => 0,
                r => r,
            },
        }
    };
    if r == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(r)) }
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: Handle,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> Handle;
}

const MONITOR_DEFAULTTONEAREST: u32 = 2;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Open a web link in the default browser.
pub fn open_url(url: &str) {
    let (verb, file) = (wide("open"), wide(url));
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
}

/// The cursor's screen position, in physical pixels.
pub fn cursor_pos() -> (i32, i32) {
    let mut p = Point { x: 0, y: 0 };
    // SAFETY: a plain call with a local that outlives it.
    unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

/// Is a mouse button held down right now (anywhere on the desktop)?
pub fn mouse_down() -> bool {
    // SAFETY: plain calls. VK_LBUTTON = 1, VK_RBUTTON = 2.
    unsafe { (GetAsyncKeyState(1) as u16 & 0x8000) != 0 || (GetAsyncKeyState(2) as u16 & 0x8000) != 0 }
}

/// Where to put a borderless window of `size` points next to `anchor` (the
/// tray icon, in physical pixels), or next to the pointer without one:
/// centred above it, kept inside that monitor's work area. Physical pixels.
pub fn spot_near(anchor: Option<Rect>, size: (f32, f32)) -> (i32, i32) {
    // SAFETY: plain calls with locals that outlive them.
    unsafe {
        let (cx, top) = match anchor {
            Some(r) => ((r.left + r.right) / 2, r.top),
            None => {
                let mut p = Point { x: 0, y: 0 };
                GetCursorPos(&mut p);
                (p.x, p.y)
            }
        };
        let mon = MonitorFromPoint(Point { x: cx, y: top }, MONITOR_DEFAULTTONEAREST);
        let mut info = MonitorInfo {
            cb_size: std::mem::size_of::<MonitorInfo>() as u32,
            monitor: Rect::default(),
            work: Rect::default(),
            flags: 0,
        };
        GetMonitorInfoW(mon, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(mon, 0, &mut dx, &mut dy) < 0 {
            dx = 96;
        }
        let scale = dx as f32 / 96.0;
        let (w, h) = ((size.0 * scale) as i32, (size.1 * scale) as i32);
        let m = (12.0 * scale) as i32;
        let a = info.work;
        let x = (cx - w / 2).min(a.right - w - m).max(a.left + m);
        let y = (top - h - m).min(a.bottom - h - m).max(a.top + m);
        (x, y)
    }
}

/// Move this process's window titled `title` to (x, y) in physical pixels,
/// without activating it. False if there is no such window (yet).
pub fn move_own_window(title: &str, x: i32, y: i32) -> bool {
    let t = wide(title);
    // SAFETY: plain calls; `t` outlives them.
    unsafe {
        let me = GetCurrentProcessId();
        let mut after: Handle = null_mut();
        loop {
            let h = FindWindowExW(null_mut(), after, std::ptr::null(), t.as_ptr());
            if h.is_null() {
                return false;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            if pid == me {
                SetWindowPos(h, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                return true;
            }
            after = h;
        }
    }
}

/// Create one instance of an inbound (client writes, we read) local pipe.
/// With `first`, fail with ERROR_ACCESS_DENIED if any instance exists already.
pub fn create_pipe(name: &str, first: bool) -> io::Result<File> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let open_mode = PIPE_ACCESS_INBOUND | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    // SAFETY: `wide` is NUL-terminated and outlives the call; null security
    // attributes mean the default DACL (only this user and admins may write).
    let h = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            0,
            4096,
            0,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `h` is a valid handle that nothing else owns.
    Ok(unsafe { File::from_raw_handle(h as RawHandle) })
}

/// Block until a client opens this pipe instance.
pub fn wait_for_client(pipe: &File) -> io::Result<()> {
    // SAFETY: the handle is a pipe owned by `pipe`, opened without overlapped I/O.
    if unsafe { ConnectNamedPipe(pipe.as_raw_handle() as Handle, null_mut()) } != 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // A client that connected before we asked is fine too, and so is one
    // that has already written and closed: its data is still there to read.
    match e.raw_os_error() {
        Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA) => Ok(()),
        _ => Err(e),
    }
}

/// Let whichever process we hand a request to take the foreground. Only the
/// process the user just started has that right, so it must pass it on.
pub fn allow_any_foreground() {
    // SAFETY: plain call; ASFW_ANY is (DWORD)-1.
    unsafe { AllowSetForegroundWindow(u32::MAX) };
}

/// The work area (screen minus taskbar) of the monitor holding the point,
/// in physical pixels, and whether the point was on a monitor at all. A
/// point on no monitor gets the primary monitor's work area.
pub fn work_area(x: i32, y: i32) -> Option<(Rect, bool)> {
    // SAFETY: plain calls; `info` is sized and outlives the call.
    unsafe {
        let mut on_screen = true;
        let mut mon = MonitorFromPoint(Point { x, y }, MONITOR_DEFAULTTONULL);
        if mon.is_null() {
            on_screen = false;
            mon = MonitorFromPoint(Point { x, y }, MONITOR_DEFAULTTOPRIMARY);
        }
        let mut info = MonitorInfo {
            cb_size: std::mem::size_of::<MonitorInfo>() as u32,
            monitor: Rect::default(),
            work: Rect::default(),
            flags: 0,
        };
        (GetMonitorInfoW(mon, &mut info) != 0).then_some((info.work, on_screen))
    }
}

#[cfg(test)]
mod tests {
    /// Writes, reads back and removes a throwaway value in the user's Run key.
    /// Ignored by default because it touches the registry:
    /// `cargo test -- --ignored run_key_round_trip`
    #[test]
    #[ignore]
    fn run_key_round_trip() {
        let name = "dropflash-selftest";
        let cmd = r#""C:\some where\dropflash.exe" --tray"#;
        super::set_run_at_login(name, Some(cmd)).unwrap();
        assert_eq!(super::run_at_login(name).as_deref(), Some(cmd));
        super::set_run_at_login(name, None).unwrap();
        assert_eq!(super::run_at_login(name), None);
        // Removing what isn't there is fine.
        super::set_run_at_login(name, None).unwrap();
    }
}
