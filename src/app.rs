//! The egui front end. Holds UI state, starts one CLI job at a time, and
//! reacts to each job's output when it finishes.

use crate::cli::{self, ConnectMode, Connection, FlashOpts, Port, ResetMode, Running};
use crate::parse::{self, DeviceInfo, MemRegion, OptionByte, Probe};
use crate::proglog::{self, Record};
use crate::settings::{self, Settings};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const DEFAULT_BASE: u64 = 0x0800_0000;
use crate::theme::{BG as ON_COLOUR, BG_DARK, COMMENT, CURRENT, FG, GREEN, ORANGE as AMBER, PURPLE, RED};
use crate::{instance, tray, update};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Shown in the About section of the Settings tab.
const CHANGELOG: &str = include_str!("../CHANGELOG.md");
/// The pad's window title (it has no title bar; this finds it to move it).
const PAD_TITLE: &str = "dropflash pad";

/// "dropflash 0.2.0": the window title when nothing is going on.
pub fn title_base() -> String {
    format!("dropflash {VERSION}")
}

/// The window icon: the same image build.rs embeds in the exe.
pub fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()
}

/// Where a file came from, which decides what happens to it.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// Dropped on the main window.
    Window,
    /// Dropped on the Drop Pad.
    Pad,
    /// Handed over by a later launch (a file dropped on the exe or a shortcut).
    Launch,
}

#[derive(Clone, PartialEq)]
enum JobKind {
    ListProbes,
    Connect,
    Flash,
    Read(PathBuf),
    Erase,
    Reset,
    ObDisplay,
    ObWrite,
    /// A hot-plug connect to one probe (by serial) to see what it is wired to.
    Identify(String),
    /// Read the chip's unique ID at this address after a flash, for the
    /// programming log.
    ReadUid(u32),
}

impl JobKind {
    fn label(&self) -> &'static str {
        match self {
            JobKind::ListProbes => "Probe scan",
            JobKind::Connect => "Connect",
            JobKind::Flash => "Flash",
            JobKind::Read(_) => "Read",
            JobKind::Erase => "Mass erase",
            JobKind::Reset => "Reset",
            JobKind::ObDisplay => "Read option bytes",
            JobKind::ObWrite => "Write option byte",
            JobKind::Identify(_) => "Identify",
            JobKind::ReadUid(_) => "Read chip UID",
        }
    }

    /// For the status box while it runs.
    fn doing(&self) -> &'static str {
        match self {
            JobKind::ListProbes => "Scanning for ST-LINKs",
            JobKind::Connect => "Connecting",
            JobKind::Flash => "Flashing",
            JobKind::Read(_) => "Reading flash",
            JobKind::Erase => "Mass erasing",
            JobKind::Reset => "Resetting",
            JobKind::ObDisplay => "Reading option bytes",
            JobKind::ObWrite => "Writing option byte",
            JobKind::Identify(_) => "Identifying probes",
            JobKind::ReadUid(_) => "Reading chip UID",
        }
    }
}

/// Paint a status box: `fill` over `rect`, `text` centred in `text_rect`
/// (shrunk to fit), and a progress bar along the bottom if given.
#[allow(clippy::too_many_arguments)]
fn paint_status(
    ui: &egui::Ui,
    rect: egui::Rect,
    text_rect: egui::Rect,
    fill: Color32,
    text: &str,
    colour: Color32,
    progress: Option<f32>,
    size: f32,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, fill);
    if let Some(p) = progress {
        let mut bar = rect.shrink(8.0);
        bar.set_top(bar.bottom() - 6.0);
        painter.rect_filled(bar, 3.0, BG_DARK);
        bar.set_width(bar.width() * p.clamp(0.0, 1.0));
        painter.rect_filled(bar, 3.0, PURPLE);
    }
    // Long messages (a failure with its hint) get smaller type, not more room.
    let size = match text.chars().count() {
        n if n > 90 => size * 0.62,
        n if n > 50 => size * 0.75,
        _ => size,
    };
    // A second line (the step a flash is on) is set smaller.
    let (head, tail) = text.split_once('\n').map_or((text, None), |(h, t)| (h, Some(t)));
    let mut job = egui::text::LayoutJob::default();
    let fmt = |s: f32| egui::TextFormat::simple(egui::FontId::proportional(s), colour);
    job.append(head, 0.0, fmt(size));
    if let Some(t) = tail {
        job.append(&format!("\n{t}"), 0.0, fmt((size * 0.72).max(13.0)));
    }
    job.wrap.max_width = text_rect.width() - 20.0;
    job.halign = egui::Align::Center;
    let galley = painter.layout_job(job);
    let pos = egui::pos2(text_rect.center().x, text_rect.center().y - galley.size().y / 2.0);
    painter.galley(pos, galley, colour);
}

struct Job {
    kind: JobKind,
    run: Running,
    lines: Vec<String>,
    progress: Option<f32>,
    /// A background check (probe scan, Identify, UID read): its command and
    /// output stay out of the log unless something goes wrong, and the
    /// status box doesn't show it.
    quiet: bool,
    /// The command line, for the log if a quiet job fails.
    cmd: String,
    /// The step the CLI says it's on (Erasing, Programming, Verifying…).
    phase: Option<&'static str>,
}

/// A flash attempt being logged: the row so far and when it started.
struct Attempt {
    rec: Record,
    started: std::time::Instant,
}

struct Outcome {
    ok: bool,
    text: String,
}

enum Confirm {
    MassErase,
    RdpRegress,
    ObWrite { name: String, value: String },
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Flash,
    Read,
    Tools,
    OptionBytes,
    /// The programming log (CSV), read-only.
    Logs,
    Settings,
}

pub struct App {
    s: Settings,
    cli: Option<PathBuf>,
    probes: Vec<Probe>,
    /// ST-LINKs the CLI listed but could not open (shown greyed out).
    blocked_probes: Vec<Probe>,
    /// `None` until a probe is known to be the right one: with several
    /// probes the user must pick, and a probe that vanishes is never
    /// silently replaced by another.
    probe_idx: Option<usize>,
    device: Option<DeviceInfo>,
    regions: Vec<MemRegion>,
    obs: Vec<OptionByte>,
    ob_edits: HashMap<String, String>,
    loaders: Vec<PathBuf>,
    loader_idx: Option<usize>,

    file: String,
    read_addr: String,
    read_size: String,

    log: Vec<String>,
    job: Option<Job>,
    outcome: Option<Outcome>,
    tab: Tab,
    confirm: Option<Confirm>,

    /// Flash as soon as the probe scan finishes (launch with a file).
    auto_flash: bool,
    /// Several probes and an automatic flash: ask which one first.
    pick_probe: bool,
    /// Flash on the next frame (after a scan found exactly one probe).
    pending_flash: bool,
    /// Serials Identify has still to check, one CLI call each.
    identify_queue: Vec<String>,
    /// Set when dropflash itself stopped a call because the probe read 0 V,
    /// so that finish() can tell it from the user pressing Cancel.
    cut_short: bool,
    /// Set when the user pressed Cancel. A killed process reports exit
    /// code 1 on Windows, so finish() can't tell a Cancel from its code.
    user_cancel: bool,
    /// Set when dropflash stopped a background Identify to run something
    /// the user asked for: finish() then ignores it.
    preempted: bool,
    /// Identify calls from the queue run in the background (no log output).
    identify_quiet: bool,
    /// Refresh was pressed: label every probe after the scan, and log each
    /// probe's label even if it hasn't changed.
    identify_all: bool,
    /// A command the user asked for while a background check ran.
    queued: Option<(JobKind, Vec<String>)>,
    /// When the last automatic check (scan + Identify) started.
    last_auto_check: Option<Instant>,
    /// The quiet scan running now is the first half of an automatic check:
    /// read the targets after it. (A Live status scan alone doesn't.)
    scan_then_identify: bool,
    /// When Live status last listed the ST-LINKs.
    last_live_scan: Instant,
    /// Run Identify once, after the first probe scan.
    identify_at_start: bool,
    /// A dropped or forwarded file is waiting for a probe scan or Identify
    /// to finish before it flashes.
    flash_requested: bool,

    /// The file the status box last spoke about. Loading another one clears
    /// a PASS/FAIL, so it never looks as if the new file was flashed.
    file_shown: String,

    // -- tray, Drop Pad and single instance ---------------------------------
    /// Files handed over by later launches of dropflash.
    listener: Option<instance::Listener>,
    /// The tray icon, if the shell took it (Windows only).
    tray: Option<tray::Tray>,
    tray_rx: mpsc::Receiver<tray::Event>,
    /// A double-click starts with a click: ignore clicks until then.
    ignore_click_until: Instant,
    /// The main window is on screen (false: hidden in the tray).
    main_visible: bool,
    /// The user asked to quit (tray menu): don't close to the tray.
    quitting: bool,
    tray_hint_shown: bool,
    icon: Arc<egui::IconData>,
    /// The pad is open (its own small always-on-top window).
    pad_open: bool,
    /// Where to move the pad once its window exists, in physical pixels.
    pad_place: Option<(i32, i32)>,
    /// The pad's first position, in points (a guess until it is moved there).
    pad_guess: egui::Pos2,
    /// Give the pad focus once it exists.
    pad_focus: bool,
    /// The pad came up because a drag reached the tray icon: close it again if
    /// the drag ends without a drop on it. Holds when the button came up.
    pad_peek: bool,
    peek_released: Option<Instant>,
    /// A file reached the pad while something else ran, so it was only
    /// loaded: the pad offers a Flash button.
    pad_confirm: bool,
    /// Started with --tray: hide the window on the first frames (eframe
    /// shows it after its first paint whatever the builder said).
    hide_at_start: bool,
    /// Where the divider was last drawn (window y, points): a file dropped
    /// above it is loaded, below it flashed. None on tabs without one.
    drop_split: Option<f32>,
    /// When the window was last put back to a usable size.
    last_size_fix: Instant,

    // -- update check --------------------------------------------------------
    next_update_check: Instant,
    update_rx: Option<mpsc::Receiver<Option<String>>>,
    /// The newest release GitHub reported, once a check has worked.
    latest_release: Option<String>,
    update_failed: bool,

    // -- programming log ---------------------------------------------------
    /// Not saved in the settings: it changes with every board.
    board_sn: String,
    pc_name: String,
    hashes: proglog::HashCache,
    attempt: Option<Attempt>,
    /// After a flash, read the chip UID at this address, then write the row.
    pending_uid: Option<u32>,
    /// The connected chip's unique ID, from the read after a flash or a
    /// Connect / Info. Cleared with the device line.
    uid: Option<String>,
    /// Rows that couldn't be written yet (log open in Excel); retried.
    pending_rows: Vec<Record>,
    last_log_retry: std::time::Instant,
    /// The last target each probe reported, by serial, for the probe list.
    seen: HashMap<String, String>,
    was_focused: bool,

