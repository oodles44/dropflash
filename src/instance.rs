//! One dropflash at a time per user. The first copy listens on a named pipe;
//! a later launch (a file dropped on the exe or a shortcut, "Open with",
//! "Send to") hands its file to that copy and exits, so two copies never
//! fight over a probe. Windows only: elsewhere every launch runs on its own.
//! Set `DROPFLASH_MULTI=1` to skip it (for development).
//!
//! No UI code here.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

/// What a launch asks the running copy to do.
#[derive(Debug, PartialEq, Clone)]
pub struct Request {
    /// The file to load (or flash). None: just come to the front.
    pub file: Option<PathBuf>,
    /// `--auto`: flash whatever the settings say.
    pub auto: bool,
}

const MAGIC: &str = "dropflash/1";

impl Request {
    pub fn encode(&self) -> String {
        let file = self.file.as_ref().map(|f| f.display().to_string()).unwrap_or_default();
        format!("{MAGIC}\n{}\n{file}\n", if self.auto { "auto" } else { "-" })
    }

    pub fn decode(s: &str) -> Option<Self> {
        let mut lines = s.lines();
        if lines.next()? != MAGIC {
            return None;
        }
        let auto = lines.next()? == "auto";
        let file = lines.next().map(str::trim).filter(|f| !f.is_empty()).map(PathBuf::from);
        Some(Self { file, auto })
    }
}

type Waker = Arc<Mutex<Option<Box<dyn Fn() + Send>>>>;

/// The running copy's end: requests from later launches.
pub struct Listener {
    rx: Receiver<Request>,
    waker: Waker,
}

impl Listener {
    /// Called from the listening thread after each request (to wake the UI).
    pub fn set_waker(&self, f: impl Fn() + Send + 'static) {
        if let Ok(mut w) = self.waker.lock() {
            *w = Some(Box::new(f));
        }
    }

    pub fn try_recv(&self) -> Option<Request> {
        self.rx.try_recv().ok()
    }
}

pub enum Role {
    /// No other copy: this one listens for later launches.
    First(Listener),
    /// Another copy is running: forward to it.
    Running,
    /// Single-instance is off or unavailable: run on our own.
    Alone,
}

/// Decide whether this launch is the first copy.
pub fn claim() -> Role {
    if std::env::var_os("DROPFLASH_MULTI").is_some() {
        return Role::Alone;
    }
    claim_named(&pipe_name())
}

/// Hand a request to the running copy. False if it didn't take it (then run
/// as usual rather than lose the file).
pub fn forward(req: &Request) -> bool {
    forward_to(&pipe_name(), req)
}

/// Per user: pipes are machine-wide, and another user's copy can't see our
/// probes' settings anyway (and the default DACL wouldn't let us write).
fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    format!(r"\\.\pipe\dropflash-{user}")
}

#[cfg(windows)]
fn claim_named(name: &str) -> Role {
    use crate::win;
    match win::create_pipe(name, true) {
        Ok(pipe) => {
            let (tx, rx) = std::sync::mpsc::channel();
            let waker: Waker = Arc::default();
            let w = waker.clone();
            let name = name.to_string();
            let spawned = std::thread::Builder::new()
                .name("instance".into())
                .spawn(move || listen(&name, pipe, &tx, &w));
            if spawned.is_err() {
                return Role::Alone;
            }
            Role::First(Listener { rx, waker })
        }
        Err(e) if e.raw_os_error() == Some(win::ERROR_ACCESS_DENIED) => Role::Running,
        Err(_) => Role::Alone,
    }
}

#[cfg(not(windows))]
fn claim_named(_name: &str) -> Role {
    Role::Alone
}

#[cfg(windows)]
fn listen(name: &str, mut pipe: std::fs::File, tx: &std::sync::mpsc::Sender<Request>, waker: &Waker) {
    use crate::win;
    use std::io::Read;
    loop {
        let connected = win::wait_for_client(&pipe).is_ok();
        // Open the next instance before this one closes, so the name never
        // lapses and a new launch can't become a second "first" copy.
        let next = win::create_pipe(name, false);
        if connected {
            let mut s = String::new();
            let _ = (&pipe).take(64 * 1024).read_to_string(&mut s);
            if let Some(r) = Request::decode(&s) {
                if tx.send(r).is_err() {
                    return;
                }
                if let Ok(w) = waker.lock()
                    && let Some(f) = w.as_ref()
                {
                    f();
                }
            }
        }
        match next {
            Ok(n) => pipe = n,
            Err(_) => return,
        }
    }
}

#[cfg(windows)]
fn forward_to(name: &str, req: &Request) -> bool {
    use std::io::Write;
    use std::time::{Duration, Instant};
    crate::win::allow_any_foreground();
    // The running copy may be between pipe instances, or starting up.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match std::fs::OpenOptions::new().write(true).open(name) {
            Ok(mut f) => return f.write_all(req.encode().as_bytes()).is_ok(),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return false,
        }
    }
}

#[cfg(not(windows))]
fn forward_to(_name: &str, _req: &Request) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip() {
        for r in [
            Request { file: Some(PathBuf::from(r"C:\fw dir\app v2.hex")), auto: true },
            Request { file: Some(PathBuf::from("x.elf")), auto: false },
            Request { file: None, auto: false },
        ] {
            assert_eq!(Request::decode(&r.encode()), Some(r));
        }
        assert_eq!(Request::decode(""), None);
        assert_eq!(Request::decode("hello\nauto\nx.hex\n"), None);
        // CRLF from a hand-written client still reads.
        assert_eq!(
            Request::decode("dropflash/1\r\nauto\r\nx.hex\r\n"),
            Some(Request { file: Some(PathBuf::from("x.hex")), auto: true })
        );
    }

    #[cfg(windows)]
    #[test]
    fn second_launch_forwards_to_first() {
        let name = format!(r"\\.\pipe\dropflash-test-{}", std::process::id());
        let Role::First(listener) = claim_named(&name) else { panic!("first claim failed") };
        assert!(matches!(claim_named(&name), Role::Running));
        // Several in a row: the listener must reopen the pipe each time.
        for i in 0..3 {
            let req = Request { file: Some(PathBuf::from(format!("f{i}.hex"))), auto: i % 2 == 0 };
            assert!(forward_to(&name, &req));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            let got = loop {
                if let Some(r) = listener.try_recv() {
                    break r;
                }
                assert!(std::time::Instant::now() < deadline, "request {i} never arrived");
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            assert_eq!(got, req);
        }
        // Still the only copy.
        assert!(matches!(claim_named(&name), Role::Running));
    }
}
