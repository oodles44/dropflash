//! The notification-area (tray) icon. A hidden window on its own thread owns
//! the icon and turns its clicks and menu picks into [`Event`]s for the app.
//! It also watches for a file being dragged onto the icon: tray icons are not
//! drop targets, so it polls for "a mouse button held since outside the
//! icon, and the pointer now over it" instead.
//! **No UI code here.** Windows only; elsewhere `Tray::start` returns `None`.

/// What the user did with the tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Single click (or Enter/Space on the focused icon).
    Click,
    DoubleClick,
    /// A drag (a file, we assume) reached the icon.
    DragHover,
    /// Menu: open the main window (also a click on a notification).
    Open,
    /// Menu: show or hide the Drop Pad.
    TogglePad,
    /// Menu: turn "close to tray" on or off.
    ToggleCloseToTray,
    /// Menu: open the release page of the newer version.
    OpenUpdate,
    /// Menu: quit dropflash.
    Quit,
}

/// What the menu and tooltip show; set by the app.
#[derive(Default, Clone, PartialEq)]
pub struct State {
    pub tip: String,
    pub pad_open: bool,
    /// Closing the window keeps dropflash in the tray (a ticked menu item).
    pub close_to_tray: bool,
    /// A newer release, e.g. "0.3.0".
    pub update: Option<String>,
}

#[cfg(windows)]
pub use imp::Tray;

#[cfg(not(windows))]
pub struct Tray;

#[cfg(not(windows))]
impl Tray {
    pub fn start(_tip: &str, _on_event: impl Fn(Event) + Send + 'static) -> Option<Tray> {
        None
    }
    pub fn set_state(&self, _state: &State) {}
    pub fn notify(&self, _title: &str, _text: &str) {}
}

#[cfg(windows)]
mod imp {
    use super::{Event, State};
    use crate::win::Rect;
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::{Arc, Mutex};

    type Hwnd = *mut c_void;
    type Handle = *mut c_void;

    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_NULL: u32 = 0x0000;
    const WM_TIMER: u32 = 0x0113;
    const WM_CONTEXTMENU: u32 = 0x007B;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_APP: u32 = 0x8000;
    /// The icon's callback message.
    const WM_TRAY: u32 = WM_APP + 1;
    /// The app changed `State`: refresh the tooltip.
    const WM_REFRESH: u32 = WM_APP + 2;
    /// The app queued a notification.
    const WM_NOTIFY_USER: u32 = WM_APP + 3;

    const NIN_SELECT: u32 = 0x0400;
    const NIN_KEYSELECT: u32 = 0x0401;
    const NIN_BALLOONUSERCLICK: u32 = 0x0405;
    const NIM_ADD: u32 = 0;
    const NIM_MODIFY: u32 = 1;
    const NIM_DELETE: u32 = 2;
    const NIM_SETVERSION: u32 = 4;
    const NIF_MESSAGE: u32 = 0x01;
    const NIF_ICON: u32 = 0x02;
    const NIF_TIP: u32 = 0x04;
    const NIF_INFO: u32 = 0x10;
    const NIF_SHOWTIP: u32 = 0x80;
    const NIIF_INFO: u32 = 0x01;
    const NIIF_RESPECT_QUIET_TIME: u32 = 0x80;
    const NOTIFYICON_VERSION_4: u32 = 4;
    const ICON_ID: u32 = 1;

    const MF_STRING: u32 = 0x0000;
    const MF_SEPARATOR: u32 = 0x0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_NONOTIFY: u32 = 0x0080;
    const TPM_RETURNCMD: u32 = 0x0100;
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;
    const IMAGE_ICON: u32 = 1;
    const IDI_APPLICATION: usize = 32512;
    const POLL_MS: u32 = 100;

    const CMD_OPEN: usize = 1;
    const CMD_PAD: usize = 2;
    const CMD_UPDATE: usize = 3;
    const CMD_CLOSE_TRAY: usize = 4;
    const MF_CHECKED: u32 = 0x0008;
    const CMD_QUIT: usize = 9;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Guid {
        a: u32,
        b: u16,
        c: u16,
        d: [u8; 8],
    }

    #[repr(C)]
    struct NotifyIconData {
        cb_size: u32,
        hwnd: Hwnd,
        id: u32,
        flags: u32,
        callback_message: u32,
        icon: Handle,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        timeout_or_version: u32,
        info_title: [u16; 64],
        info_flags: u32,
        guid: Guid,
        balloon_icon: Handle,
    }

    #[repr(C)]
    struct NotifyIconIdentifier {
        cb_size: u32,
        hwnd: Hwnd,
        id: u32,
        guid: Guid,
    }