    // -- Logs tab ------------------------------------------------------------
    /// The log as last read, or why it couldn't be.
    logs: Option<Result<proglog::LogTable, String>>,
    /// Another CSV picked to view; `None`: this PC's log.
    logs_other: Option<PathBuf>,
    /// Size and time of the file when last read: reread when they change.
    logs_stamp: Option<(u64, Option<std::time::SystemTime>)>,
    logs_checked: Instant,
    logs_search: String,
    /// "" = every result, else "pass", "fail" or "aborted".
    logs_result: &'static str,
    /// The row picked for details, by index in the file's rows.
    logs_sel: Option<usize>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        file_arg: Option<PathBuf>,
        force_auto: bool,
        start_in_tray: bool,
        listener: Option<instance::Listener>,
    ) -> Self {
        crate::theme::apply(&cc.egui_ctx);
        if let Some(l) = &listener {
            let ctx = cc.egui_ctx.clone();
            l.set_waker(move || ctx.request_repaint());
        }
        let (tray_tx, tray_rx) = mpsc::channel();
        let tray = {
            let ctx = cc.egui_ctx.clone();
            tray::Tray::start(&title_base(), move |e| {
                let _ = tray_tx.send(e);
                ctx.request_repaint();
            })
        };
        let s = Settings::load();
        let cli = resolve_cli(&s);
        let loaders = cli.as_deref().map(cli::list_external_loaders).unwrap_or_default();

        let file = file_arg
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| s.last_file.clone());
        let auto_flash = file_arg.is_some() && (force_auto || s.flash_on_launch);

        let mut app = Self {
            s,
            cli,
            probes: vec![],
            blocked_probes: vec![],
            probe_idx: None,
            device: None,
            regions: vec![],
            obs: vec![],
            ob_edits: HashMap::new(),
            loaders,
            loader_idx: None,
            file,
            read_addr: format!("0x{DEFAULT_BASE:08X}"),
            read_size: String::new(),
            log: vec![],
            job: None,
            outcome: None,
            tab: Tab::Flash,
            confirm: None,
            auto_flash,
            pick_probe: false,
            pending_flash: false,
            identify_queue: vec![],
            cut_short: false,
            user_cancel: false,
            preempted: false,
            identify_quiet: true,
            identify_all: false,
            queued: None,
            last_auto_check: None,
            scan_then_identify: false,
            last_live_scan: Instant::now(),
            identify_at_start: true,
            flash_requested: false,
            file_shown: String::new(),
            listener,
            tray,
            tray_rx,
            ignore_click_until: Instant::now(),
            main_visible: true,
            quitting: false,
            tray_hint_shown: false,
            icon: Arc::new(icon()),
            pad_open: false,
            pad_place: None,
            pad_guess: egui::Pos2::ZERO,
            pad_focus: false,
            pad_peek: false,
            peek_released: None,
            pad_confirm: false,
            drop_split: None,
            hide_at_start: false,
            last_size_fix: Instant::now(),
            next_update_check: Instant::now() + Duration::from_secs(15),
            update_rx: None,
            latest_release: None,
            update_failed: false,
            board_sn: String::new(),
            pc_name: proglog::pc_name(),
            hashes: proglog::HashCache::default(),
            attempt: None,
            pending_uid: None,
            uid: None,
            pending_rows: vec![],
            last_log_retry: std::time::Instant::now(),
            seen: HashMap::new(),
            was_focused: true,
            logs: None,
            logs_other: None,
            logs_stamp: None,
            logs_checked: Instant::now(),
            logs_search: String::new(),
            logs_result: "",
            logs_sel: None,
        };
        app.file_shown = app.file.clone();

        if app.cli.is_none() {
            app.log.push(
                "STM32_Programmer_CLI was not found. Install STM32CubeProgrammer or set its path in Settings."
                    .into(),
            );
            app.tab = Tab::Settings;
            app.auto_flash = false;
        } else {
            app.auto_check(&cc.egui_ctx);
        }
        // --tray (start with Windows): stay in the tray, no window. Without a
        // tray icon there'd be no way back to it, so show it after all.
        if start_in_tray && file_arg.is_none() {
            if app.tray.is_some() {
                app.main_visible = false;
                app.hide_at_start = true;
            } else {
                app.show_main(&cc.egui_ctx);
            }
        }
        app
    }

    // -- jobs ----------------------------------------------------------------

    fn connection(&self) -> Connection {
        Connection {
            serial: self.selected_probe().map(|p| p.serial.clone()),
            port: self.s.port,
            mode: self.s.mode,
            reset: self.s.reset,
            freq_khz: self.s.freq_khz,
        }
    }

    fn selected_probe(&self) -> Option<&Probe> {
        self.probe_idx.and_then(|i| self.probes.get(i))
    }

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// A job the user can see running (not a background check).
    fn busy_loud(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !j.quiet)
    }

    /// Make way for something the user asked for: a background Identify is
    /// stopped (a hot-plug connect is safe to cut off); a probe scan or UID
    /// read is left to finish, which takes a moment. Returns whether a
    /// background job is still running.
    fn make_way(&mut self) -> bool {
        let Some(j) = self.job.as_ref().filter(|j| j.quiet) else { return false };
        if matches!(j.kind, JobKind::Identify(_)) && !self.preempted {
            j.run.kill();
            self.preempted = true;
        }
        if self.identify_quiet {
            self.identify_queue.clear();
        }
        true
    }

    fn start(&mut self, kind: JobKind, args: Vec<String>, ctx: &egui::Context) {
        // The user's request waits for a background check to get out of the way.
        if self.make_way() {
            self.queued = Some((kind, args));
            ctx.request_repaint();
            return;
        }
        self.start_with(kind, args, false, ctx);
    }

    /// A background check: nothing in the log or the status box unless it fails.
    fn start_quiet(&mut self, kind: JobKind, args: Vec<String>, ctx: &egui::Context) {
        self.start_with(kind, args, true, ctx);
    }

    /// The automatic check when dropflash starts, its window comes back or the
    /// pad opens: list the ST-LINKs, then hot-plug read each probe's target
    /// so names and voltages are current. At most every 5 s. The same as
    /// Refresh, but quiet.
    fn auto_check(&mut self, ctx: &egui::Context) {
        if self.busy() || self.cli.is_none() || self.pick_probe || !self.identify_queue.is_empty() {
            return;
        }
        if self.last_auto_check.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        self.last_auto_check = Some(Instant::now());
        self.last_live_scan = Instant::now();
        self.scan_then_identify = true;
        self.start_quiet(JobKind::ListProbes, cli::args_list_probes(), ctx);
    }

    /// Live status (a setting): while the window or the pad is up and nothing
    /// runs, list the ST-LINKs every 2 s (USB only, targets untouched) and
    /// read their targets every 10 s.
    fn live_tick(&mut self, ctx: &egui::Context) {
        if !self.s.live_status {
            return;
        }
        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        if !(self.pad_open || (self.main_visible && !minimized)) {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        if self.busy() || self.cli.is_none() || self.pick_probe || !self.identify_queue.is_empty()
            || self.queued.is_some() || self.pending_flash || self.flash_requested || self.pending_uid.is_some()
        {
            return;
        }
        if self.last_auto_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            self.auto_check(ctx);
        } else if self.last_live_scan.elapsed() >= Duration::from_secs(2) {
            self.last_live_scan = Instant::now();
            self.scan_then_identify = false;
            self.start_quiet(JobKind::ListProbes, cli::args_list_probes(), ctx);
        }
    }

    fn start_with(&mut self, kind: JobKind, args: Vec<String>, quiet: bool, ctx: &egui::Context) {
        let Some(cli) = self.cli.clone() else {
            self.outcome = Some(Outcome { ok: false, text: "CubeProgrammer CLI not found".into() });
            return;
        };
        if self.busy() {
            return;
        }
        // Without sn= the CLI uses its first probe, which is choosing by index.
        let names_its_probe = matches!(kind, JobKind::ListProbes | JobKind::Identify(_));
        if !names_its_probe && self.selected_probe().is_none() && self.probes.len() > 1 {
            self.outcome = Some(Outcome { ok: false, text: "Choose an ST-LINK first".into() });
            return;
        }
        // A UID read belongs to the flash before it: keep its result showing.
        // Scans and Identify neither pass nor fail, so they leave it too.
        if !matches!(kind, JobKind::ListProbes | JobKind::ReadUid(_) | JobKind::Identify(_)) {
            self.outcome = None;
            self.s.save();
        }
        let cmd = cli::display_cmd(&cli, &args);
        if !quiet {
            self.log.push(String::new());
            self.log.push(cmd.clone());
        }
        let ctx = ctx.clone();
        let run = cli::spawn(&cli, &args, move || ctx.request_repaint());
        self.job = Some(Job { kind, run, lines: vec![], progress: None, quiet, cmd, phase: None });
    }

    /// The probe a job talks to, if it connects to a target at all.
    fn job_serial(&self, kind: &JobKind) -> Option<String> {
        match kind {
            JobKind::ListProbes => None,
            JobKind::Identify(sn) => Some(sn.clone()),
            _ => self.selected_probe().map(|p| p.serial.clone()),
        }
    }

    fn poll(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        let mut done = None;
        let mut target_line = false;
        while let Ok(ev) = job.run.rx.try_recv() {
            match ev {
                cli::Event::Line(l) => {
                    let volts = parse::line_voltage(&l);
                    // With 0 V on the probe the CLI retries for about 15 s
                    // before it gives up, and nothing can work: stop it now.
                    // Nothing has been written at that point (the voltage is
                    // read before the connect).
                    if job.kind != JobKind::ListProbes && volts.is_some_and(|v| v < 0.5) && !self.cut_short {
                        self.cut_short = true;
                        job.run.kill();
                    }
                    if let Some(ph) = parse::line_phase(&l) {
                        // Each step's progress bar starts again from 0.
                        if job.phase != Some(ph) {
                            job.progress = None;
                        }
                        job.phase = Some(ph);
                    }
                    let lower = l.to_ascii_lowercase();
                    target_line |= volts.is_some() || lower.contains("device id") || lower.contains("device name");
                    job.lines.push(l.clone());
                    if !job.quiet {
                        self.log.push(l);
                    }
                }
                cli::Event::Progress(p) => job.progress = Some(p),
                cli::Event::Done(code) => done = Some(code),
            }
        }
        // Keep the probe's label and the device line current while the job
        // runs (a flash can take a while), not only when it ends.
        // (Identify reports when it ends: it's quick, and finish() compares
        // with the old label.)
        if target_line && let Some(job) = self.job.as_ref().filter(|j| !matches!(j.kind, JobKind::Identify(_))) {
            let out = job.lines.join("\n");
            if let (Some(sn), Some(t)) = (self.job_serial(&job.kind), parse::target_summary(&out)) {
                let selected = self.selected_probe().is_some_and(|p| p.serial == sn);
                self.seen.insert(sn, t);
                let d = parse::parse_device_info(&out);
                if selected && d.device_id.is_some() && !d.name.is_empty() {
                    self.set_device(d);
                } else if selected && d.device_id.is_none() {
                    self.clear_device();
                }
            }
        }
        if let Some(code) = done {
            let job = self.job.take().unwrap();
            self.finish(job, code);
        }
    }

    fn finish(&mut self, job: Job, code: Option<i32>) {
        if std::mem::take(&mut self.preempted) {
            // Stopped to make way for the user's command: nothing to report.
            self.cut_short = false;
            self.user_cancel = false;
            return;
        }
        // Cancel: report it as stopped (None), whatever the exit code.
        let code = if std::mem::take(&mut self.user_cancel) { None } else { code };
        // Stopped at 0 V: a failure, not a Cancel.
        let cut_short = std::mem::take(&mut self.cut_short);
        let code = if cut_short { Some(1) } else { code };
        if cut_short && !job.quiet {
            self.log.push("-- 0 V on the ST-LINK: stopped here rather than wait about 15 s for the CLI to give up.".into());
        }
        let ok = code == Some(0) && !parse::has_error(&job.lines);
        let out = job.lines.join("\n");
        // A background check that went wrong: show what it ran and said.
        // (Identify reports through the probe's label instead.)
        if job.quiet && !ok && !matches!(job.kind, JobKind::Identify(_)) {
            self.log.push(String::new());
            self.log.push(job.cmd.clone());
            self.log.extend(job.lines.iter().cloned());
        }

        // Every command that connects prints the device block, so refresh it.
        // (Identify may be talking to a probe other than the selected one.)
        if !matches!(job.kind, JobKind::ListProbes | JobKind::Identify(_)) {
            let d = parse::parse_device_info(&out);
            if d.device_id.is_some() {
                self.set_device(d);
            } else if parse::target_summary(&out).is_some() {
                // The probe answered but no chip did (0 V, nothing on SWD):
                // the old device line would be stale.
                self.clear_device();
            }
            if let (Some(sn), Some(t)) = (self.selected_probe().map(|p| p.serial.clone()), parse::target_summary(&out)) {
                self.seen.insert(sn, t);
            }
        }

        let status = match code {
            Some(c) => format!("exit code {c}"),
            None => "stopped".into(),
        };

        match &job.kind {
            JobKind::ListProbes => {
                let (usable, unusable): (Vec<Probe>, Vec<Probe>) =
                    parse::parse_probes(&out).into_iter().partition(Probe::usable);
                let before: Vec<&str> = self.probes.iter().map(|p| p.serial.as_str()).collect();
                let after: Vec<&str> = usable.iter().map(|p| p.serial.as_str()).collect();
                let changed = before != after || self.blocked_probes.len() != unusable.len();
                // A background scan only reports a change.
                if job.quiet && changed {
                    self.log.push(match after.len() {
                        0 => "No ST-LINK found".to_string(),
                        _ => format!("ST-LINK(s): {}", after.join(", ")),
                    });
                }
                if !unusable.is_empty() && (changed || !job.quiet) {
                    self.log.push(format!(
                        "{} ST-LINK(s) listed but not usable: the CLI could not open them (usually because another program has them open), so no serial number was read and dropflash cannot select them.",
                        unusable.len()
                    ));
                }
                let prev = self.selected_probe().map(|p| p.serial.clone());
                self.probes = usable;
                self.blocked_probes = unusable;
                // Label every probe with its target once, at startup. The ui
                // loop runs this queue before a pending flash.
                if std::mem::take(&mut self.identify_at_start) || (self.identify_all && !self.probes.is_empty()) {
                    self.identify_queue = self.probes.iter().map(|p| p.serial.clone()).collect();
                    self.identify_quiet = true;
                } else {
                    self.identify_all = false;
                }
                // Keep the current probe, else the remembered one, else the
                // only one. Never fall back to "the first of several".
                let want = prev.clone().unwrap_or_else(|| self.s.last_serial.clone());
                self.probe_idx = pick_probe_index(&self.probes, &want);
                let now = self.selected_probe().map(|p| p.serial.clone());
                if prev.is_some() && prev != now {
                    self.clear_device();
                    let msg = format!("ST-LINK SN {} disconnected", prev.unwrap_or_default());
                    self.log.push(msg.clone());
                    self.outcome = Some(Outcome {
                        ok: false,
                        text: if now.is_none() && self.probes.len() > 1 {
                            format!("{msg}: choose an ST-LINK")
                        } else {
                            msg
                        },
                    });
                }
                // After a background scan, read every probe's target again
                // (selected first): power or wiring may have changed since.
                // Probes another program has open aren't in the list.
                if job.quiet && std::mem::take(&mut self.scan_then_identify) && self.identify_queue.is_empty() && !self.auto_flash {
                    let mut q: Vec<String> = self.probes.iter().map(|p| p.serial.clone()).collect();
                    if let Some(sn) = &now {
                        q.retain(|s| s != sn);
                        q.insert(0, sn.clone());
                    }
                    self.identify_queue = q;
                    self.identify_quiet = true;
                }
                if self.auto_flash {
                    self.auto_flash = false;
                    match self.probes.len() {
                        0 => {
                            self.outcome =
                                Some(Outcome { ok: false, text: "No ST-LINK found, nothing flashed".into() })
                        }
                        1 => self.pending_flash = true,
                        _ => self.pick_probe = true,
                    }
                }
                return;
            }
            JobKind::ReadUid(addr) => {
                let uid = proglog::parse_uid(&out, *addr);
                match self.attempt.as_mut() {
                    Some(a) => match &uid {
                        Some(u) => a.rec.chip_uid = u.clone(),
                        None => self.log.push("Couldn't read the chip UID; the log row leaves chip_uid blank.".into()),
                    },
                    // Connect / Info asked for it: say it in the log too.
                    None => self.log.push(match &uid {
                        Some(u) => format!("Chip UID: {u}"),
                        None => "Couldn't read the chip UID.".into(),
                    }),
                }
                if uid.is_some() {
                    self.uid = uid;
                }
                self.write_attempt();
                return;
            }
            JobKind::Identify(sn) => {
                let t = parse::target_summary(&out).unwrap_or_else(|| "did not answer".into());
                // In the background, only a change is worth a log line.
                if !job.quiet || self.identify_all || self.seen.get(sn) != Some(&t) {
                    self.log.push(format!("-- Identify {sn}: {t}"));
                }
                if self.identify_queue.is_empty() {
                    self.identify_all = false;
                }
                self.seen.insert(sn.clone(), t);
                if self.selected_probe().is_some_and(|p| &p.serial == sn) {
                    let d = parse::parse_device_info(&out);
                    if d.device_id.is_some() {
                        self.set_device(d);
                    } else {
                        // No chip answered: drop the old name and voltage
                        // rather than keep showing them, and the result
                        // that was about that chip.
                        self.clear_device();
                        self.outcome = None;
                    }
                }
                if code.is_none() {
                    // Cancelled by the user.
                    self.identify_queue.clear();
                }
                // No outcome: the banner is for pass/fail results, and Identify
                // neither passes nor fails. Its labels show in the probe list.
                return;
            }
            JobKind::Connect => {
                self.outcome = Some(Outcome {
                    ok,
                    text: if ok { "Connected".into() } else { format!("Connect failed ({status})") },
                });
                // Then read the chip's unique ID (hot plug, in the background).
                if ok && let Some(id) = self.device.as_ref().and_then(|d| d.device_id) {
                    match self.uid_addr_for(id) {
                        Some(addr) => self.pending_uid = Some(addr),
                        None => self.log.push(format!(
                            "No unique-ID address known for device 0x{id:03X}, so no chip UID. Add uid_addr to an [[overrides]] entry to fix that."
                        )),
                    }
                }
            }
            JobKind::Flash => {
                let name = PathBuf::from(&self.file)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.outcome = Some(Outcome {
                    ok,
                    text: if ok {
                        format!("PASS: {name} flashed{}", if self.s.verify { " and verified" } else { "" })
                    } else {
                        format!("FAIL: {name} ({status})")
                    },
                });
            }
            JobKind::Read(p) => {
                self.outcome = Some(Outcome {
                    ok,
                    text: if ok {
                        format!("Saved {}", p.display())
                    } else {
                        format!("Read failed ({status})")
                    },
                });
            }
            JobKind::ObDisplay => {
                self.obs = parse::parse_option_bytes(&out);
                self.ob_edits.clear();
                self.outcome = Some(Outcome {
                    ok: ok && !self.obs.is_empty(),
                    text: if ok {
                        format!("{} option bytes read", self.obs.len())
                    } else {
                        format!("Option byte read failed ({status})")
                    },
                });
            }
            k => {
                self.outcome = Some(Outcome {
                    ok,
                    text: format!("{} {}", k.label(), if ok { "done" } else { "failed" }),
                });
            }
        }
        if !ok
            && let (Some(o), Some(hint)) = (self.outcome.as_mut(), parse::failure_hint(&out))
        {
            o.text = format!("{}: {hint}", o.text);
        }
        self.log.push(format!("-- {} {} ({status})", job.kind.label(), if ok { "OK" } else { "FAILED" }));
        if job.kind == JobKind::Flash {
            self.flash_logged(ok, code, &out, &job.lines);
        }
    }

    // -- programming log -----------------------------------------------------

    fn log_path(&self) -> PathBuf {
        self.s.log_folder().join(proglog::file_name(&self.pc_name))
    }

    /// Fill in the attempt's row after the flash command ends, then read the
    /// chip UID (or write the row straight away if it can't be read).
    fn flash_logged(&mut self, ok: bool, code: Option<i32>, out: &str, lines: &[String]) {
        let outcome = self.outcome.as_ref().map(|o| o.text.clone()).unwrap_or_default();
        let Some(a) = self.attempt.as_mut() else { return };
        let d = parse::parse_device_info(out);
        let r = &mut a.rec;
        r.duration_s = format!("{:.1}", a.started.elapsed().as_secs_f64());
        r.cube_ver = proglog::cube_version(out).unwrap_or_default();
        if let Some(id) = d.device_id {
            r.chip_dev_id = format!("0x{id:03X}");
        }
        let cancelled = code.is_none();
        if ok {
            r.result = "pass".into();
        } else {
            r.result = if cancelled { "aborted" } else { "fail" }.into();
            r.failed_step = proglog::failed_step(out).into();
            let msg = if cancelled { "Cancelled by the user" } else { outcome.as_str() };
            r.error = proglog::error_text(msg, proglog::cli_error_line(lines));
        }
        // The UID says which chip this really was (whatever serial was typed), so read it
        // whenever the chip answered, pass or fail. Not after a Cancel.
        let uid_addr = d.device_id.and_then(|id| self.uid_addr_for(id));
        match (uid_addr, d.device_id) {
            (Some(addr), _) if !cancelled => self.pending_uid = Some(addr),
            (None, Some(id)) => {
                self.log.push(format!(
                    "No unique-ID address known for device 0x{id:03X}, so the log row leaves chip_uid blank. Add uid_addr to an [[overrides]] entry to fix that."
                ));
                self.write_attempt();
            }
            _ => self.write_attempt(),
        }
    }

    /// Where this device keeps its unique ID: an override's uid_addr, else
    /// the built-in table.
    fn uid_addr_for(&self, id: u32) -> Option<u32> {
        self.s
            .override_for(id)
            .and_then(|o| parse::parse_number(&o.uid_addr))
            .map(|a| a as u32)
            .or_else(|| proglog::uid_address(id))
    }

    /// The device line goes (no chip, another probe): so does its UID.
    fn clear_device(&mut self) {
        self.device = None;
        self.uid = None;
    }

    fn start_uid_read(&mut self, addr: u32, ctx: &egui::Context) {
        let mut c = self.connection();
        c.mode = cli::ConnectMode::HotPlug;
        self.start_quiet(JobKind::ReadUid(addr), cli::args_read_uid(&c, addr), ctx);
        if !matches!(self.job.as_ref().map(|j| &j.kind), Some(JobKind::ReadUid(_))) {
            self.write_attempt();
        }
    }

    /// Stamp the attempt's row and write it (or queue it if the file is locked).
    fn write_attempt(&mut self) {
        let Some(a) = self.attempt.take() else { return };
        let mut rec = a.rec;
        rec.timestamp_utc = parse::iso_utc_now();
        self.pending_rows.push(rec);
        self.flush_log();
    }

    /// Write queued rows in order. Stops at the first failure and keeps the
    /// rest for the next retry.
    fn flush_log(&mut self) {
        self.last_log_retry = std::time::Instant::now();
        let path = self.log_path();
        let was_waiting = self.pending_rows.len() > 1;
        while let Some(r) = self.pending_rows.first() {
            match proglog::append(&path, r) {
                Ok(()) => {
                    self.pending_rows.remove(0);
                }
                Err(e) => {
                    let msg = format!(
                        "Can't write the programming log {} ({e}). If it's open in Excel, close it: dropflash keeps the row and retries.",
                        path.display()
                    );
                    if self.log.last() != Some(&msg) {
                        self.log.push(msg);
                    }
                    return;
                }
            }
        }
        if was_waiting {
            self.log.push("Programming log: waiting rows written.".into());
        }
    }

    fn set_device(&mut self, d: DeviceInfo) {
        let id = d.device_id.unwrap_or(0);
        let changed = self.device.as_ref().and_then(|o| o.device_id) != d.device_id;
        if changed {
            self.uid = None;
        }
        let ov = self.s.override_for(id).cloned();

        let base = ov
            .as_ref()
            .and_then(|o| parse::parse_number(&o.flash_base))
            .unwrap_or(DEFAULT_BASE);
        let size = ov.as_ref().and_then(|o| parse::parse_number(&o.flash_size)).or(d.flash_size);

        if changed {
            self.regions = self
                .cli
                .as_deref()
                .and_then(cli::install_root)
                .map(|root| parse::db_regions(&root, id))
                .unwrap_or_default();
            self.read_addr = format!("0x{base:08X}");
            if let Some(sz) = size {
                self.read_size = format!("0x{sz:X}");
            }
            if let Some(o) = &ov
                && !o.note.is_empty() {
                    self.log.push(format!("Override for 0x{id:03X}: {}", o.note));
                }
        }
        self.device = Some(d);
    }

    fn do_flash(&mut self, ctx: &egui::Context) {
        // Wait for a background check to get out of the way (logic() retries).
        if self.make_way() {
            self.pending_flash = true;
            return;
        }
        let file = PathBuf::from(self.file.trim().trim_matches('"'));
        if !file.is_file() {
            self.outcome = Some(Outcome { ok: false, text: "Pick a file to flash first".into() });
            return;
        }
        if !cli::can_flash(&file) {
            let text = format!("{} isn't a firmware file", file_name(&self.file));
            self.log.push(format!("Not flashing {}: dropflash flashes {}.", file.display(), ext_list()));
            self.outcome = Some(Outcome { ok: false, text });
            return;
        }
        let bin_address = parse::parse_number(&self.s.bin_address).unwrap_or(DEFAULT_BASE);
        // Logging: hash the file and make sure the log can be written before
        // touching the chip, so no attempt goes unlogged.
        let mut attempt = None;
        if self.s.log_enabled {
            self.flush_log();
            let path = self.log_path();
            if !self.pending_rows.is_empty() || proglog::check_writable(&path).is_err() {
                self.outcome = Some(Outcome {
                    ok: false,
                    text: "Programming log is locked (open in Excel?). Close it, then flash again.".into(),
                });
                self.log.push(format!("Not flashing: can't write {}", path.display()));
                return;
            }
            let hashes = match self.hashes.get(&file, bin_address) {
                Ok(h) => h,
                Err(e) => {
                    self.outcome = Some(Outcome { ok: false, text: format!("Can't read the file: {e}") });
                    return;
                }
            };
            let s = &self.s;
            attempt = Some(Attempt {
                started: std::time::Instant::now(),
                rec: Record {
                    pc_name: self.pc_name.clone(),
                    script_rev: env!("CARGO_PKG_VERSION").into(),
                    hw_setup: s.log_hw_setup.trim().into(),
                    board: s.log_board.trim().into(),
                    board_sn: self.board_sn.trim().into(),
                    mcu: s.log_mcu.trim().into(),
                    app_file: file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    app_sha256: hashes.raw,
                    app_image_sha256: hashes.image.unwrap_or_default(),
                    app_addr: if cli::is_bin(&file) { format!("0x{bin_address:08X}") } else { String::new() },
                    port: s.port.arg().into(),
                    probe_sn: self.selected_probe().map(|p| p.serial.clone()).unwrap_or_default(),
                    operator: s.log_operator.trim().into(),
                    notes: s.log_notes.trim().into(),
                    ..Default::default()
                },
            });
        }
        self.s.last_file = file.display().to_string();
        self.s.add_recent(&self.s.last_file.clone());
        let opts = FlashOpts {
            file,
            bin_address,
            mass_erase: self.s.mass_erase,
            verify: self.s.verify,
            reset_after: self.s.reset_after,
            external_loader: self.loader_idx.and_then(|i| self.loaders.get(i).cloned()),
        };
        let args = cli::args_flash(&self.connection(), &opts);
        self.start(JobKind::Flash, args, ctx);
        if self.job.as_ref().is_some_and(|j| j.kind == JobKind::Flash) {
            self.attempt = attempt;
        }
    }

    /// Check the next probe in the Identify queue with a hot-plug connect
    /// (no halt, no reset).
    fn identify_next(&mut self, ctx: &egui::Context) {
        if self.identify_queue.is_empty() {
            return;
        }
        let sn = self.identify_queue.remove(0);
        let mut c = self.connection();
        c.serial = Some(sn.clone());
        c.mode = cli::ConnectMode::HotPlug;
        if self.identify_quiet {
            self.start_quiet(JobKind::Identify(sn), cli::args_connect(&c), ctx);
        } else {
            self.start(JobKind::Identify(sn), cli::args_connect(&c), ctx);
        }
    }

    /// Flash triggered by a drop or launch: ask which probe if there are several.
    fn auto_flash_now(&mut self, ctx: &egui::Context) {
        if self.probes.len() > 1 {
            self.pick_probe = true;
        } else {
            self.do_flash(ctx);
        }
    }

    /// A file dropped on the window or the pad, or handed over by a later
    /// launch. `flash`: flash it now (per the settings); otherwise just load
    /// it (the pad then offers a Flash button).
    fn open_file(&mut self, path: PathBuf, flash: bool, src: Source, ctx: &egui::Context) {
        if !cli::can_flash(&path) {
            // Not firmware: keep the file that was loaded, and say why.
            let text = format!("{} isn't a firmware file", file_name(&path.display().to_string()));
            self.log.push(format!("{text}: dropflash flashes {}.", ext_list()));
            if !self.busy_loud() {
                self.outcome = Some(Outcome { ok: false, text });
            }
            if src == Source::Launch && !self.main_visible {
                self.show_main(ctx);
            }
            return;
        }
        self.file = path.display().to_string();
        self.s.add_recent(&self.file.clone());
        // A new file: whatever the status box said was about the old one.
        self.file_shown = self.file.clone();
        if !self.busy_loud() {
            self.outcome = None;
        }
        self.tab = Tab::Flash;
        self.pad_confirm = false;
        if src == Source::Pad {
            self.pad_peek = false;
        }
        if !flash {
            match src {
                Source::Pad => self.pad_confirm = true,
                Source::Window => {}
                Source::Launch => self.show_main(ctx),
            }
            return;
        }
        // Results show in the main window if it's up, else on the pad.
        if src == Source::Launch && !self.main_visible {
            if self.tray.is_some() {
                self.open_pad(false, ctx);
            } else {
                self.show_main(ctx);
            }
        }
        match self.job.as_ref().filter(|j| !j.quiet).map(|j| &j.kind) {
            // A background check, scan or Identify is quick (and often just
            // started because the pad opened): flash when it's done.
            None | Some(JobKind::ListProbes | JobKind::Identify(_)) => {
                self.flash_requested = true;
                ctx.request_repaint();
            }
            Some(k) => {
                let name = file_name(&self.file);
                self.log.push(format!("{} is still running: {name} is loaded but not flashed.", k.label()));
                self.pad_confirm = src == Source::Pad;
            }
        }
    }

    // -- main window, tray and Drop Pad -------------------------------------

    fn show_main(&mut self, ctx: &egui::Context) {
        use egui::ViewportCommand as C;
        let root = egui::ViewportId::ROOT;
        ctx.send_viewport_cmd_to(root, C::Visible(true));
        ctx.send_viewport_cmd_to(root, C::Minimized(false));
        ctx.send_viewport_cmd_to(root, C::Focus);
        if !self.main_visible {
            self.main_visible = true;
            // Back from the tray counts as coming into focus: rescan.
            self.was_focused = false;
        }
        ctx.request_repaint();
    }

    /// Close the main window to the tray (dropflash keeps running).
    fn hide_main(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(false));
        self.main_visible = false;
        self.s.save();
        if !std::mem::take(&mut self.tray_hint_shown)
            && let Some(t) = &self.tray
        {
            t.notify(
                "dropflash is still running",
                if self.s.drop_pad {
                    "Click the tray icon for the Drop Pad, double-click for the window. Its right-click menu has Quit, \
                     and turns off closing to the tray."
                } else {
                    "Click the tray icon to open it again. Its right-click menu has Quit, and turns off closing to the tray."
                },
            );
        }
        self.tray_hint_shown = true;
    }

    /// Open the Drop Pad by the tray icon. `focus`: take the keyboard focus
    /// (a click); a drag passing over the icon must not.
    fn open_pad(&mut self, focus: bool, ctx: &egui::Context) {
        self.pad_focus |= focus;
        if self.pad_open {
            return;
        }
        self.pad_open = true;
        self.pad_peek = false;
        self.peek_released = None;
        self.place_pad(ctx);
        // With the main window hidden, nothing runs the ui that opens the
        // pad's window: ask for one pass anyway.
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
        // Opening the pad is like focusing the window: see what's plugged in.
        self.auto_check(ctx);
    }

    #[cfg(windows)]
    fn place_pad(&mut self, ctx: &egui::Context) {
        let anchor = self.tray.as_ref().and_then(tray::Tray::icon_rect);
        let (x, y) = crate::win::spot_near(anchor, (settings::PAD_SIZE[0], settings::PAD_SIZE[1]));
        let ppp = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0);
        self.pad_guess = egui::pos2(x as f32 / ppp, y as f32 / ppp);
        self.pad_place = Some((x, y));
    }

    #[cfg(not(windows))]
    fn place_pad(&mut self, _ctx: &egui::Context) {
        self.pad_guess = egui::pos2(100.0, 100.0);
    }

    fn close_pad(&mut self) {
        self.pad_open = false;
        self.pad_peek = false;
        self.pad_confirm = false;
        self.pad_place = None;
    }

    fn toggle_pad(&mut self, ctx: &egui::Context) {
        if self.pad_open {
            self.close_pad();
        } else {
            self.open_pad(true, ctx);
        }
    }

    fn on_tray(&mut self, e: tray::Event, ctx: &egui::Context) {
        use tray::Event as E;
        match e {
            E::Click if Instant::now() < self.ignore_click_until => {}
            E::Click if self.s.drop_pad => self.toggle_pad(ctx),
            E::Click | E::Open => self.show_main(ctx),
            E::DoubleClick => {
                self.ignore_click_until = Instant::now() + Duration::from_millis(600);
                self.close_pad();
                self.show_main(ctx);
            }
            E::DragHover if self.s.drop_pad => {
                if !self.pad_open {
                    self.open_pad(false, ctx);
                    self.pad_peek = true;
                }
            }
            E::DragHover => self.show_main(ctx),
            E::TogglePad => self.toggle_pad(ctx),
            E::ToggleCloseToTray => {
                self.s.close_to_tray = !self.s.close_to_tray;
                self.s.save();
            }
            E::OpenUpdate => {
                if let Some(v) = self.update_available() {
                    open_url(&update::release_url(&v));
                }
            }
            E::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            }
        }
    }

    /// Keep the tray's tooltip and menu in step with the app.
    fn sync_tray(&self) {
        let Some(t) = &self.tray else { return };
        let status = match (&self.job, &self.outcome) {
            (Some(j), _) => match j.progress {
                Some(p) => format!("{}… {:.0}%", j.kind.label(), p * 100.0),
                None => format!("{}…", j.kind.label()),
            },
            (None, Some(o)) => o.text.clone(),
            _ => String::new(),
        };
        let tip = if status.is_empty() { title_base() } else { format!("{}\n{status}", title_base()) };
        t.set_state(&tray::State {
            tip,
            pad_open: self.pad_open,
            close_to_tray: self.s.close_to_tray,
            update: self.update_available(),
        });
    }

    /// The pad that came up for a drag over the tray icon goes away again
    /// if the drag ends somewhere else.
    fn watch_peek(&mut self, ctx: &egui::Context) {
        if !self.pad_peek {
            return;
        }
        if mouse_down() {
            self.peek_released = None;
        } else {
            let at = *self.peek_released.get_or_insert_with(Instant::now);
            // The drop itself arrives just after the button comes up.
            if at.elapsed() > Duration::from_millis(700) {
                self.close_pad();
                return;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    /// After some remote-desktop reconnects Windows leaves the window shrunk
    /// to a sliver. Put it back to its saved size, on screen.
    fn guard_window_size(&mut self, ctx: &egui::Context) {
        if !self.main_visible || self.last_size_fix.elapsed() < Duration::from_secs(2) {
            return;
        }
        let (inner, minimized, maximized) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect, v.minimized, v.maximized)
        });
        if minimized == Some(true) || maximized == Some(true) {
            return;
        }
        let Some(r) = inner else { return };
        let [mw, mh] = settings::MIN_WINDOW;
        if r.width() >= mw - 8.0 && r.height() >= mh - 8.0 {
            return;
        }
        self.last_size_fix = Instant::now();
        use egui::ViewportCommand as C;
        let size = egui::Vec2::from(self.s.window_size());
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, C::MinInnerSize(settings::MIN_WINDOW.into()));
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, C::InnerSize(size));
        let pos = ctx.input(|i| i.viewport().outer_rect).map(|o| o.min);
        if let Some(p) = fit_on_screen(ctx, pos, size) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, C::OuterPosition(p));
        }
        self.log.push(format!(
            "The window had shrunk to {:.0}×{:.0}; put it back to {:.0}×{:.0}.",
            r.width(),
            r.height(),
            size.x,
            size.y
        ));
    }

    // -- update check --------------------------------------------------------

    fn update_available(&self) -> Option<String> {
        self.latest_release.clone().filter(|v| self.s.check_updates && update::is_newer(v, VERSION))
    }

    fn check_for_update(&mut self, ctx: &egui::Context) {
        if self.update_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(update::latest());
            ctx.request_repaint();
        });
        self.update_rx = Some(rx);
        self.next_update_check = Instant::now() + Duration::from_secs(24 * 60 * 60);
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.update_rx
            && let Ok(r) = rx.try_recv()
        {
            self.update_rx = None;
            self.update_failed = r.is_none();
            if r.is_some() {
                self.latest_release = r;
            }
        }
        if !self.s.check_updates {
            return;
        }
        let now = Instant::now();
        if now >= self.next_update_check {
            self.check_for_update(ctx);
        } else {
            ctx.request_repaint_after(self.next_update_check - now);
        }
    }

    fn do_read(&mut self, ctx: &egui::Context) {
        let (Some(addr), Some(size)) =
            (parse::parse_number(&self.read_addr), parse::parse_number(&self.read_size))
        else {
            self.outcome = Some(Outcome { ok: false, text: "Enter a start address and size".into() });
            return;
        };
        let stem = self
            .device
            .as_ref()
            .map(|d| d.name.replace(['/', '\\', ' '], "_"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "flash".into());
        let mut dlg = rfd::FileDialog::new()
            .add_filter("Intel HEX", &["hex"])
            .add_filter("Binary", &["bin"])
            .add_filter("Motorola S-record", &["srec"])
            .set_file_name(format!("{stem}_{}.hex", parse::timestamp()));
        if !self.s.read_dir.is_empty() {
            dlg = dlg.set_directory(&self.s.read_dir);
        }
        let Some(mut out) = dlg.save_file() else { return };
        if out.extension().is_none() {
            out.set_extension("hex");
        }
        if let Some(dir) = out.parent() {
            self.s.read_dir = dir.display().to_string();
        }
        let args = cli::args_read(&self.connection(), addr, size, &out);
        self.start(JobKind::Read(out), args, ctx);
    }
}

