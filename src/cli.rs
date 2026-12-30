//! Everything that knows about STM32_Programmer_CLI.exe: finding it, building
//! argument lists, and running it with output streamed back over a channel.
//! No UI code lives here.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

#[cfg(windows)]
const CLI_NAME: &str = "STM32_Programmer_CLI.exe";
#[cfg(not(windows))]
const CLI_NAME: &str = "STM32_Programmer_CLI";

/// Look for the CLI in the usual install locations, then on PATH.
pub fn find_cli() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    // Explicit override.
    if let Ok(p) = std::env::var("STM32_PRG_PATH") {
        let p = PathBuf::from(p);
        candidates.push(if p.is_dir() { p.join(CLI_NAME) } else { p });
    }

    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Ok(pf) = std::env::var(var) {
            candidates.push(
                PathBuf::from(pf)
                    .join("STMicroelectronics")
                    .join("STM32Cube")
                    .join("STM32CubeProgrammer")
                    .join("bin")
                    .join(CLI_NAME),
            );
        }
    }
    candidates.push(PathBuf::from(r"C:\ST\STM32CubeProgrammer\bin").join(CLI_NAME));

    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join(CLI_NAME));
        }
    }

    candidates.into_iter().find(|p| p.is_file())
}

/// `<install>/bin/STM32_Programmer_CLI.exe` -> `<install>`
pub fn install_root(cli: &Path) -> Option<PathBuf> {
    cli.parent()?.parent().map(Path::to_path_buf)
}

/// External loaders (.stldr) shipped with CubeProgrammer.
pub fn list_external_loaders(cli: &Path) -> Vec<PathBuf> {
    let Some(bin) = cli.parent() else { return vec![] };
    let mut out: Vec<PathBuf> = std::fs::read_dir(bin.join("ExternalLoader"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("stldr"))
        })
        .collect();
    out.sort();
    out
}

// ---------------------------------------------------------------------------
// Connection settings -> `-c ...`
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Port {
    Swd,
    Jtag,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum ConnectMode {
    Normal,
    UnderReset,
    HotPlug,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum ResetMode {
    Software,
    Hardware,
    Core,
}

impl Port {
    pub const ALL: [Port; 2] = [Port::Swd, Port::Jtag];
    pub fn arg(self) -> &'static str {
        match self {
            Port::Swd => "SWD",
            Port::Jtag => "JTAG",
        }
    }
}

impl ConnectMode {
    pub const ALL: [ConnectMode; 3] = [ConnectMode::Normal, ConnectMode::UnderReset, ConnectMode::HotPlug];
    pub fn arg(self) -> &'static str {
        match self {
            ConnectMode::Normal => "NORMAL",
            ConnectMode::UnderReset => "UR",
            ConnectMode::HotPlug => "HOTPLUG",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ConnectMode::Normal => "Normal",
            ConnectMode::UnderReset => "Under reset",
            ConnectMode::HotPlug => "Hot plug",
        }
    }
}