    #[repr(C)]
    struct WndClassEx {
        cb_size: u32,
        style: u32,
        wnd_proc: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
        cls_extra: i32,
        wnd_extra: i32,
        instance: Handle,
        icon: Handle,
        cursor: Handle,
        background: Handle,
        menu_name: *const u16,
        class_name: *const u16,
        icon_small: Handle,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        private: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *mut NotifyIconData) -> i32;
        fn Shell_NotifyIconGetRect(id: *const NotifyIconIdentifier, rect: *mut Rect) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassExW(class: *const WndClassEx) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: Hwnd,
            menu: Handle,
            instance: Handle,
            param: *mut c_void,
        ) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn DestroyWindow(hwnd: Hwnd) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn PostQuitMessage(code: i32);
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn SetTimer(hwnd: Hwnd, id: usize, ms: u32, func: *const c_void) -> usize;
        fn GetCursorPos(p: *mut Point) -> i32;
        fn GetAsyncKeyState(key: i32) -> i16;
        fn GetSystemMetrics(index: i32) -> i32;
        fn LoadImageW(instance: Handle, name: *const u16, kind: u32, cx: i32, cy: i32, flags: u32) -> Handle;
        fn LoadIconW(instance: Handle, name: *const u16) -> Handle;
        fn CreatePopupMenu() -> Handle;
        fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
        fn SetMenuDefaultItem(menu: Handle, item: u32, by_position: u32) -> i32;
        fn TrackPopupMenu(menu: Handle, flags: u32, x: i32, y: i32, reserved: i32, hwnd: Hwnd, rect: *const c_void)
            -> i32;
        fn DestroyMenu(menu: Handle) -> i32;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Copy `s` into a fixed, NUL-terminated UTF-16 field, cut to fit.
    fn fill<const N: usize>(field: &mut [u16; N], s: &str) {
        let mut n = 0;
        for u in s.encode_utf16().take(N - 1) {
            field[n] = u;
            n += 1;
        }
        field[n] = 0;
    }

    /// Shared between the app's handle and the tray thread.
    #[derive(Default)]
    struct Shared {
        state: State,
        /// A notification waiting to be shown: (title, text).
        note: Option<(String, String)>,
    }

    /// Lives on the tray thread.
    struct Local {
        on_event: Box<dyn Fn(Event) + Send>,
        shared: Arc<Mutex<Shared>>,
        icon: Handle,
        taskbar_created: u32,
        /// The mouse button went down: was the pointer over the icon then?
        press_inside: Option<bool>,
        hover_sent: bool,
    }

    thread_local! {
        static LOCAL: RefCell<Option<Local>> = const { RefCell::new(None) };
    }

    /// The app's handle on the tray icon. Dropping it removes the icon.
    pub struct Tray {
        /// The hidden window, as an integer so the handle is `Send`.
        hwnd: usize,
        shared: Arc<Mutex<Shared>>,
    }

    impl Tray {
        /// Add the icon. `on_event` runs on the tray thread.
        pub fn start(tip: &str, on_event: impl Fn(Event) + Send + 'static) -> Option<Tray> {
            let shared = Arc::new(Mutex::new(Shared {
                state: State { tip: tip.to_string(), ..Default::default() },
                note: None,
            }));
            let (tx, rx) = std::sync::mpsc::channel();
            let thread_shared = shared.clone();
            let on_event: Box<dyn Fn(Event) + Send> = Box::new(on_event);
            std::thread::Builder::new()
                .name("tray".into())
                .spawn(move || run(thread_shared, on_event, tx))
                .ok()?;
            let hwnd = rx.recv().ok().flatten()?;
            Some(Tray { hwnd, shared })
        }

        pub fn set_state(&self, state: &State) {
            let mut s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if s.state != *state {
                let tip_changed = s.state.tip != state.tip;
                s.state = state.clone();
                drop(s);
                if tip_changed {
                    // SAFETY: posting to a window this process created; a stale
                    // handle just makes the call fail.
                    unsafe { PostMessageW(self.hwnd as Hwnd, WM_REFRESH, 0, 0) };
                }
            }
        }

        /// A notification (a toast on Windows 10 and 11) from the tray icon.
        pub fn notify(&self, title: &str, text: &str) {
            self.shared.lock().unwrap_or_else(|e| e.into_inner()).note = Some((title.into(), text.into()));
            // SAFETY: as in set_state.
            unsafe { PostMessageW(self.hwnd as Hwnd, WM_NOTIFY_USER, 0, 0) };
        }

        /// The icon's place on screen in physical pixels, if the shell says.
        pub fn icon_rect(&self) -> Option<Rect> {
            icon_rect(self.hwnd as Hwnd)
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            // Remove the icon from here: the process may end before the tray
            // thread gets to it, which would leave a dead icon behind.
            let mut d = data(self.hwnd as Hwnd);
            // SAFETY: plain calls with a sized struct that outlives them.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &mut d);
                PostMessageW(self.hwnd as Hwnd, WM_CLOSE, 0, 0);
            }
        }
    }

    fn data(hwnd: Hwnd) -> NotifyIconData {
        NotifyIconData {
            cb_size: std::mem::size_of::<NotifyIconData>() as u32,
            hwnd,
            id: ICON_ID,
            flags: 0,
            callback_message: WM_TRAY,
            icon: null_mut(),
            tip: [0; 128],
            state: 0,
            state_mask: 0,
            info: [0; 256],
            timeout_or_version: 0,
            info_title: [0; 64],
            info_flags: 0,
            guid: Guid::default(),
            balloon_icon: null_mut(),
        }
    }

    fn icon_rect(hwnd: Hwnd) -> Option<Rect> {
        let id = NotifyIconIdentifier {
            cb_size: std::mem::size_of::<NotifyIconIdentifier>() as u32,
            hwnd,
            id: ICON_ID,
            guid: Guid::default(),
        };
        let mut r = Rect::default();
        // SAFETY: both structs are sized and outlive the call.
        let hr = unsafe { Shell_NotifyIconGetRect(&id, &mut r) };
        (hr >= 0 && r.right > r.left).then_some(r)
    }

    /// The tray thread: make the window, add the icon, pump messages.
    fn run(shared: Arc<Mutex<Shared>>, on_event: Box<dyn Fn(Event) + Send>, ready: std::sync::mpsc::Sender<Option<usize>>) {
        // SAFETY: Win32 calls with NUL-terminated strings and sized structs
        // that outlive each call; the window and icon belong to this thread.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = wide("dropflash-tray");
            let wc = WndClassEx {
                cb_size: std::mem::size_of::<WndClassEx>() as u32,
                style: 0,
                wnd_proc,
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: null_mut(),
                cursor: null_mut(),
                background: null_mut(),
                menu_name: null(),
                class_name: class.as_ptr(),
                icon_small: null_mut(),
            };
            RegisterClassExW(&wc);
            // A real (never shown) top-level window, not a message-only one:
            // only those hear "TaskbarCreated" when Explorer restarts.
            let title = wide("dropflash tray");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            );
            if hwnd.is_null() {
                let _ = ready.send(None);
                return;
            }
            // The exe's own icon (resource 1, from build.rs), small size.
            let mut icon = LoadImageW(
                instance,
                std::ptr::without_provenance::<u16>(1),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                0,
            );
            if icon.is_null() {
                icon = LoadIconW(null_mut(), std::ptr::without_provenance::<u16>(IDI_APPLICATION));
            }
            LOCAL.with(|l| {
                *l.borrow_mut() = Some(Local {
                    on_event,
                    shared,
                    icon,
                    taskbar_created: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                    press_inside: None,
                    hover_sent: false,
                })
            });
            if !add_icon(hwnd) {
                LOCAL.with(|l| l.borrow_mut().take());
                DestroyWindow(hwnd);
                let _ = ready.send(None);
                return;
            }
            SetTimer(hwnd, 1, POLL_MS, null());
            let _ = ready.send(Some(hwnd as usize));

            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn with_local<R>(f: impl FnOnce(&mut Local) -> R) -> Option<R> {
        LOCAL.with(|l| l.borrow_mut().as_mut().map(f))
    }

    fn add_icon(hwnd: Hwnd) -> bool {
        with_local(|l| {
            let tip = l.shared.lock().unwrap_or_else(|e| e.into_inner()).state.tip.clone();
            let mut d = data(hwnd);
            d.flags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            d.icon = l.icon;
            fill(&mut d.tip, &tip);
            // SAFETY: sized struct that outlives the calls.
            unsafe {
                if Shell_NotifyIconW(NIM_ADD, &mut d) == 0 {
                    return false;
                }
                d.timeout_or_version = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &mut d);
            }
            true
        })
        .unwrap_or(false)
    }

    fn send(e: Event) {
        // Run the callback outside the borrow, in case it is slow.
        LOCAL.with(|l| {
            if let Some(l) = l.borrow().as_ref() {
                (l.on_event)(e);
            }
        });
    }

    unsafe extern "system" fn wnd_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
        // SAFETY (whole body): calls on this thread's own window and icon.
        unsafe {
            if msg != 0 && with_local(|l| l.taskbar_created == msg).unwrap_or(false) {
                // Explorer restarted (this happens on some remote-desktop
                // reconnects): the icon is gone, so add it again.
                add_icon(hwnd);
                return 0;
            }
            match msg {
                WM_TRAY => {
                    match (lparam as u32) & 0xFFFF {
                        NIN_SELECT | NIN_KEYSELECT => {
                            // Lets the app bring its windows to the front.
                            SetForegroundWindow(hwnd);
                            send(Event::Click);
                        }
                        WM_LBUTTONDBLCLK => {
                            SetForegroundWindow(hwnd);
                            send(Event::DoubleClick);
                        }
                        NIN_BALLOONUSERCLICK => {
                            SetForegroundWindow(hwnd);
                            send(Event::Open);
                        }
                        WM_CONTEXTMENU => {
                            let x = (wparam & 0xFFFF) as u16 as i16 as i32;
                            let y = ((wparam >> 16) & 0xFFFF) as u16 as i16 as i32;
                            show_menu(hwnd, x, y);
                        }
                        _ => {}
                    }
                    0
                }
                WM_TIMER => {
                    poll_drag(hwnd);
                    0
                }
                WM_REFRESH => {
                    if let Some(tip) =
                        with_local(|l| l.shared.lock().unwrap_or_else(|e| e.into_inner()).state.tip.clone())
                    {
                        let mut d = data(hwnd);
                        d.flags = NIF_TIP | NIF_SHOWTIP;
                        fill(&mut d.tip, &tip);
                        Shell_NotifyIconW(NIM_MODIFY, &mut d);
                    }
                    0
                }
                WM_NOTIFY_USER => {
                    if let Some((title, text)) =
                        with_local(|l| l.shared.lock().unwrap_or_else(|e| e.into_inner()).note.take()).flatten()
                    {
                        let mut d = data(hwnd);
                        d.flags = NIF_INFO;
                        fill(&mut d.info, &text);
                        fill(&mut d.info_title, &title);
                        d.info_flags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
                        Shell_NotifyIconW(NIM_MODIFY, &mut d);
                    }
                    0
                }
                WM_CLOSE => {
                    DestroyWindow(hwnd);
                    0
                }
                WM_DESTROY => {
                    let mut d = data(hwnd);
                    Shell_NotifyIconW(NIM_DELETE, &mut d);
                    LOCAL.with(|l| l.borrow_mut().take());
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }

    /// Spot a drag reaching the icon: a button held down since it was
    /// pressed somewhere else, with the pointer now over the icon. Once per press.
    fn poll_drag(hwnd: Hwnd) {
        // SAFETY: plain calls.
        let down = unsafe {
            (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0 || (GetAsyncKeyState(VK_RBUTTON) as u16 & 0x8000) != 0
        };
        let state = with_local(|l| (l.press_inside, l.hover_sent));
        let Some((press_inside, hover_sent)) = state else { return };
        if !down {
            with_local(|l| {
                l.press_inside = None;
                l.hover_sent = false;
            });
            return;
        }
        if hover_sent || press_inside == Some(true) {
            return;
        }
        let mut p = Point::default();
        // SAFETY: plain call into a local.
        if unsafe { GetCursorPos(&mut p) } == 0 {
            return;
        }
        let over = icon_rect(hwnd).is_some_and(|r| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom);
        match press_inside {
            None => {
                with_local(|l| l.press_inside = Some(over));
            }
            Some(false) if over => {
                with_local(|l| l.hover_sent = true);
                send(Event::DragHover);
            }
            _ => {}
        }
    }

    fn show_menu(hwnd: Hwnd, x: i32, y: i32) {
        let Some(state) = with_local(|l| l.shared.lock().unwrap_or_else(|e| e.into_inner()).state.clone()) else {
            return;
        };
        let mut items: Vec<(usize, String)> = vec![
            (CMD_OPEN, "Open dropflash".into()),
            (CMD_PAD, if state.pad_open { "Hide Drop Pad" } else { "Show Drop Pad" }.into()),
            (0, String::new()),
            (CMD_CLOSE_TRAY, "Closing the window keeps dropflash in the tray".into()),
        ];
        if let Some(v) = &state.update {
            items.push((0, String::new()));
            items.push((CMD_UPDATE, format!("Update available: v{v} (open release page)")));
        }
        items.push((0, String::new()));
        items.push((CMD_QUIT, "Quit".into()));
        // SAFETY: the menu is created, used and destroyed here; strings
        // outlive AppendMenuW, which copies them.
        let cmd = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (id, text) in &items {
                if *id == 0 {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                } else {
                    let w = wide(text);
                    let check = if *id == CMD_CLOSE_TRAY && state.close_to_tray { MF_CHECKED } else { 0 };
                    AppendMenuW(menu, MF_STRING | check, *id, w.as_ptr());
                }
            }
            SetMenuDefaultItem(menu, CMD_OPEN as u32, 0);
            // Without this the menu won't close when the user clicks elsewhere.
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, x, y, 0, hwnd, null());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            cmd as usize
        };
        match cmd {
            CMD_OPEN => send(Event::Open),
            CMD_PAD => send(Event::TogglePad),
            CMD_UPDATE => send(Event::OpenUpdate),
            CMD_CLOSE_TRAY => send(Event::ToggleCloseToTray),
            CMD_QUIT => send(Event::Quit),
            _ => {}
        }
    }
}