/// The probe to select after a scan: the one with serial `want` if present,
/// else the only probe, else none (the user must choose).
fn pick_probe_index(probes: &[Probe], want: &str) -> Option<usize> {
    probes
        .iter()
        .position(|p| !want.is_empty() && p.serial == want)
        .or(if probes.len() == 1 { Some(0) } else { None })
}

/// A probe's list entry, plus the last target it reported, if any.
/// A recent file in the menu: its name, then the folder it's in.
fn recent_label(p: &str) -> String {
    let path = std::path::Path::new(p);
    match path.parent().and_then(|d| d.file_name()) {
        Some(d) => format!("{}   ({})", file_name(p), d.to_string_lossy()),
        None => file_name(p),
    }
}

fn probe_label(p: &Probe, seen: &HashMap<String, String>) -> String {
    match seen.get(&p.serial) {
        Some(t) => format!("{}  ·  {t}", p.label()),
        None => p.label(),
    }
}

/// Where to put a window of `size` (points) wanted at `pos` so that it is
/// fully on screen: on the monitor holding its corner, clamped to that
/// monitor's work area. No `pos`, or a monitor that's gone: the top-right
/// corner of the primary monitor.
#[cfg(windows)]
fn fit_on_screen(ctx: &egui::Context, pos: Option<egui::Pos2>, size: egui::Vec2) -> Option<egui::Pos2> {
    let ppp = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0);
    let px = |v: f32| (v * ppp).round() as i32;
    // Point (0, 0) is always on the primary monitor.
    let probe = pos.map(|p| (px(p.x) + 8, px(p.y) + 8)).unwrap_or((0, 0));
    let (area, on_screen) = crate::win::work_area(probe.0, probe.1)?;
    let [l, t, r, b] = [area.left, area.top, area.right, area.bottom].map(|v| v as f32 / ppp);
    // Room for a title bar, which the inner size leaves out.
    let (w, h) = (size.x + 16.0, size.y + 40.0);
    Some(match pos {
        Some(p) if on_screen => egui::pos2(p.x.min(r - w).max(l), p.y.min(b - h).max(t)),
        _ => egui::pos2((r - w - 24.0).max(l), t + 24.0),
    })
}

