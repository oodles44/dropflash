//! The egui front end. Holds UI state, starts one CLI job at a time, and
//! reacts to each job's output when it finishes.

use crate::cli::{self, ConnectMode, Connection, FlashOpts, Port, ResetMode, Running};
use crate::parse::{self, DeviceInfo, MemRegion, OptionByte, Probe};
use crate::proglog::{self, Record};
use crate::settings::{self, Settings};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;
use std::path::PathBuf;

const DEFAULT_BASE: u64 = 0x0800_0000;
use crate::instance;
use crate::theme::{BG as ON_COLOUR, BG_DARK, COMMENT, CURRENT, FG, GREEN, ORANGE as AMBER, PURPLE, RED};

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
}

struct Job {
    kind: JobKind,
    run: Running,
    lines: Vec<String>,
    progress: Option<f32>,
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
    /// Set when dropflash itself stopped an Identify call (0 V seen), so that
    /// finish() can tell it from the user pressing Cancel.
    identify_cut_short: bool,
    /// Run Identify once, after the first probe scan.
    identify_at_start: bool,
    /// A dropped or forwarded file is waiting for a probe scan or Identify
    /// to finish before it flashes.
    flash_requested: bool,

    // -- Drop Pad and single instance --------------------------------------
    /// The window is the small always-on-top pad.
    pad: bool,
    /// The pad still has to be moved to its saved spot (first frame).
    pad_unplaced: bool,
    /// Where the full window was before it shrank to the pad, in points.
    full_pos: Option<egui::Pos2>,
    /// Files handed over by later launches of dropflash.
    listener: Option<instance::Listener>,