impl ResetMode {
    pub const ALL: [ResetMode; 3] = [ResetMode::Software, ResetMode::Hardware, ResetMode::Core];
    pub fn arg(self) -> &'static str {
        match self {
            ResetMode::Software => "SWrst",
            ResetMode::Hardware => "HWrst",
            ResetMode::Core => "Crst",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ResetMode::Software => "Software",
            ResetMode::Hardware => "Hardware (NRST)",
            ResetMode::Core => "Core",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Connection {
    pub serial: Option<String>,
    pub port: Port,
    pub mode: ConnectMode,
    pub reset: ResetMode,
    /// kHz; 0 = let the CLI choose.
    pub freq_khz: u32,
}

impl Connection {
    pub fn args(&self) -> Vec<String> {
        let mut a = vec!["-c".to_string(), format!("port={}", self.port.arg())];
        if let Some(sn) = &self.serial {
            a.push(format!("sn={sn}"));
        }
        a.push(format!("mode={}", self.mode.arg()));
        a.push(format!("reset={}", self.reset.arg()));
        if self.freq_khz > 0 {
            a.push(format!("freq={}", self.freq_khz));
        }
        a
    }
}

// ---------------------------------------------------------------------------
// Operations -> full argument lists
// ---------------------------------------------------------------------------

pub struct FlashOpts {
    pub file: PathBuf,
    /// Only used for raw .bin files.
    pub bin_address: u64,
    pub mass_erase: bool,
    pub verify: bool,
    pub reset_after: bool,
    pub external_loader: Option<PathBuf>,
}

pub fn is_bin(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bin"))
}

/// `st-link-only` lists probes without connecting to their targets: 150 ms
/// instead of about 5 s for two probes on 2.23.0, and a scan never touches a
/// running board. A CLI that doesn't know the option lists every interface,
/// which `parse_probes` still reads.
pub fn args_list_probes() -> Vec<String> {
    vec!["-l".into(), "st-link-only".into()]
}

pub fn args_connect(c: &Connection) -> Vec<String> {
    c.args()
}

/// Connect / Info: connect and read the device, then let the core run again.
/// A Normal or Under-reset connect leaves it halted when the CLI exits; a
/// hot-plug connect never stopped it.
/// File types the CLI can program (`-d`), by extension, lower case.
pub const FLASH_EXTENSIONS: &[&str] = &["hex", "elf", "axf", "out", "bin", "srec", "s19", "s28", "s37", "mot"];

/// Can this file be flashed, going by its extension (case ignored)?
pub fn can_flash(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| FLASH_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

pub fn args_connect_info(c: &Connection) -> Vec<String> {
    let mut a = c.args();
    if c.mode != ConnectMode::HotPlug {
        a.push("-run".into());
    }
    a
}

pub fn args_flash(c: &Connection, o: &FlashOpts) -> Vec<String> {
    let mut a = c.args();
    if let Some(el) = &o.external_loader {
        a.push("-el".into());
        a.push(el.display().to_string());
    }
    if o.mass_erase {
        a.push("-e".into());
        a.push("all".into());
    }
    a.push("-d".into());
    a.push(o.file.display().to_string());
    if is_bin(&o.file) {
        a.push(format!("0x{:08X}", o.bin_address));
    }
    if o.verify {
        a.push("-v".into());
    }
    if o.reset_after {
        a.push("-rst".into());
    }
    a
}

/// Format follows the output file's extension (.hex, .bin, .srec).
pub fn args_read(c: &Connection, address: u64, size: u64, out: &Path) -> Vec<String> {
    let mut a = c.args();
    a.extend([
        "-u".into(),
        format!("0x{address:08X}"),
        format!("0x{size:X}"),
        out.display().to_string(),
    ]);
    a
}

/// Read the 96-bit unique ID (three 32-bit words) at `addr`.
pub fn args_read_uid(c: &Connection, addr: u32) -> Vec<String> {
    let mut a = c.args();
    a.extend(["-r32".into(), format!("0x{addr:08X}"), "12".into()]);
    a
}

pub fn args_mass_erase(c: &Connection) -> Vec<String> {
    let mut a = c.args();
    a.extend(["-e".into(), "all".into()]);
    a
}

pub fn args_reset(c: &Connection, hardware: bool) -> Vec<String> {
    let mut a = c.args();
    a.push(if hardware { "-hardRst" } else { "-rst" }.into());
    a
}

pub fn args_ob_display(c: &Connection) -> Vec<String> {
    let mut a = c.args();
    a.extend(["-ob".into(), "displ".into()]);
    a
}

pub fn args_ob_write(c: &Connection, name: &str, value: &str) -> Vec<String> {
    let mut a = c.args();
    a.extend(["-ob".into(), format!("{name}={value}")]);
    a
}

/// Display form of an argument list, for the log.
pub fn display_cmd(cli: &Path, args: &[String]) -> String {
    let mut s = format!("> {}", cli.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
    for a in args {
        if a.contains(' ') {
            s.push_str(&format!(" \"{a}\""));
        } else {
            s.push(' ');
            s.push_str(a);
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------

pub enum Event {
    /// A complete line of output (ANSI codes removed).
    Line(String),
    /// A progress update parsed from a carriage-return-terminated line.
    Progress(f32),
    /// Process ended. `None` if it was killed or could not be started.
    Done(Option<i32>),
}

pub struct Running {
    pub rx: Receiver<Event>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Running {
    pub fn kill(&self) {
        if let Ok(mut g) = self.child.lock()
            && let Some(c) = g.as_mut() {
                let _ = c.kill();
            }
    }
}

/// Start the CLI. Output arrives on `Running::rx`; `wake` is called after each
/// event so the UI can repaint.
pub fn spawn(cli: &Path, args: &[String], wake: impl Fn() + Send + Sync + 'static) -> Running {
    let (tx, rx) = mpsc::channel();
    let wake = Arc::new(wake);
    let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

    let mut cmd = Command::new(cli);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(Event::Line(format!("Error: could not start {}: {e}", cli.display())));
            let _ = tx.send(Event::Done(None));
            wake();
            return Running { rx, child: child_slot };
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    *child_slot.lock().unwrap() = Some(child);

    let mut readers = Vec::new();
    if let Some(s) = stdout {
        readers.push(spawn_reader(s, tx.clone(), wake.clone()));
    }
    if let Some(s) = stderr {
        readers.push(spawn_reader(s, tx.clone(), wake.clone()));
    }

    let slot = child_slot.clone();
    thread::spawn(move || {
        for r in readers {
            let _ = r.join();
        }
        // Readers hit EOF; collect the exit status.
        let code = loop {
            let mut g = slot.lock().unwrap();
            match g.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(st))) => break st.code(),
                Some(Ok(None)) => {}
                _ => break None,
            }
            drop(g);
            thread::sleep(std::time::Duration::from_millis(20));
        };
        let _ = tx.send(Event::Done(code));
        wake();
    });

    Running { rx, child: child_slot }
}

fn spawn_reader(
    mut r: impl Read + Send + 'static,
    tx: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut line: Vec<u8> = Vec::new();
        // Windows output ends lines in "\r\n": the '\r' already emitted the
        // line, so the '\n' right after it must not emit an empty one.
        let mut after_cr = false;
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for &b in &buf[..n] {
                let was_cr = std::mem::replace(&mut after_cr, b == b'\r');
                match b {
                    b'\n' if was_cr && line.is_empty() => {}
                    b'\n' => {
                        emit_line(&line, &tx);
                        line.clear();
                    }
                    b'\r' => {
                        // Progress bars redraw with '\r'. Report the percentage
                        // and drop the line instead of filling the log.
                        let s = clean(&line);
                        if let Some(p) = crate::parse::progress_percent(&s) {
                            let _ = tx.send(Event::Progress(p));
                        } else if !s.trim().is_empty() {
                            let _ = tx.send(Event::Line(s));
                        }
                        line.clear();
                    }
                    _ => line.push(b),
                }
            }
            wake();
        }
        if !line.is_empty() {
            emit_line(&line, &tx);
        }
        wake();
    })
}

fn emit_line(raw: &[u8], tx: &Sender<Event>) {
    let s = clean(raw);
    if let Some(p) = crate::parse::progress_percent(&s) {
        let _ = tx.send(Event::Progress(p));
        // Keep the final 100% line out of the log too.
        return;
    }
    let _ = tx.send(Event::Line(s));
}

/// Lossy UTF-8 plus removal of ANSI escape sequences (the CLI colours errors).
fn clean(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // Skip parameters up to the final byte (@ through ~).
                for c2 in chars.by_ref() {
                    if ('@'..='~').contains(&c2) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn flashable_extensions() {
        use std::path::Path;
        for ok in ["a.hex", "B.HEX", r"C:\fw\app.elf", "x.bin", "y.srec", "z.s19", "w.axf"] {
            assert!(super::can_flash(Path::new(ok)), "{ok}");
        }
        for bad in ["notes.txt", "log.csv", "app", "fw.hex.bak", "pic.png", ".hex"] {
            assert!(!super::can_flash(Path::new(bad)), "{bad}");
        }
    }
    use super::*;

    /// Real bytes from 2.23.0 on Windows (`-ob displ`): CRLF line ends and a
    /// CP437 progress bar (0xB1 empty, 0xDB full) redrawn with a bare CR.
    #[test]
    fn uid_args() {
        let a = args_read_uid(&conn(), 0x1FFF_7590);
        assert_eq!(&a[a.len() - 3..], ["-r32", "0x1FFF7590", "12"]);
    }

    #[test]
    fn reader_crlf_and_progress_2_23() {
        let mut raw = b"  Size          : 112 Bytes\r\n\r\n".to_vec();
        raw.extend([0xB1; 50]);
        raw.extend(b" 0%\r");
        raw.extend([0xDB; 50]);
        raw.extend(b" 100%\r\n\r\n\r\nOPTION BYTES BANK: 0\r\n");
        let (tx, rx) = mpsc::channel();
        spawn_reader(std::io::Cursor::new(raw), tx, Arc::new(|| {})).join().unwrap();
        let (mut lines, mut prog) = (vec![], vec![]);
        for ev in rx.try_iter() {
            match ev {
                Event::Line(l) => lines.push(l),
                Event::Progress(p) => prog.push(p),
                Event::Done(_) => {}
            }
        }
        assert_eq!(prog, vec![0.0, 1.0]);
        // No blank line after each CRLF, and no bar characters in the log.
        assert_eq!(lines, vec!["  Size          : 112 Bytes", "OPTION BYTES BANK: 0"]);
    }

    fn conn() -> Connection {
        Connection {
            serial: Some("066DFF555654725187131726".into()),
            port: Port::Swd,
            mode: ConnectMode::UnderReset,
            reset: ResetMode::Hardware,
            freq_khz: 4000,
        }
    }

    #[test]
    fn connect_args() {
        assert_eq!(
            conn().args(),
            ["-c", "port=SWD", "sn=066DFF555654725187131726", "mode=UR", "reset=HWrst", "freq=4000"]
        );
        // Connect / Info lets the core run again, unless it never stopped.
        assert_eq!(args_connect_info(&conn()).last().map(String::as_str), Some("-run"));
        let hot = Connection { mode: ConnectMode::HotPlug, ..conn() };
        assert!(!args_connect_info(&hot).contains(&"-run".to_string()));
    }

    #[test]
    fn flash_args_hex_and_bin() {
        let mut o = FlashOpts {
            file: "fw.hex".into(),
            bin_address: 0x0800_0000,
            mass_erase: true,
            verify: true,
            reset_after: true,
            external_loader: None,
        };
        let a = args_flash(&conn(), &o);
        assert_eq!(&a[6..], ["-e", "all", "-d", "fw.hex", "-v", "-rst"]);

        o.file = "fw.BIN".into();
        let a = args_flash(&conn(), &o);
        assert_eq!(&a[6..], ["-e", "all", "-d", "fw.BIN", "0x08000000", "-v", "-rst"]);
    }

    #[test]
    fn read_args() {
        let a = args_read(&conn(), 0x0800_0000, 128 * 1024, Path::new("out.hex"));
        assert_eq!(&a[6..], ["-u", "0x08000000", "0x20000", "out.hex"]);
    }

    #[test]
    fn strips_ansi() {
        assert_eq!(clean(b"\x1b[31mError: no target\x1b[0m  "), "Error: no target");
    }
}

#[cfg(all(test, unix))]
mod spawn_tests {
    use super::*;

    #[test]
    fn streams_lines_progress_and_exit_code() {
        let r = spawn(
            Path::new("/bin/sh"),
            &["-c".into(), "printf 'Erasing\\r  ##  50%%\\r  ####  100%%\\nError: boom\\n' ; echo oops >&2; exit 3".into()],
            || {},
        );
        let mut lines = vec![];
        let mut prog = vec![];
        let code = loop {
            match r.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
                Event::Line(l) => lines.push(l),
                Event::Progress(p) => prog.push(p),
                Event::Done(c) => break c,
            }
        };
        assert_eq!(code, Some(3));
        assert!(lines.contains(&"Erasing".to_string()));
        assert!(lines.contains(&"Error: boom".to_string()));
        assert!(lines.contains(&"oops".to_string()));
        assert_eq!(prog, vec![0.5, 1.0]);
    }
}