#[cfg(not(windows))]
fn fit_on_screen(_ctx: &egui::Context, pos: Option<egui::Pos2>, _size: egui::Vec2) -> Option<egui::Pos2> {
    pos
}

/// Show a folder in the file manager.
/// Show a file selected in Explorer (or open its folder elsewhere).
fn show_in_folder(file: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(format!("/select,{}", file.display())).spawn();
    }
    #[cfg(not(windows))]
    if let Some(d) = file.parent() {
        open_folder(d);
    }
}

fn open_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let cmd = "explorer";
    #[cfg(not(windows))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

/// Open a web link in the default browser.
fn open_url(url: &str) {
    #[cfg(windows)]
    crate::win::open_url(url);
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// Is a mouse button held down (anywhere)? Always false off Windows.
fn mouse_down() -> bool {
    #[cfg(windows)]
    return crate::win::mouse_down();
    #[cfg(not(windows))]
    false
}

fn file_name(path: &str) -> String {
    PathBuf::from(path.trim().trim_matches('"'))
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// The divider between the tab content and the log (or About): drag it to
/// give one more room. Returns the new tab height while it is dragged.
fn divider(ui: &mut egui::Ui, top_h: f32) -> Option<f32> {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 10.0), egui::Sense::drag());
    let r = r.on_hover_cursor(egui::CursorIcon::ResizeVertical).on_hover_text("Drag to resize");
    let hot = r.hovered() || r.dragged();
    let stroke = if hot { egui::Stroke::new(2.0, PURPLE) } else { ui.visuals().widgets.noninteractive.bg_stroke };
    ui.painter().hline(rect.x_range(), rect.center().y, stroke);
    // A grip in the middle says it moves.
    let c = rect.center();
    for dx in [-8.0, 0.0, 8.0] {
        ui.painter().circle_filled(c + egui::vec2(dx, 0.0), 1.8, if hot { PURPLE } else { COMMENT });
    }
    r.dragged().then(|| top_h + r.drag_delta().y)
}

/// The name of dropflash's entry in the user's Run key.
#[cfg(windows)]
const RUN_VALUE: &str = "dropflash";

/// The flashable extensions, for messages: ".hex, .elf, …".
fn ext_list() -> String {
    cli::FLASH_EXTENSIONS.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ")
}