    // -- programming log ---------------------------------------------------
    /// Not saved in the settings: it changes with every board.
    board_sn: String,
    pc_name: String,
    hashes: proglog::HashCache,
    attempt: Option<Attempt>,
    /// After a flash, read the chip UID at this address, then write the row.
    pending_uid: Option<u32>,
    /// Rows that couldn't be written yet (log open in Excel); retried.
    pending_rows: Vec<Record>,
    last_log_retry: std::time::Instant,
    /// The last target each probe reported, by serial, for the probe list.
    seen: HashMap<String, String>,
    was_focused: bool,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        file_arg: Option<PathBuf>,
        force_auto: bool,
        start_pad: bool,
        listener: Option<instance::Listener>,
    ) -> Self {
        crate::theme::apply(&cc.egui_ctx);
        if let Some(l) = &listener {
            let ctx = cc.egui_ctx.clone();
            l.set_waker(move || ctx.request_repaint());
        }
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
            identify_cut_short: false,
            identify_at_start: true,
            flash_requested: false,
            pad: start_pad,
            pad_unplaced: start_pad,
            full_pos: None,
            listener,
            board_sn: String::new(),
            pc_name: proglog::pc_name(),
            hashes: proglog::HashCache::default(),
            attempt: None,
            pending_uid: None,
            pending_rows: vec![],
            last_log_retry: std::time::Instant::now(),
            seen: HashMap::new(),
            was_focused: true,
        };

        if app.cli.is_none() {
            app.log.push(
                "STM32_Programmer_CLI was not found. Install STM32CubeProgrammer or set its path in Settings."
                    .into(),
            );
            app.tab = Tab::Settings;
            app.auto_flash = false;
        } else {
            app.start(JobKind::ListProbes, cli::args_list_probes(), &cc.egui_ctx);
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

    fn start(&mut self, kind: JobKind, args: Vec<String>, ctx: &egui::Context) {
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
        if !matches!(kind, JobKind::ListProbes | JobKind::ReadUid(_)) {
            self.outcome = None;
            self.s.save();
        }
        self.log.push(String::new());
        self.log.push(cli::display_cmd(&cli, &args));
        let ctx = ctx.clone();
        let run = cli::spawn(&cli, &args, move || ctx.request_repaint());
        self.job = Some(Job { kind, run, lines: vec![], progress: None });
    }

    fn poll(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        let mut done = None;
        while let Ok(ev) = job.run.rx.try_recv() {
            match ev {
                cli::Event::Line(l) => {
                    // With 0 V on the probe the CLI retries for about 15 s
                    // before it gives up. Identify only needs to know that.
                    if matches!(job.kind, JobKind::Identify(_) | JobKind::ReadUid(_))
                        && parse::line_voltage(&l).is_some_and(|v| v < 0.5)
                    {
                        self.identify_cut_short = true;
                        job.run.kill();
                    }
                    job.lines.push(l.clone());
                    self.log.push(l);
                }
                cli::Event::Progress(p) => job.progress = Some(p),
                cli::Event::Done(code) => done = Some(code),
            }
        }
        if let Some(code) = done {
            let job = self.job.take().unwrap();
            self.finish(job, code);
        }
    }

    fn finish(&mut self, job: Job, code: Option<i32>) {
        let ok = code == Some(0) && !parse::has_error(&job.lines);
        let out = job.lines.join("\n");

        // Every command that connects prints the device block, so refresh it.
        // (Identify may be talking to a probe other than the selected one.)
        if !matches!(job.kind, JobKind::ListProbes | JobKind::Identify(_)) {
            let d = parse::parse_device_info(&out);
            if d.device_id.is_some() {
                self.set_device(d);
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
                if !unusable.is_empty() {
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
                if std::mem::take(&mut self.identify_at_start) {
                    self.identify_queue = self.probes.iter().map(|p| p.serial.clone()).collect();
                }
                // Keep the current probe, else the remembered one, else the
                // only one. Never fall back to "the first of several".
                let want = prev.clone().unwrap_or_else(|| self.s.last_serial.clone());
                self.probe_idx = pick_probe_index(&self.probes, &want);
                let now = self.selected_probe().map(|p| p.serial.clone());
                if prev.is_some() && prev != now {
                    self.device = None;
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
                self.identify_cut_short = false;
                if let Some(a) = self.attempt.as_mut() {
                    match proglog::parse_uid(&out, *addr) {
                        Some(uid) => a.rec.chip_uid = uid,
                        None => self.log.push("Couldn't read the chip UID; the log row leaves chip_uid blank.".into()),
                    }
                }
                self.write_attempt();
                return;
            }
            JobKind::Identify(sn) => {
                let cut_short = std::mem::take(&mut self.identify_cut_short);
                let t = parse::target_summary(&out).unwrap_or_else(|| "did not answer".into());
                self.log.push(format!("-- Identify {sn}: {t}"));
                self.seen.insert(sn.clone(), t);
                if self.selected_probe().is_some_and(|p| &p.serial == sn) {
                    let d = parse::parse_device_info(&out);
                    if d.device_id.is_some() {
                        self.set_device(d);
                    }
                }
                if code.is_none() && !cut_short {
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
        let uid_addr = d.device_id.and_then(|id| {
            self.s
                .override_for(id)
                .and_then(|o| parse::parse_number(&o.uid_addr))
                .map(|a| a as u32)
                .or_else(|| proglog::uid_address(id))
        });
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

    fn start_uid_read(&mut self, addr: u32, ctx: &egui::Context) {
        let mut c = self.connection();
        c.mode = cli::ConnectMode::HotPlug;
        self.start(JobKind::ReadUid(addr), cli::args_read_uid(&c, addr), ctx);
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
        let file = PathBuf::from(self.file.trim().trim_matches('"'));
        if !file.is_file() {
            self.outcome = Some(Outcome { ok: false, text: "Pick a file to flash first".into() });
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
        self.start(JobKind::Identify(sn), cli::args_connect(&c), ctx);
    }

    /// Flash triggered by a drop or launch: ask which probe if there are several.
    fn auto_flash_now(&mut self, ctx: &egui::Context) {
        if self.probes.len() > 1 {
            self.pick_probe = true;
        } else {
            self.do_flash(ctx);
        }
    }

    /// A file dropped on the window or pad, or handed over by a later launch.
    /// `flash`: flash it now (per the settings); otherwise load it and show
    /// the full window.
    fn open_file(&mut self, path: PathBuf, flash: bool, ctx: &egui::Context) {
        self.file = path.display().to_string();
        self.tab = Tab::Flash;
        if !flash {
            self.set_pad(false, ctx);
            return;
        }
        match self.job.as_ref().map(|j| &j.kind) {
            // A scan or Identify is quick (and often just started because the
            // pad got focus): flash when it's done.
            None | Some(JobKind::ListProbes | JobKind::Identify(_)) => {
                self.flash_requested = true;
                ctx.request_repaint();
            }
            Some(k) => {
                self.log.push(format!(
                    "{} is still running: {} is loaded but not flashed.",
                    k.label(),
                    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                ));
                self.set_pad(false, ctx);
            }
        }
    }

    // -- Drop Pad --------------------------------------------------------------

    /// Switch between the full window and the pad. One window throughout, so
    /// it keeps one taskbar button: clicking that hides and shows the pad.
    fn set_pad(&mut self, on: bool, ctx: &egui::Context) {
        use egui::ViewportCommand as C;
        if self.pad == on {
            return;
        }
        self.pad = on;
        let outer = ctx.input(|i| i.viewport().outer_rect);
        if on {
            self.full_pos = outer.map(|r| r.min);
            let size = egui::Vec2::from(settings::PAD_SIZE);
            ctx.send_viewport_cmd(C::Maximized(false));
            ctx.send_viewport_cmd(C::Decorations(false));
            ctx.send_viewport_cmd(C::Resizable(false));
            ctx.send_viewport_cmd(C::MinInnerSize(size));
            ctx.send_viewport_cmd(C::InnerSize(size));
            ctx.send_viewport_cmd(C::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            self.pad_unplaced = true;
        } else {
            let size = egui::Vec2::from(self.s.window_size());
            ctx.send_viewport_cmd(C::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(C::Decorations(true));
            ctx.send_viewport_cmd(C::Resizable(true));
            ctx.send_viewport_cmd(C::MinInnerSize(settings::MIN_WINDOW.into()));
            ctx.send_viewport_cmd(C::InnerSize(size));
            // Back where it was, or grown from the pad's corner, kept on screen.
            let from = self.full_pos.or(outer.map(|r| r.min));
            if let Some(p) = fit_on_screen(ctx, from, size) {
                ctx.send_viewport_cmd(C::OuterPosition(p));
            }
            if self.s.window_maximized {
                ctx.send_viewport_cmd(C::Maximized(true));
            }
            ctx.send_viewport_cmd(C::Focus);
        }
    }

    /// Move the pad to its saved spot (or a default one) once the window
    /// exists and its scale is known.
    fn place_pad(&mut self, ctx: &egui::Context) {
        if !std::mem::take(&mut self.pad_unplaced) {
            return;
        }
        let size = egui::Vec2::from(settings::PAD_SIZE);
        let want = self
            .s
            .pad_pos
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .map(egui::Pos2::from)
            .or(self.full_pos);
        if let Some(p) = fit_on_screen(ctx, want, size) {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(p));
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
fn open_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let cmd = "explorer";
    #[cfg(not(windows))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

/// The log always keeps at least this much height under the tab content.
const LOG_MIN_HEIGHT: f32 = 150.0;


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
    /// Runs before every frame, and also while the window is minimized, so
    /// jobs and files handed over by later launches go on in the background.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();

        while let Some(req) = self.listener.as_ref().and_then(instance::Listener::try_recv) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if let Some(f) = req.file {
                self.open_file(f, req.auto || self.s.flash_on_launch, ctx);
            }
        }

        if let Some(addr) = self.pending_uid
            && !self.busy()
        {
            self.pending_uid = None;
            self.start_uid_read(addr, ctx);
        }
        if !self.pending_rows.is_empty() {
            if self.last_log_retry.elapsed() > std::time::Duration::from_secs(3) {
                self.flush_log();
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(3));
        }

        if !self.identify_queue.is_empty() && !self.busy() {
            self.identify_next(ctx);
        }

        if self.pending_flash && !self.busy() {
            self.pending_flash = false;
            self.do_flash(ctx);
        }
        if self.flash_requested && !self.busy() && self.identify_queue.is_empty() {
            self.flash_requested = false;
            self.auto_flash_now(ctx);
        }

        // Choosing a probe needs the full window.
        if self.pick_probe && self.pad {
            self.set_pad(false, ctx);
        }

        self.title(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Rescan probes when the window comes back into focus.
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused && !self.busy() && self.cli.is_some() && !self.pick_probe
            && self.identify_queue.is_empty()
        {
            self.start(JobKind::ListProbes, cli::args_list_probes(), &ctx);
        }
        self.was_focused = focused;

        // Files dropped on the window.
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.into_iter().next() {
            self.open_file(p, self.s.flash_on_drop, &ctx);
        }

        self.track_window_size(&ctx);

        if self.pad {
            self.pad_ui(ui, &ctx);
            return;
        }

        egui::Panel::top("conn").show(ui, |ui| self.connection_ui(ui, &ctx));
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (t, name) in [
                    (Tab::Flash, "Flash"),
                    (Tab::Read, "Read"),
                    (Tab::Tools, "Erase / Reset"),
                    (Tab::OptionBytes, "Option bytes"),
                    (Tab::Settings, "Settings"),
                ] {
                    ui.selectable_value(&mut self.tab, t, name);
                }
            });
            ui.separator();
            self.outcome_ui(ui);
            match self.tab {
                Tab::Flash => self.flash_ui(ui, &ctx),
                Tab::Read => self.read_ui(ui, &ctx),
                Tab::Tools => self.tools_ui(ui, &ctx),
                Tab::OptionBytes => self.ob_ui(ui, &ctx),
                Tab::Settings => self.settings_ui(ui, &ctx),
            }
            // The log takes all the space left under the tab.
            ui.add_space(8.0);
            ui.separator();
            self.log_ui(ui);
        });

        self.modals(&ctx);

        // Drop-target hint.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            let rect = ctx.content_rect();
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(160));
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if self.s.flash_on_drop { "Drop to flash" } else { "Drop to load" },
                egui::FontId::proportional(28.0),
                FG,
            );
        }
    }
}

impl App {
    /// Remember the window size for next time (saved with the settings on
    /// exit). While maximized or minimized only the flag is kept, so the
    /// normal size survives.
    fn track_window_size(&mut self, ctx: &egui::Context) {
        let (rect, outer, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect, v.outer_rect, v.maximized, v.minimized)
        });
        if minimized == Some(true) {
            return;
        }
        if self.pad {
            // The pad keeps its own spot; the full window's size stays as is.
            // Only once it has been placed, or the OS default would be saved.
            if !self.pad_unplaced
                && let Some(r) = outer
            {
                self.s.pad_pos = Some([r.min.x, r.min.y]);
            }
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
        let t = match (&self.job, &self.outcome) {
            (Some(j), _) => format!("dropflash: {}…", j.kind.label()),
            (None, Some(o)) => format!("dropflash: {}", o.text),
            _ => "dropflash".into(),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(t));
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
                self.device = None;
            }
            if ui.add_enabled(!self.busy(), egui::Button::new("Refresh")).clicked() {
                self.start(JobKind::ListProbes, cli::args_list_probes(), ctx);
            }
            if ui
                .add_enabled(!self.busy() && !self.probes.is_empty(), egui::Button::new("Identify"))
                .on_hover_text(
                    "Connects to each ST-LINK once and labels it in this list with the target it is wired to \
                     (name and voltage, or \"no target\"). Hot-plug connects: targets are not halted or reset.",
                )
                .clicked()
            {
                self.identify_queue = self.probes.iter().map(|p| p.serial.clone()).collect();
                self.identify_next(ctx);
            }
            if ui
                .add_enabled(!self.busy(), egui::Button::new("Connect / Info"))
                .clicked()
            {
                self.start(JobKind::Connect, cli::args_connect(&self.connection()), ctx);
            }
            if self.s.drop_pad
                && ui
                    .button("Pad")
                    .on_hover_text("Shrink to the Drop Pad: a small always-on-top drop target")
                    .clicked()
            {
                self.set_pad(true, ctx);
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

        if let Some(d) = &self.device {
            ui.label(RichText::new(d.summary()).strong());
        } else if self.selected_probe().is_none() && self.probes.len() > 1 && !self.seen.is_empty() {
            ui.weak("Choose an ST-LINK: the Probe list shows the target each one is wired to.");
        } else {
            ui.weak("Target not read yet. Press Connect / Info, or just flash.");
        }
        ui.add_space(4.0);
    }

    /// The Drop Pad: a header (drag to move), the probe it will use, and a
    /// drop zone that shows what's happening. Double-click or Open for the
    /// full window.
    fn pad_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.place_pad(ctx);
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let mut expand = false;
        let frame = egui::Frame::new().fill(ON_COLOUR).inner_margin(8.0).stroke(egui::Stroke::new(1.0, CURRENT));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("dropflash").strong().color(PURPLE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Quit dropflash").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.small_button("Open").on_hover_text("Show the full window").clicked() {
                        expand = true;
                    }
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

            // The zone also moves the window, which has no title bar.
            let (rect, zone) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            if zone.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if zone.double_clicked() {
                expand = true;
            }
            let painter = ui.painter_at(rect);
            let (fill, text, text_colour) = if hovering {
                (PURPLE, if self.s.flash_on_drop { "Drop to flash" } else { "Drop to load" }.to_string(), ON_COLOUR)
            } else if let Some(j) = &self.job {
                let pct = j.progress.map(|p| format!(" {:.0}%", p * 100.0)).unwrap_or_default();
                (CURRENT, format!("{}…{pct}", j.kind.label()), FG)
            } else if let Some(o) = &self.outcome {
                (if o.ok { GREEN } else { RED }, o.text.clone(), ON_COLOUR)
            } else {
                let what = if self.s.flash_on_drop { "flash" } else { "load" };
                (BG_DARK, format!("Drop a .hex or .elf here to {what} it"), COMMENT)
            };
            painter.rect_filled(rect, 6.0, fill);
            if let Some(p) = self.job.as_ref().and_then(|j| j.progress) {
                let mut bar = rect.shrink(6.0);
                bar.set_top(bar.bottom() - 6.0);
                painter.rect_filled(bar, 3.0, BG_DARK);
                bar.set_width(bar.width() * p.clamp(0.0, 1.0));
                painter.rect_filled(bar, 3.0, PURPLE);
            }
            if self.job.is_some() && !hovering {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            let galley = painter.layout(
                text,
                egui::FontId::proportional(16.0),
                text_colour,
                rect.width() - 16.0,
            );
            painter.galley(rect.center() - galley.size() / 2.0, galley, text_colour);
            zone.on_hover_text("Drag to move. Double-click to open the full window.");
        });
        if expand {
            self.set_pad(false, ctx);
        }
    }

    fn outcome_ui(&self, ui: &mut egui::Ui) {
        if let Some(j) = &self.job {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("{}…", j.kind.label()));
            });
            if let Some(p) = j.progress {
                ui.add(egui::ProgressBar::new(p).show_percentage());
            }
            ui.add_space(6.0);
        } else if let Some(o) = &self.outcome {
            let color = if o.ok { GREEN } else { RED };
            egui::Frame::new()
                .fill(color)
                .corner_radius(6.0)
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(&o.text).size(20.0).strong().color(ON_COLOUR));
                });
            ui.add_space(6.0);
        }
    }

    fn flash_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label("File");
            ui.add(egui::TextEdit::singleline(&mut self.file).desired_width(ui.available_width() - 90.0));
            if ui.button("Browse…").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("Firmware", &["hex", "elf", "bin", "srec", "s19", "axf", "out"])
                    .add_filter("All files", &["*"])
                    .pick_file()
                {
                    self.file = p.display().to_string();
                }
        });
        ui.weak("Or drop a file on the window.");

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

        ui.add_space(10.0);
        let btn = egui::Button::new(RichText::new("  Flash  ").size(22.0).strong().color(ON_COLOUR))
            .fill(PURPLE)
            .min_size(egui::vec2(180.0, 44.0));
        if ui.add_enabled(!self.busy(), btn).clicked() {
            self.do_flash(ctx);
        }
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
        egui::CollapsingHeader::new("Log details (optional)").id_salt("logfields").show(ui, |ui| {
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
        if ui.add_enabled(!self.busy(), egui::Button::new("Read to file…")).clicked() {
            self.do_read(ctx);
        }
    }

    fn tools_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.busy(), egui::Button::new("Mass erase…")).clicked() {
                self.confirm = Some(Confirm::MassErase);
            }
            if ui.add_enabled(!self.busy(), egui::Button::new("Reset (software)")).clicked() {
                self.start(JobKind::Reset, cli::args_reset(&self.connection(), false), ctx);
            }
            if ui
                .add_enabled(!self.busy(), egui::Button::new("Reset (NRST)"))
                .on_hover_text("Needs NRST wired to the probe")
                .clicked()
            {
                self.start(JobKind::Reset, cli::args_reset(&self.connection(), true), ctx);
            }
        });
    }

    fn ob_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.busy(), egui::Button::new("Read option bytes")).clicked() {
                self.start(JobKind::ObDisplay, cli::args_ob_display(&self.connection()), ctx);
            }
            if ui
                .add_enabled(!self.busy(), egui::Button::new(RichText::new("Remove read protection…").color(AMBER)))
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
        egui::ScrollArea::vertical()
            .id_salt("ob")
            .max_height((ui.available_height() - LOG_MIN_HEIGHT - 40.0).max(120.0))
            .show(ui, |ui| {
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
        });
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
        ui.checkbox(&mut self.s.flash_on_drop, "Flash immediately when a file is dropped on this window or the pad");
        ui.checkbox(&mut self.s.drop_pad, "Drop Pad: start as a small always-on-top drop target");
        ui.weak(
            "Click its taskbar button to hide or show it; drag a file over that button to bring it up. \
             Open (or a double-click) gives the full window, and the Pad button next to Connect shrinks it back.",
        );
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
                self.device = None;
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
}
