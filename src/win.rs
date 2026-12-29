//! The few Win32 calls dropflash needs, declared by hand rather than adding a
//! bindings crate for five functions. Windows only.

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