/// Where the pointer is during a file drag, in this window's points.
fn drag_pointer(ctx: &egui::Context) -> Option<egui::Pos2> {
    #[cfg(windows)]
    {
        let (inner, native) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().native_pixels_per_point));
        if let (Some(inner), Some(native)) = (inner, native) {
            let (x, y) = crate::win::cursor_pos();
            let zoom = ctx.zoom_factor();
            let p = egui::pos2(x as f32 / native - inner.min.x, y as f32 / native - inner.min.y);
            return Some((p.to_vec2() / zoom).to_pos2());
        }
    }
    ctx.input(|i| i.pointer.latest_pos())
}

/// The log always keeps at least this much height under the tab content.
const LOG_MIN_HEIGHT: f32 = 150.0;
/// The tab content's least height; the user sets the rest by dragging the
/// divider above the log.
const TAB_MIN_HEIGHT: f32 = 80.0;
/// The status box (and the Flash button beside it) never changes size.
const STATUS_HEIGHT: f32 = 64.0;

/// A changelog line without its Markdown: `**bold**`, `` `code` `` and
/// `[text](link)` become plain text.
fn plain_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find("](").and_then(|mid| after[mid..].find(')').map(|close| (mid, mid + close))) {
            Some((mid, close)) => {
                out.push_str(&after[..mid]);
                rest = &after[close + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}


const BLOCKED_HELP: &str = "The CLI saw this ST-LINK but could not open it (DEV_CONNECT_ERR), so it could not read its serial number. Usually another program has it open: the CubeProgrammer GUI, CubeIDE or its VS Code extension, a debugger, or a data-logging tool. Close that program, then Refresh (or switch back to this window). Otherwise its firmware may need updating with STLinkUpgrade.";

fn resolve_cli(s: &Settings) -> Option<PathBuf> {
    let manual = PathBuf::from(s.cli_path.trim());
    if !s.cli_path.trim().is_empty() && manual.is_file() {
        return Some(manual);
    }
    cli::find_cli()
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

impl eframe::App for App {
    /// Runs before every frame, and also while the window is hidden in the
    /// tray or minimized, so jobs, tray clicks and files handed over by later
    /// launches go on in the background.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();

        if self.hide_at_start {
            if self.main_visible || ctx.cumulative_pass_nr() > 10 {
                self.hide_at_start = false;
            } else {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(false));
                ctx.request_repaint();
            }
        }

        while let Ok(e) = self.tray_rx.try_recv() {
            self.on_tray(e, ctx);
        }

        while let Some(req) = self.listener.as_ref().and_then(instance::Listener::try_recv) {
            match req.file {
                Some(f) => self.open_file(f, req.auto || self.s.flash_on_launch, Source::Launch, ctx),
                None => self.show_main(ctx),
            }
        }

        // Closing the window keeps dropflash in the tray, unless asked to quit.
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.tray.is_some()
            && self.s.close_to_tray
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_main(ctx);
        }

        if let Some(addr) = self.pending_uid
            && !self.busy()
        {
            self.pending_uid = None;
            self.start_uid_read(addr, ctx);
        }
        if !self.pending_rows.is_empty() {
            if self.last_log_retry.elapsed() > Duration::from_secs(3) {
                self.flush_log();
            }
            ctx.request_repaint_after(Duration::from_secs(3));
        }

        // What the user asked for while a background check ran.
        if !self.busy()
            && let Some((kind, args)) = self.queued.take()
        {
            self.start(kind, args, ctx);
        }
        if !self.identify_queue.is_empty() && !self.busy() {
            self.identify_next(ctx);
        }

        if self.pending_flash && !self.busy() {
            self.pending_flash = false;
            self.do_flash(ctx);
        }
        // A drop or hand-off with one probe doesn't wait for a background
        // Identify. (With several, the picker wants their labels first.)
        if self.flash_requested && self.probes.len() <= 1 {
            self.make_way();
        }
        if self.flash_requested && !self.busy() && self.identify_queue.is_empty() {
            self.flash_requested = false;
            self.auto_flash_now(ctx);
        }

        // Choosing a probe needs the main window.
        if self.pick_probe && !self.main_visible {
            self.show_main(ctx);
        }

        self.live_tick(ctx);
        self.watch_peek(ctx);
        self.guard_window_size(ctx);
        self.poll_update(ctx);
        self.sync_tray();
        self.title(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Rescan probes when the window comes back into focus.
        let focused = self.main_visible && ctx.input(|i| i.focused);
        if focused && !self.was_focused {
            self.auto_check(&ctx);
        }
        self.was_focused = focused;

        // Files dropped on the window.
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.into_iter().next() {
            let flash = self.drop_flashes(&ctx);
            self.open_file(p, flash, Source::Window, &ctx);
        }
        // A file typed or browsed to: the old PASS/FAIL isn't about it.
        if self.file != self.file_shown {
            self.file_shown = self.file.clone();
            if !self.busy_loud() {
                self.outcome = None;
            }
        }

        if self.main_visible {
            self.track_window_size(&ctx);
        }
        if self.pad_open {
            self.show_pad(&ctx);
        }

        egui::Panel::top("conn").show(ui, |ui| self.connection_ui(ui, &ctx));
        egui::CentralPanel::default().show(ui, |ui| {
            let update = self.update_available().is_some();
            ui.horizontal(|ui| {
                for (t, name) in [
                    (Tab::Flash, "Flash"),
                    (Tab::Read, "Read"),
                    (Tab::Tools, "Erase / Reset"),
                    (Tab::OptionBytes, "Option bytes"),
                    (Tab::Logs, "Logs"),
                    (Tab::Settings, if update { "Settings ●" } else { "Settings" }),
                ] {
                    let r = ui.selectable_value(&mut self.tab, t, name);
                    if t == Tab::Settings && update {
                        r.on_hover_text("A newer version is out: see About, under Settings");
                    }
                }
            });
            ui.separator();
            self.status_row(ui, &ctx);
            ui.add_space(6.0);

            // The programming log gets the whole window below the status box.
            if self.tab == Tab::Logs {
                self.drop_split = None;
                self.logs_ui(ui);
                return;
            }
            // The tab content gets the same height on every tab, so the log
            // below stays put. It scrolls if it needs more. The divider under
            // it moves it (Settings keeps its own height: it has more to show).
            let room = ui.available_height() - LOG_MIN_HEIGHT - 24.0;
            let saved = if self.tab == Tab::Settings { self.s.settings_split } else { self.s.split };
            let top_h = saved.min(room).max(TAB_MIN_HEIGHT);
            let width = ui.available_width();
            ui.allocate_ui_with_layout(egui::vec2(width, top_h), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_size(egui::vec2(width, top_h));
                egui::ScrollArea::vertical()
                    .id_salt(("tab", self.tab as u8))
                    .auto_shrink([false, false])
                    .max_height(top_h)
                    .show(ui, |ui| match self.tab {
                        Tab::Flash => self.flash_ui(ui),
                        Tab::Read => self.read_ui(ui, &ctx),
                        Tab::Tools => self.tools_ui(ui, &ctx),
                        Tab::OptionBytes => self.ob_ui(ui, &ctx),
                        Tab::Settings => self.settings_ui(ui, &ctx),
                        Tab::Logs => {}
                    });
            });
            self.drop_split = Some(ui.cursor().top() + 5.0);
            if let Some(h) = divider(ui, top_h) {
                let h = h.min(room).max(TAB_MIN_HEIGHT);
                if self.tab == Tab::Settings {
                    self.s.settings_split = h;
                } else {
                    self.s.split = h;
                }
            }
            // Settings has no use for the log: About and the changelog go there.
            if self.tab == Tab::Settings {
                self.about_ui(ui, &ctx);
            } else {
                self.log_ui(ui);
            }
        });

        self.modals(&ctx);

        // Dragging a file over the window: show what a drop will do where.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            self.drop_overlay(&ctx);
            // Windows sends no pointer moves during a drag: keep looking.
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

impl App {
    /// "Start with Windows": the user's Run-key entry is the setting itself,
    /// so removing it elsewhere (Task Manager's Startup apps) shows here.
    fn start_with_windows_ui(&mut self, ui: &mut egui::Ui) {
        #[cfg(windows)]
        {
            let Ok(exe) = std::env::current_exe() else { return };
            let exe = exe.display().to_string();
            let wanted = format!("\"{exe}\" --tray");
            let now = crate::win::run_at_login(RUN_VALUE);
            let mine = now.as_deref().is_some_and(|c| c.to_lowercase().contains(&exe.to_lowercase()));
            let mut on = mine;
            let r = ui.checkbox(&mut on, "Start with Windows (in the tray, no window)").on_hover_text(
                "Adds dropflash to your sign-in apps (HKCU\\...\\CurrentVersion\\Run), so the tray icon and \
                 Drop Pad are there from the start. You can also turn it off in Task Manager, Startup apps.",
            );
            if r.changed()
                && let Err(e) = crate::win::set_run_at_login(RUN_VALUE, on.then_some(wanted.as_str()))
            {
                self.log.push(format!("Couldn't change Start with Windows: {e}"));
            }
            if let Some(other) = now.filter(|_| !mine) {
                ui.weak(format!("Set for another copy of dropflash: {other}. Ticking the box points it at this one."));
            }
        }
        #[cfg(not(windows))]
        let _ = ui;
    }

    /// The window's two drop zones: above the divider loads the file, below
    /// it loads and flashes. (On the Logs tab, which has no divider, the top
    /// third of the window loads and the rest flashes.)
    fn drop_zones(&self, ctx: &egui::Context) -> (egui::Rect, egui::Rect) {
        let rect = ctx.content_rect();
        let y = self.drop_split.filter(|y| *y > rect.top() + 40.0 && *y < rect.bottom() - 40.0)
            .unwrap_or(rect.top() + rect.height() / 3.0);
        (rect.with_max_y(y), rect.with_min_y(y))
    }

    /// Is the pointer over the flash zone? Windows sends the window no pointer
    /// moves during a file drag, so ask Windows where the cursor is.
    fn drop_flashes(&self, ctx: &egui::Context) -> bool {
        let (_, flash) = self.drop_zones(ctx);
        drag_pointer(ctx).is_some_and(|p| p.y >= flash.top())
    }

    fn drop_overlay(&self, ctx: &egui::Context) {
        // Windows names the dragged file: say so now if it can't be flashed.
        let wrong = ctx.input(|i| i.raw.hovered_files.first().and_then(|f| f.path.clone()))
            .filter(|p| !cli::can_flash(p));
        if let Some(p) = wrong {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop_overlay")));
            let zone = ctx.content_rect().shrink(6.0);
            painter.rect(zone, 8.0, Color32::from_black_alpha(170), egui::Stroke::new(2.0, RED), egui::StrokeKind::Inside);
            let c = zone.center();
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            painter.text(c - egui::vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, format!("{name} isn't a firmware file"), egui::FontId::proportional(26.0), RED);
            painter.text(c + egui::vec2(0.0, 18.0), egui::Align2::CENTER_CENTER, ext_list(), egui::FontId::proportional(14.0), FG);
            return;
        }
        let (load, flash) = self.drop_zones(ctx);
        let on_flash = self.drop_flashes(ctx);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop_overlay")));
        for (zone, hot, title, sub) in [
            (load, !on_flash, "Drop here to load", "Loads the file; press Flash when ready"),
            (flash, on_flash, "Drop here to flash", "Loads the file and flashes it right away"),
        ] {
            let zone = zone.shrink(6.0);
            let (fill, stroke, text) = if hot {
                (PURPLE.gamma_multiply(0.35), egui::Stroke::new(2.0, PURPLE), FG)
            } else {
                (Color32::from_black_alpha(150), egui::Stroke::new(1.0, COMMENT), COMMENT)
            };
            painter.rect(zone, 8.0, fill, stroke, egui::StrokeKind::Inside);
            let c = zone.center();
            painter.text(c - egui::vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, title, egui::FontId::proportional(26.0), text);
            painter.text(c + egui::vec2(0.0, 18.0), egui::Align2::CENTER_CENTER, sub, egui::FontId::proportional(14.0), text);
        }
    }

    /// Remember the window size for next time (saved with the settings on
    /// exit). While maximized or minimized only the flag is kept, so the
    /// normal size survives.
    fn track_window_size(&mut self, ctx: &egui::Context) {
        let (rect, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect, v.maximized, v.minimized)
        });
        if minimized == Some(true) {
            return;
        }
        if let Some(m) = maximized {
            self.s.window_maximized = m;
        }
        if maximized != Some(true)
            && let Some(r) = rect
            && r.width() >= settings::MIN_WINDOW[0] - 1.0
            && r.height() >= settings::MIN_WINDOW[1] - 1.0
        {
            self.s.window_size = [r.width(), r.height()];
        }
    }

    fn title(&self, ctx: &egui::Context) {
        let base = title_base();
        let t = match (&self.job, &self.outcome) {
            (Some(j), _) => format!("{base}: {}…", j.kind.label()),
            (None, Some(o)) => format!("{base}: {}", o.text),
            _ => base,
        };
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Title(t));
    }

    fn connection_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Probe");
            let scanning = self.job.as_ref().is_some_and(|j| j.kind == JobKind::ListProbes);
            let sel = match (self.selected_probe(), self.probes.len(), self.blocked_probes.len()) {
                (Some(p), _, _) => probe_label(p, &self.seen),
                (None, _, _) if scanning => "Scanning for ST-LINKs… (a few seconds)".into(),
                (None, 0, 0) => "No ST-LINK found".into(),
                (None, 0, _) => "No usable ST-LINK (see list)".into(),
                (None, _, _) => "Choose an ST-LINK…".into(),
            };
            let before = self.probe_idx;
            egui::ComboBox::from_id_salt("probe")
                .width(360.0)
                .selected_text(sel)
                .show_ui(ui, |ui| {
                    for (i, p) in self.probes.iter().enumerate() {
                        ui.selectable_value(&mut self.probe_idx, Some(i), probe_label(p, &self.seen));
                    }
                    for p in &self.blocked_probes {
                        ui.add_enabled(false, egui::Button::new(format!("ST-LINK  ·  {}  ·  could not open", p.serial)))
                            .on_disabled_hover_text(BLOCKED_HELP);
                    }
                });
            if before != self.probe_idx {
                if let Some(p) = self.selected_probe() {
                    self.s.last_serial = p.serial.clone();
                }
                self.clear_device();
            }
            let refreshing = self.identify_all || self.job.as_ref().is_some_and(|j| j.kind == JobKind::ListProbes && !j.quiet);
            if ui
                .add_enabled(!self.busy_loud() && !refreshing, egui::Button::new("Refresh"))
                .on_hover_text(
                    "Lists the ST-LINKs plugged in, then connects to each once and labels it in this list with \
                     the target it is wired to (name and voltage, or \"no target\"). Hot-plug connects: \
                     targets are not halted or reset. dropflash also does this by itself, quietly, \
                     when its window or the Drop Pad comes up.",
                )
                .clicked()
            {
                self.make_way();
                self.identify_all = true;
                self.start(JobKind::ListProbes, cli::args_list_probes(), ctx);
            }
            if ui
                .add_enabled(!self.busy_loud(), egui::Button::new("Connect / Info"))
                .on_hover_text(
                    "Connects to the selected probe's target with the Port, Mode, Reset and Freq settings, \
                     the way a flash does, and reads the device details. In Normal or Under reset mode that \
                     halts or resets the chip, so dropflash then tells the core to run again (-run). \
                     Hot plug never stops it.",
                )
                .clicked()
            {
                self.start(JobKind::Connect, cli::args_connect_info(&self.connection()), ctx);
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label("Port");
            egui::ComboBox::from_id_salt("port")
                .selected_text(self.s.port.arg())
                .show_ui(ui, |ui| {
                    for p in Port::ALL {
                        ui.selectable_value(&mut self.s.port, p, p.arg());
                    }
                });
            ui.label("Mode");
            egui::ComboBox::from_id_salt("mode")
                .selected_text(self.s.mode.label())
                .show_ui(ui, |ui| {
                    for m in ConnectMode::ALL {
                        ui.selectable_value(&mut self.s.mode, m, m.label());
                    }
                });
            ui.label("Reset");
            egui::ComboBox::from_id_salt("reset")
                .selected_text(self.s.reset.label())
                .show_ui(ui, |ui| {
                    for r in ResetMode::ALL {
                        ui.selectable_value(&mut self.s.reset, r, r.label());
                    }
                });
            ui.label("Freq");
            ui.add(
                egui::DragValue::new(&mut self.s.freq_khz)
                    .range(0..=24_000)
                    .speed(100)
                    .custom_formatter(|v, _| if v == 0.0 { "auto".into() } else { format!("{v} kHz") }),
            )
            .on_hover_text("SWD/JTAG clock in kHz. 0 lets the CLI choose.");
        });

        let seen = self.selected_probe().and_then(|p| self.seen.get(&p.serial));
        if let Some(d) = &self.device {
            ui.horizontal(|ui| {
                ui.label(RichText::new(d.summary()).strong());
                if let Some(uid) = &self.uid {
                    // Short form: the first word (the die's X/Y on its wafer)
                    // is what differs between chips; the rest is wafer and lot.
                    let short = match uid.split_once('-') {
                        Some((first, _)) => format!("{first}…"),
                        None => uid.clone(),
                    };
                    let r = ui
                        .add(egui::Label::new(RichText::new(format!("·  UID {short}")).strong()).sense(egui::Sense::click()))
                        .on_hover_text(format!("Chip unique ID: {uid}\nClick to copy it."));
                    if r.clicked() {
                        ui.ctx().copy_text(uid.clone());
                    }
                }
            });
        } else if let Some(t) = seen.filter(|t| t.starts_with("no target")) {
            ui.label(RichText::new(format!("{t}: check the target's power and SWD wiring")).color(AMBER));
        } else if self.selected_probe().is_none() && self.probes.len() > 1 && !self.seen.is_empty() {
            ui.weak("Choose an ST-LINK: the Probe list shows the target each one is wired to.");
        } else {
            ui.weak("Target not read yet. Press Connect / Info, or just flash.");
        }
        ui.add_space(4.0);
    }

    /// The Drop Pad: its own small borderless always-on-top window with no
    /// taskbar button, opened by the tray icon.
    fn show_pad(&mut self, ctx: &egui::Context) {
        let builder = egui::ViewportBuilder::default()
            .with_title(PAD_TITLE)
            .with_inner_size(settings::PAD_SIZE)
            .with_resizable(false)
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_drag_and_drop(true)
            .with_active(false)
            .with_position(self.pad_guess)
            .with_icon(self.icon.clone());
        let id = egui::ViewportId::from_hash_of(PAD_TITLE);
        ctx.show_viewport_immediate(id, builder, |ui, _| self.pad_ui(ui));
        // Its first position is a guess in points; this puts it exactly by
        // the tray icon, in pixels, whatever the monitor's scaling.
        #[cfg(windows)]
        if let Some((x, y)) = self.pad_place
            && crate::win::move_own_window(PAD_TITLE, x, y)
        {
            self.pad_place = None;
        }
        if self.pad_open && std::mem::take(&mut self.pad_focus) {
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        }
    }

    /// The pad's contents: a header (the probe it will use, Open, close) and a
    /// drop zone that shows what's happening. Drag anywhere to move it;
    /// double-click for the main window.
    fn pad_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)) {
            self.close_pad();
            return;
        }
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.into_iter().next() {
            // The pad is for flashing: a drop always flashes.
            self.open_file(p, true, Source::Pad, &ctx);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering {
            // The drag reached the pad: it stays.
            self.pad_peek = false;
        }
        let (mut open_main, mut close, mut flash) = (false, false, false);
        let frame = egui::Frame::new().fill(ON_COLOUR).inner_margin(8.0).stroke(egui::Stroke::new(1.0, CURRENT));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            // The whole pad moves it (it has no title bar). Widgets added
            // after this sit on top of it and keep their own clicks.
            let bg = ui.interact(ui.max_rect(), egui::Id::unique("pad_bg"), egui::Sense::click_and_drag());
            if bg.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            open_main |= bg.double_clicked();

            ui.horizontal(|ui| {
                ui.label(RichText::new("dropflash").strong().color(PURPLE))
                    .on_hover_text(format!("dropflash {VERSION}"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close |= ui.small_button("×").on_hover_text("Hide the pad (dropflash stays in the tray)").clicked();
                    open_main |= ui.small_button("Open").on_hover_text("Open the main window").clicked();
                    // What a drop will use, on the rest of the line.
                    let probe = match (self.selected_probe(), self.probes.len()) {
                        (Some(p), _) => self.seen.get(&p.serial).cloned().unwrap_or_else(|| p.label()),
                        (None, 0) => "No ST-LINK".into(),
                        (None, n) => format!("{n} ST-LINKs: asks which"),
                    };
                    ui.add(egui::Label::new(RichText::new(probe).small().color(COMMENT)).truncate());
                });
            });
            ui.add_space(4.0);

            let (rect, zone) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            if zone.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            open_main |= zone.double_clicked();
            let confirm = self.pad_confirm && !self.busy_loud() && !hovering;
            let wrong = ctx.input(|i| i.raw.hovered_files.first().and_then(|f| f.path.clone()))
                .is_some_and(|p| !cli::can_flash(&p));
            let (fill, text, colour) = if hovering && wrong {
                (RED, "Not a firmware file".to_string(), ON_COLOUR)
            } else if hovering {
                (PURPLE, "Drop to flash".to_string(), ON_COLOUR)
            } else if self.pick_probe {
                (CURRENT, "Choose an ST-LINK in the main window".to_string(), FG)
            } else if confirm {
                (CURRENT, format!("Loaded {}", file_name(&self.file)), FG)
            } else {
                self.status_look("Drop a .hex or .elf here to flash it".to_string())
            };
            let text_rect = if confirm { rect.with_max_y(rect.center().y + 4.0) } else { rect };
            paint_status(
                ui,
                rect,
                text_rect,
                fill,
                &text,
                colour,
                if hovering { None } else { self.shown_job().and_then(|j| j.progress) },
                16.0,
            );
            if confirm {
                let b = egui::Rect::from_center_size(rect.center() + egui::vec2(0.0, 22.0), egui::vec2(150.0, 32.0));
                let btn = egui::Button::new(RichText::new("Flash").size(18.0).strong().color(ON_COLOUR)).fill(PURPLE);
                flash |= ui.put(b, btn).clicked();
            }
            zone.on_hover_text("Drag to move. Double-click to open the main window.");
        });
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if flash {
            self.pad_confirm = false;
            self.flash_requested = true;
        }
        if open_main {
            self.close_pad();
            self.show_main(&ctx);
        } else if close {
            self.close_pad();
        }
    }

    /// The job the status box shows. Probe scans and Identify run in the
    /// background (every time the window gets focus), so they don't replace
    /// a PASS/FAIL that's still showing.
    fn shown_job(&self) -> Option<&Job> {
        self.job.as_ref().filter(|j| {
            !j.quiet
                && (self.outcome.is_none()
                    || !matches!(j.kind, JobKind::ListProbes | JobKind::Identify(_) | JobKind::ReadUid(_)))
        })
    }

    /// Fill, text and text colour for the status box: what's running, the
    /// last result, or `idle`.
    fn status_look(&self, idle: String) -> (Color32, String, Color32) {
        if let Some(j) = self.shown_job() {
            let what = match &j.kind {
                JobKind::Flash => format!("Flashing {}", file_name(&self.file)),
                k => k.doing().to_string(),
            };
            let pct = j.progress.map(|p| format!("  {:.0}%", p * 100.0)).unwrap_or_default();
            // The step on a line of its own, under what's running.
            let text = match j.phase {
                Some(ph) => format!("{what}\n{ph}…{pct}"),
                None => format!("{what}…{pct}"),
            };
            (CURRENT, text, FG)
        } else if let Some(o) = &self.outcome {
            (if o.ok { GREEN } else { RED }, o.text.clone(), ON_COLOUR)
        } else {
            (BG_DARK, idle, COMMENT)
        }
    }

    /// The status box, the same size on every tab and in every state. On the
    /// Flash tab the Flash button sits to its left.
    fn status_row(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if self.tab == Tab::Flash {
                let btn = egui::Button::new(RichText::new("Flash").size(24.0).strong().color(ON_COLOUR))
                    .fill(PURPLE)
                    .min_size(egui::vec2(170.0, STATUS_HEIGHT));
                if ui.add_enabled(!self.busy_loud(), btn).clicked() {
                    self.do_flash(ctx);
                }
            }
            let idle = match self.tab {
                Tab::Flash if self.file.trim().is_empty() => "Pick or drop a file, then press Flash".to_string(),
                Tab::Flash => format!("Ready to flash {}", file_name(&self.file)),
                _ => "Ready".to_string(),
            };
            let (fill, text, colour) = self.status_look(idle);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), STATUS_HEIGHT), egui::Sense::hover());
            let progress = self.shown_job().and_then(|j| j.progress);
            let text_rect = if self.busy_loud() { rect.with_max_x(rect.right() - 84.0) } else { rect };
            paint_status(ui, rect, text_rect, fill, &text, colour, progress, 22.0);
            if let Some(j) = self.job.as_ref().filter(|j| !j.quiet) {
                let b = egui::Rect::from_min_size(rect.right_top() + egui::vec2(-80.0, 8.0), egui::vec2(72.0, 24.0));
                if ui.put(b, egui::Button::new(RichText::new("Cancel").color(RED))).clicked() {
                    j.run.kill();
                    self.user_cancel = true;
                }
                // A background scan while a result shows: say so quietly.
                if self.shown_job().is_none() {
                    ui.painter().text(
                        rect.right_bottom() + egui::vec2(-8.0, -6.0),
                        egui::Align2::RIGHT_BOTTOM,
                        format!("{}…", j.kind.doing()),
                        egui::FontId::proportional(12.0),
                        ON_COLOUR,
                    );
                }
            }
        });
    }

    /// Recent firmware files: pick one to load it (it doesn't flash).
    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let mut pick = None;
        let mut clear = false;
        ui.add_enabled_ui(!self.s.recent_files.is_empty(), |ui| {
            ui.menu_button("Recent…", |ui| {
                for p in &self.s.recent_files {
                    let exists = std::path::Path::new(p).is_file();
                    let r = ui
                        .add_enabled(exists, egui::Button::new(recent_label(p)))
                        .on_hover_text(p.as_str())
                        .on_disabled_hover_text(format!("{p}\n(not found)"));
                    if r.clicked() {
                        pick = Some(p.clone());
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Clear list").clicked() {
                    clear = true;
                    ui.close();
                }
            })
            .response
            .on_hover_text("Firmware files flashed or loaded lately");
        });
        if let Some(p) = pick {
            self.file = p.clone();
            self.s.add_recent(&p);
        }
        if clear {
            self.s.recent_files.clear();
            self.s.save();
        }
    }

    fn flash_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("File");
            ui.add(egui::TextEdit::singleline(&mut self.file).desired_width(ui.available_width() - 170.0));
            if ui.button("Browse…").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("Firmware", cli::FLASH_EXTENSIONS)
                    .add_filter("All files", &["*"])
                    .pick_file()
                {
                    self.file = p.display().to_string();
                    self.s.add_recent(&self.file.clone());
                }
            self.recent_menu(ui);
        });
        ui.weak("Or drop a file here to load it, below the divider to flash it, or on the Drop Pad (click the tray icon) to flash it.");

        let is_bin = cli::is_bin(&PathBuf::from(self.file.trim()));
        if is_bin {
            ui.horizontal(|ui| {
                ui.label(".bin load address");
                ui.add(egui::TextEdit::singleline(&mut self.s.bin_address).desired_width(110.0));
            });
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.s.mass_erase, "Mass erase first");
            ui.checkbox(&mut self.s.verify, "Verify");
            ui.checkbox(&mut self.s.reset_after, "Reset and run");
        });

        if !self.loaders.is_empty() {
            ui.horizontal(|ui| {
                ui.label("External loader");
                let sel = self
                    .loader_idx
                    .and_then(|i| self.loaders.get(i))
                    .and_then(|p| p.file_stem())
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "None (internal flash)".into());
                egui::ComboBox::from_id_salt("loader")
                    .width(320.0)
                    .selected_text(sel)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.loader_idx, None, "None (internal flash)");
                        for (i, p) in self.loaders.iter().enumerate() {
                            let n = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                            ui.selectable_value(&mut self.loader_idx, Some(i), n);
                        }
                    });
            });
        }

        ui.add_space(6.0);
        self.log_fields_ui(ui);
    }

    /// The programming log's optional per-attempt fields, on the Flash tab.
    fn log_fields_ui(&mut self, ui: &mut egui::Ui) {
        if !self.pending_rows.is_empty() {
            egui::Frame::new().fill(AMBER).corner_radius(4.0).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!(
                        "{} log row(s) waiting: close {} (open in Excel?)",
                        self.pending_rows.len(),
                        proglog::file_name(&self.pc_name)
                    ))
                    .color(ON_COLOUR),
                );
            });
        }
        if !self.s.log_enabled {
            ui.weak("Programming log is off (Settings).");
            return;
        }
        egui::CollapsingHeader::new("Log details (optional)").id_salt("logfields").default_open(true).show(ui, |ui| {
            egui::Grid::new("logfields_grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                for (label, value, hint) in [
                    ("Board", &mut self.s.log_board, "board type"),
                    ("Board SN", &mut self.board_sn, "this board's serial (not remembered)"),
                    ("MCU", &mut self.s.log_mcu, "which MCU on the board"),
                    ("Operator", &mut self.s.log_operator, "who is flashing"),
                    ("Notes", &mut self.s.log_notes, "free text"),
                ] {
                    ui.label(label);
                    ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(320.0));
                    ui.end_row();
                }
            });
            ui.weak(format!("Each flash adds a row to {}", self.log_path().display()));
        });
    }

    fn read_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Grid::new("read").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Start address");
            ui.add(egui::TextEdit::singleline(&mut self.read_addr).desired_width(140.0));
            ui.end_row();
            ui.label("Size");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.read_size).desired_width(140.0));
                if let Some(n) = parse::parse_number(&self.read_size) {
                    ui.weak(parse::format_size(n));
                }
            });
            ui.end_row();
        });
        ui.weak("Accepts 0x hex, decimal, or K/M suffixes. Output format follows the file extension.");

        if self.device.as_ref().is_some_and(|d| d.flash_size.is_some()) || !self.regions.is_empty() {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Presets:");
                if let Some(sz) = self.device.as_ref().and_then(|d| d.flash_size)
                    && ui.button(format!("Whole flash ({})", parse::format_size(sz))).clicked() {
                        let ov = self.device.as_ref().and_then(|d| d.device_id).and_then(|id| self.s.override_for(id));
                        let base = ov.and_then(|o| parse::parse_number(&o.flash_base)).unwrap_or(DEFAULT_BASE);
                        let size = ov.and_then(|o| parse::parse_number(&o.flash_size)).unwrap_or(sz);
                        self.read_addr = format!("0x{base:08X}");
                        self.read_size = format!("0x{size:X}");
                    }
                for r in &self.regions {
                    if ui
                        .button(format!("{} ({})", r.name, parse::format_size(r.size)))
                        .on_hover_text(format!("0x{:08X}, from CubeProgrammer's device database", r.address))
                        .clicked()
                    {
                        self.read_addr = format!("0x{:08X}", r.address);
                        self.read_size = format!("0x{:X}", r.size);
                    }
                }
            });
        } else {
            ui.weak("Connect to fill these in from the target.");
        }

        ui.add_space(10.0);
        if ui.add_enabled(!self.busy_loud(), egui::Button::new("Read to file…")).clicked() {
            self.do_read(ctx);
        }
    }

    fn tools_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.busy_loud(), egui::Button::new("Mass erase…")).clicked() {
                self.confirm = Some(Confirm::MassErase);
            }
            if ui.add_enabled(!self.busy_loud(), egui::Button::new("Reset (software)")).clicked() {
                self.start(JobKind::Reset, cli::args_reset(&self.connection(), false), ctx);
            }
            if ui
                .add_enabled(!self.busy_loud(), egui::Button::new("Reset (NRST)"))
                .on_hover_text("Needs NRST wired to the probe")
                .clicked()
            {
                self.start(JobKind::Reset, cli::args_reset(&self.connection(), true), ctx);
            }
        });
    }

    fn ob_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.busy_loud(), egui::Button::new("Read option bytes")).clicked() {
                self.start(JobKind::ObDisplay, cli::args_ob_display(&self.connection()), ctx);
            }
            if ui
                .add_enabled(!self.busy_loud(), egui::Button::new(RichText::new("Remove read protection…").color(AMBER)))
                .clicked()
            {
                self.confirm = Some(Confirm::RdpRegress);
            }
        });
        if self.obs.is_empty() {
            ui.weak("Nothing read yet.");
            return;
        }
        ui.add_space(6.0);
        let mut apply: Option<(String, String)> = None;
        // The tab's own scroll area holds the table.
        {
            egui::Grid::new("obgrid").striped(true).num_columns(4).spacing([12.0, 4.0]).show(ui, |ui| {
                let mut group = String::new();
                for ob in &self.obs {
                    if ob.group != group {
                        group = ob.group.clone();
                        ui.label(RichText::new(&group).strong());
                        ui.end_row();
                    }
                    ui.monospace(&ob.name);
                    let edit = self.ob_edits.entry(ob.name.clone()).or_insert_with(|| ob.value.clone());
                    ui.add(egui::TextEdit::singleline(edit).desired_width(90.0).font(egui::TextStyle::Monospace));
                    let changed = edit.trim() != ob.value;
                    if ui.add_enabled(changed && self.job.is_none(), egui::Button::new("Apply")).clicked() {
                        apply = Some((ob.name.clone(), edit.trim().to_string()));
                    }
                    ui.weak(&ob.description);
                    ui.end_row();
                }
            });
        }
        if let Some((name, value)) = apply {
            self.confirm = Some(Confirm::ObWrite { name, value });
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label("STM32_Programmer_CLI path (leave empty to auto-detect)");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.s.cli_path).desired_width(ui.available_width() - 180.0));
            if ui.button("Browse…").clicked()
                && let Some(p) = rfd::FileDialog::new().add_filter("CLI", &["exe"]).pick_file() {
                    self.s.cli_path = p.display().to_string();
                }
            if ui.button("Apply").clicked() {
                self.cli = resolve_cli(&self.s);
                self.loaders = self.cli.as_deref().map(cli::list_external_loaders).unwrap_or_default();
                self.loader_idx = None;
                self.s.save();
                if self.cli.is_some() {
                    self.start(JobKind::ListProbes, cli::args_list_probes(), ctx);
                }
            }
        });
        match &self.cli {
            Some(p) => ui.label(RichText::new(format!("Using {}", p.display())).color(GREEN)),
            None => ui.label(RichText::new("CLI not found").color(RED)),
        };
        ui.add_space(8.0);
        ui.checkbox(
            &mut self.s.flash_on_launch,
            "Flash immediately when a file is dropped on the exe or a shortcut (also while dropflash is open)",
        );
        ui.weak("A file dropped on the window's upper part (above the divider) is loaded; on the lower part it's flashed. A file dropped on the Drop Pad is flashed.");
        ui.checkbox(&mut self.s.live_status, "Live status: keep the probe list and target voltages current")
            .on_hover_text(
                "While this window or the Drop Pad is showing and nothing else runs: lists the ST-LINKs \
                 every 2 s (USB only) and reads each target every 10 s (hot plug: no halt, no reset). \
                 While dropflash is using a probe, other programs (CubeIDE, CubeProgrammer) can't open it, \
                 so they may now and then find it busy.",
            );
        if self.tray.is_some() {
            ui.checkbox(&mut self.s.close_to_tray, "Close to tray: closing this window keeps dropflash running in the tray");
            self.start_with_windows_ui(ui);
            ui.checkbox(&mut self.s.drop_pad, "Clicking the tray icon shows the Drop Pad (otherwise it opens this window)");
            ui.weak(
                "The Drop Pad is a small always-on-top drop target by the tray icon. Dragging a file onto the \
                 tray icon brings it up too. Double-click the icon for this window; Quit is on its right-click menu.",
            );
        }
        ui.add_space(8.0);
        ui.separator();
        ui.checkbox(&mut self.s.log_enabled, "Programming log: write a CSV row for every flash attempt");
        ui.add_enabled_ui(self.s.log_enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label("Folder");
                let shown = self.s.log_folder().display().to_string();
                let mut text = if self.s.log_dir.trim().is_empty() { String::new() } else { self.s.log_dir.clone() };
                ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text(shown)
                        .desired_width(ui.available_width() - 220.0),
                );
                self.s.log_dir = text;
                if ui.button("Browse…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.s.log_dir = p.display().to_string();
                }
                if ui.button("Open folder").clicked() {
                    let dir = self.s.log_folder();
                    let _ = std::fs::create_dir_all(&dir);
                    open_folder(&dir);
                }
            });
            ui.horizontal(|ui| {
                ui.label("hw_setup");
                ui.add(egui::TextEdit::singleline(&mut self.s.log_hw_setup).desired_width(120.0));
                ui.weak("How targets are connected, e.g. probes or fixture.");
            });
            ui.weak(format!(
                "File: {}. Append-only, safe to copy elsewhere. Format: LOG_FORMAT.md.",
                proglog::file_name(&self.pc_name)
            ));
        });
        ui.separator();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(format!("Settings file: {}", crate::settings::path().display()));
            if ui.button("Save now").clicked() {
                self.s.save();
            }
        });
        ui.weak("Per-device corrections (flash size or base) go under [[overrides]] in the settings file.");
    }

    // -- Logs tab -------------------------------------------------------------

    /// The CSV the Logs tab shows: this PC's log, or another one picked.
    fn logs_file(&self) -> PathBuf {
        self.logs_other.clone().unwrap_or_else(|| self.log_path())
    }

    /// Read the log again if it changed (or `force`). Only its size and time
    /// are checked otherwise, so this is cheap to call every couple of seconds.
    fn reload_logs(&mut self, force: bool) {
        self.logs_checked = Instant::now();
        let path = self.logs_file();
        let stamp = std::fs::metadata(&path).ok().map(|m| (m.len(), m.modified().ok()));
        if !force && self.logs.is_some() && stamp == self.logs_stamp {
            return;
        }
        self.logs_stamp = stamp;
        self.logs = Some(match proglog::read_log(&path) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(proglog::LogTable::default()),
            Err(e) => Err(format!("Can't read {}: {e}", path.display())),
        });
        if self.logs_sel.is_some_and(|i| self.logs.as_ref().and_then(|l| l.as_ref().ok()).is_none_or(|t| i >= t.rows.len())) {
            self.logs_sel = None;
        }
    }

    /// The programming log as a table, newest first: search it, filter by
    /// result, click a row for every field. Read-only; it never locks the file.
    fn logs_ui(&mut self, ui: &mut egui::Ui) {
        if self.logs.is_none() || self.logs_checked.elapsed() > Duration::from_secs(2) {
            self.reload_logs(false);
        }
        ui.ctx().request_repaint_after(Duration::from_secs(2));
        let path = self.logs_file();

        ui.horizontal(|ui| {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            ui.label(RichText::new(name).strong()).on_hover_text(path.display().to_string());
            if ui.button("Open file").on_hover_text("Opens it in its usual program (Excel, say). While Excel has it open, dropflash keeps new rows and writes them when it's closed.").clicked() {
                open_url(&path.display().to_string());
            }
            if ui.button("Show in folder").clicked() {
                show_in_folder(&path);
            }
            if ui.button("Other log…").on_hover_text("View another programming log, such as one from another PC").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_directory(self.s.log_folder())
                    .pick_file()
            {
                self.logs_other = Some(p);
                self.logs_sel = None;
                self.reload_logs(true);
            }
            if self.logs_other.is_some() && ui.button("This PC's log").clicked() {
                self.logs_other = None;
                self.logs_sel = None;
                self.reload_logs(true);
            }
            if ui.button("Reload").clicked() {
                self.reload_logs(true);
            }
        });

        let table = match &self.logs {
            Some(Ok(t)) => t.clone(),
            Some(Err(e)) => {
                ui.colored_label(RED, e);
                return;
            }
            None => return,
        };
        if table.rows.is_empty() {
            ui.add_space(12.0);
            ui.weak(if self.s.log_enabled {
                "No flashes logged here yet. Each flash adds a row."
            } else {
                "No flashes logged here yet. The programming log is off (Settings)."
            });
            return;
        }

        // Filters, and what they leave.
        let search = self.logs_search.trim().to_lowercase();
        let shown: Vec<usize> = (0..table.rows.len())
            .rev()
            .filter(|&i| {
                let r = &table.rows[i];
                (self.logs_result.is_empty() || table.get(r, "result").eq_ignore_ascii_case(self.logs_result))
                    && (search.is_empty() || r.iter().any(|f| f.to_lowercase().contains(&search)))
            })
            .collect();
        let count = |res: &str| table.rows.iter().filter(|r| table.get(r, "result").eq_ignore_ascii_case(res)).count();
        ui.horizontal(|ui| {
            ui.label("Search");
            ui.add(egui::TextEdit::singleline(&mut self.logs_search).desired_width(220.0).hint_text("file, UID, serial, error…"));
            for (val, label) in [("", "All"), ("pass", "Pass"), ("fail", "Fail"), ("aborted", "Aborted")] {
                ui.selectable_value(&mut self.logs_result, val, label);
            }
            ui.weak(format!(
                "{} of {} rows · {} pass · {} fail",
                shown.len(),
                table.rows.len(),
                count("pass"),
                count("fail")
            ));
        });
        ui.add_space(4.0);

        // The columns worth a glance; the rest are in the details.
        let time = |r: &[String]| {
            let t = table.get(r, "timestamp_utc");
            t.get(..19).unwrap_or(t).replace('T', " ")
        };
        type Col<'a> = (&'static str, f32, Box<dyn Fn(&[String]) -> String + 'a>);
        let mut cols: Vec<Col> = vec![
            ("Time (UTC)", 150.0, Box::new(time)),
            ("Result", 64.0, Box::new(|r: &[String]| table.get(r, "result").to_string())),
            ("File", 170.0, Box::new(|r: &[String]| table.get(r, "app_file").to_string())),
            ("Device", 60.0, Box::new(|r: &[String]| table.get(r, "chip_dev_id").to_string())),
            ("Chip UID", 230.0, Box::new(|r: &[String]| table.get(r, "chip_uid").to_string())),
            ("Secs", 44.0, Box::new(|r: &[String]| table.get(r, "duration_s").to_string())),
            ("Step / error", 0.0, Box::new(|r: &[String]| {
                let (step, err) = (table.get(r, "failed_step"), table.get(r, "error"));
                match (step.is_empty(), err.is_empty()) {
                    (true, _) => err.lines().next().unwrap_or("").to_string(),
                    (false, true) => step.to_string(),
                    (false, false) => format!("{step}: {}", err.lines().next().unwrap_or("")),
                }
            })),
        ];
        // The last column takes what's left of the window (at least 240 px;
        // the table scrolls sideways if the window is narrower than that).
        let fixed: f32 = cols.iter().map(|c| c.1).sum();
        if let Some(last) = cols.last_mut() {
            last.1 = (ui.available_width() - fixed - 16.0).max(240.0);
        }
        let row_h = 22.0;
        let total_w: f32 = cols.iter().map(|c| c.1).sum();
        let details_h = if self.logs_sel.is_some() { 190.0 } else { 0.0 };
        let font = egui::FontId::proportional(14.0);
        let mono = egui::FontId::monospace(13.0);

        let table_h = (ui.available_height() - details_h).max(row_h * 4.0);
        egui::ScrollArea::horizontal().id_salt("logs_h").max_height(table_h).show(ui, |ui| {
            // Header.
            let (hr, _) = ui.allocate_exact_size(egui::vec2(total_w, row_h), egui::Sense::hover());
            let mut x = hr.left() + 4.0;
            for (title, w, _) in &cols {
                ui.painter().text(egui::pos2(x, hr.center().y), egui::Align2::LEFT_CENTER, *title, font.clone(), COMMENT);
                x += w;
            }
            ui.painter().hline(hr.x_range(), hr.bottom(), ui.visuals().widgets.noninteractive.bg_stroke);
            egui::ScrollArea::vertical()
                .id_salt("logs_v")
                .auto_shrink([false, false])
                .show_rows(ui, row_h, shown.len(), |ui, range| {
                    for &i in &shown[range] {
                        let r = &table.rows[i];
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(total_w, row_h), egui::Sense::click());
                        let selected = self.logs_sel == Some(i);
                        if selected {
                            ui.painter().rect_filled(rect, 3.0, CURRENT);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 3.0, BG_DARK);
                        }
                        let mut x = rect.left() + 4.0;
                        for (title, w, get) in &cols {
                            let text = get(r);
                            let colour = match (*title, text.to_ascii_lowercase().as_str()) {
                                ("Result", "pass") => GREEN,
                                ("Result", "fail") => RED,
                                ("Result", _) => AMBER,
                                _ => FG,
                            };
                            let f = if matches!(*title, "Chip UID" | "Device") { mono.clone() } else { font.clone() };
                            let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w - 8.0, row_h));
                            ui.painter().with_clip_rect(cell).text(
                                egui::pos2(x, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                text,
                                f,
                                colour,
                            );
                            x += w;
                        }
                        if resp.clicked() {
                            self.logs_sel = if selected { None } else { Some(i) };
                        }
                    }
                });
        });

        // Every field of the picked row.
        if let Some(r) = self.logs_sel.and_then(|i| table.rows.get(i)) {
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Row details");
                if ui.small_button("Copy row").on_hover_text("As a CSV line").clicked() {
                    ui.ctx().copy_text(proglog::row_csv(r));
                }
                if ui.small_button("Close").clicked() {
                    self.logs_sel = None;
                }
            });
            egui::ScrollArea::vertical().id_salt("logs_detail").auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("logs_detail_grid").num_columns(2).spacing([16.0, 2.0]).striped(true).show(ui, |ui| {
                    for (h, v) in table.header.iter().zip(r.iter()) {
                        if v.is_empty() {
                            continue;
                        }
                        ui.label(RichText::new(h).color(COMMENT));
                        ui.add(egui::Label::new(RichText::new(v).monospace()).selectable(true));
                        ui.end_row();
                    }
                });
            });
        }
    }

    /// Under the Settings tab, where the log would be: version, links, the
    /// update check and the changelog.
    fn about_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("dropflash {VERSION}")).strong().size(18.0).color(PURPLE));
            if ui.link("GitHub").on_hover_text(update::repo_url()).clicked() {
                open_url(&update::repo_url());
            }
            if ui.link("Releases").on_hover_text(update::releases_url()).clicked() {
                open_url(&update::releases_url());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.s.check_updates, "Check for updates")
                .on_hover_text("Asks GitHub for the latest release, 15 s after start and then once a day.");
            if let Some(v) = self.update_available() {
                if ui
                    .button(RichText::new(format!("Update available: v{v} (open release page)")).color(GREEN))
                    .clicked()
                {
                    open_url(&update::release_url(&v));
                }
            } else if self.update_rx.is_some() {
                ui.spinner();
                ui.weak("Checking…");
            } else {
                if let Some(v) = &self.latest_release {
                    ui.weak(format!("Up to date (latest release: v{v})."));
                } else if self.update_failed {
                    ui.weak("Couldn't reach GitHub.");
                }
                if ui.small_button("Check now").clicked() {
                    self.check_for_update(ctx);
                }
            }
        });
        ui.add_space(4.0);
        ui.strong("What's new");
        egui::ScrollArea::vertical()
            .id_salt("changelog")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // From the first version heading on; link references dropped.
                let start = CHANGELOG.find("\n## ").map_or(0, |i| i + 1);
                for line in CHANGELOG[start..].lines() {
                    if line.starts_with('[') && line.contains("]: ") {
                        continue;
                    }
                    if let Some(h) = line.strip_prefix("## ") {
                        ui.add_space(8.0);
                        ui.label(RichText::new(plain_markdown(h)).strong().size(16.0).color(PURPLE));
                    } else if let Some(h) = line.strip_prefix("### ") {
                        ui.label(RichText::new(plain_markdown(h)).strong());
                    } else if let Some(item) = line.strip_prefix("- ") {
                        ui.label(format!("•  {}", plain_markdown(item)));
                    } else if !line.trim().is_empty() {
                        ui.label(plain_markdown(line.trim()));
                    }
                }
            });
    }

    fn log_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Log");
            if ui.small_button("Clear").clicked() {
                self.log.clear();
            }
            if ui.small_button("Copy").clicked() {
                ui.ctx().copy_text(self.log.join("\n"));
            }
            if let Some(j) = &self.job
                && ui.small_button(RichText::new("Cancel").color(RED)).clicked() {
                    j.run.kill();
                    self.user_cancel = true;
                }
        });
        egui::ScrollArea::vertical()
            .id_salt("logscroll")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .min_scrolled_height(LOG_MIN_HEIGHT)
            .show(ui, |ui| {
                for l in &self.log {
                    let lower = l.to_ascii_lowercase();
                    let t = RichText::new(l).monospace();
                    let t = if lower.trim_start().starts_with("error") {
                        t.color(RED)
                    } else if lower.starts_with("> ") {
                        t.strong().color(PURPLE)
                    } else if lower.contains("successfully") || lower.contains(" ok (") {
                        t.color(GREEN)
                    } else if lower.starts_with("warning") {
                        t.color(AMBER)
                    } else {
                        t
                    };
                    ui.label(t);
                }
            });
    }

    fn modals(&mut self, ctx: &egui::Context) {
        // Choose a probe for an automatic flash.
        if self.pick_probe {
            let mut chosen = None;
            let mut cancel = false;
            egui::Modal::new(egui::Id::unique("pick_probe")).show(ctx, |ui| {
                ui.heading("Which ST-LINK?");
                ui.label(format!("Flash {}", PathBuf::from(&self.file).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
                ui.add_space(6.0);
                // Wait for the startup Identify, so the labels are there and a
                // click is never dropped because a job is still running.
                let checking = self.job.is_some() || !self.identify_queue.is_empty();
                if checking {
                    ui.weak("Checking which target each ST-LINK is wired to…");
                }
                for (i, p) in self.probes.iter().enumerate() {
                    let b = egui::Button::new(probe_label(p, &self.seen)).min_size(egui::vec2(420.0, 28.0));
                    if ui.add_enabled(!checking, b).clicked() {
                        chosen = Some(i);
                    }
                }
                ui.add_space(6.0);
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
            if let Some(i) = chosen {
                self.pick_probe = false;
                self.probe_idx = Some(i);
                self.s.last_serial = self.probes[i].serial.clone();
                self.clear_device();
                self.do_flash(ctx);
            } else if cancel {
                self.pick_probe = false;
            }
        }

        let Some(c) = &self.confirm else { return };
        let (title, body, action) = match c {
            Confirm::MassErase => (
                "Mass erase?",
                "Erases all of the target's flash.".to_string(),
                "Erase",
            ),
            Confirm::RdpRegress => (
                "Remove read protection?",
                {
                    let mut b = "Sets RDP to level 0 (0xAA). On most STM32s this triggers a full mass erase."
                        .to_string();
                    if self.device.as_ref().is_some_and(DeviceInfo::has_trustzone) {
                        b.push_str(
                            "\n\nThis part has TrustZone. Its RDP or product-state regression may need a \
                             different procedure (and a password or TZEN change). Check the reference manual first.",
                        );
                    }
                    b
                },
                "Remove protection",
            ),
            Confirm::ObWrite { name, value } => (
                "Write option byte?",
                format!("Set {name} = {value}. Some option bytes can lock or brick the part."),
                "Write",
            ),
        };
        let mut yes = false;
        let mut no = false;
        egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.heading(title);
            ui.add_space(4.0);
            ui.label(body);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new(action).color(RED)).clicked() {
                    yes = true;
                }
                if ui.button("Cancel").clicked() {
                    no = true;
                }
            });
        });
        if yes {
            let conn = self.connection();
            let (kind, args) = match self.confirm.take().unwrap() {
                Confirm::MassErase => (JobKind::Erase, cli::args_mass_erase(&conn)),
                Confirm::RdpRegress => (JobKind::ObWrite, cli::args_ob_write(&conn, "RDP", "0xAA")),
                Confirm::ObWrite { name, value } => (JobKind::ObWrite, cli::args_ob_write(&conn, &name, &value)),
            };
            self.start(kind, args, ctx);
        } else if no {
            self.confirm = None;
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(j) = &self.job {
            j.run.kill();
        }
        // Closed mid-flash: log the attempt as aborted at the step it reached.
        // (An attempt that already has a result was only waiting for its UID.)
        let partial = self.job.as_ref().map(|j| j.lines.join("\n")).unwrap_or_default();
        if let Some(a) = self.attempt.as_mut()
            && a.rec.result.is_empty()
        {
            a.rec.result = "aborted".into();
            a.rec.failed_step = proglog::failed_step(&partial).into();
            a.rec.error = "dropflash was closed during the attempt".into();
            a.rec.duration_s = format!("{:.1}", a.started.elapsed().as_secs_f64());
        }
        self.write_attempt();
        // Rows the locked log never took go to a file of their own, so they
        // aren't lost. Its name still matches programming_log_*.csv.
        if !self.pending_rows.is_empty() {
            let name = proglog::file_name(&self.pc_name).replace(".csv", &format!("-unsaved-{}.csv", parse::timestamp()));
            let spare = self.s.log_folder().join(name);
            for r in &self.pending_rows {
                let _ = proglog::append(&spare, r);
            }
        }
        self.s.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probes(serials: &[&str]) -> Vec<Probe> {
        serials.iter().map(|s| Probe { serial: s.to_string(), firmware: "V2".into(), ..Default::default() }).collect()
    }

    #[test]
    fn probe_selection() {
        let two = probes(&["A", "B"]);
        assert_eq!(pick_probe_index(&two, "B"), Some(1));
        // Several probes and nothing remembered, or the remembered one gone: no guess.
        assert_eq!(pick_probe_index(&two, ""), None);
        assert_eq!(pick_probe_index(&two, "C"), None);
        // A single probe is unambiguous.
        assert_eq!(pick_probe_index(&probes(&["B"]), "A"), Some(0));
        assert_eq!(pick_probe_index(&[], "A"), None);
    }

    #[test]
    fn changelog_lines_lose_markdown() {
        assert_eq!(
            plain_markdown("Programming log, as in [LOG_FORMAT.md](LOG_FORMAT.md), with **hashes** of `.hex`"),
            "Programming log, as in LOG_FORMAT.md, with hashes of .hex"
        );
        assert_eq!(plain_markdown("[Unreleased]"), "[Unreleased]");
        assert_eq!(plain_markdown("a [b] c"), "a [b] c");
    }
}
