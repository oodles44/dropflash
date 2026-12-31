# dropflash: notes for Claude Code

A small Windows GUI (Rust + egui/eframe 0.38) that wraps ST's `STM32_Programmer_CLI.exe`. The goal is a minimal alternative to opening the STM32CubeProgrammer GUI. It's a personal bench tool for now, but should stay shareable: no hard-coded paths, and friendly errors instead of panics.

See README.md for user-facing behaviour.

## Repo and roadmap

Public at https://github.com/oodles44/dropflash (published 2026-12-29). Git identity is set per repo (`Dakota M`, GitHub noreply email); don't use `--global`. Push only when the user says so. Record user-visible changes under `[Unreleased]` in `CHANGELOG.md`.

**Never publish `private/`.** It holds the production log spec, a reference log of real production rows, and work firmware. Don't quote PC names, board serials, chip UIDs or firmware names from it in the repo.

New PC setup: install Rust (MSVC), plus VS Build Tools with "Desktop development with C++" (`link.exe` and the Windows SDK). Point the gitignored `.cargo/config.toml` `target-dir` at that PC's `%LOCALAPPDATA%\cargo-target\dropflash`. Settings are per PC and don't move with the repo.

**Open items:**
- 0.1.1 (Identify banner fix, fake-CLI `sn=` fix) was released 2026-12-29.
- **Replace `docs/screenshot.png`** with a hardware one when a probe and powered target are attached. The current one (2026-12-30) is the 0.2 layout from the fake CLI, flashing `C:\dropflash-demo\blinky.hex` (a neutral path, so no local folders show).

**0.2.0 released 2026-12-30** (tray icon, Drop Pad, one copy at a time, fixed layout, update check, quiet checks, Live status, flash steps, recent files, divider). `drop-pad` was fast-forwarded into `main`. Note: on Google Drive, `git checkout`/`merge` can fail half way with "unable to create file … File exists"; the fix that worked was `git update-ref refs/heads/main <commit>`, `git reset`, `git checkout -- <file>`, then checking `git diff <commit>` is empty.

**0.4.0 released 2026-12-31** (Start with Windows, chip UID on Connect, Log details expanded). **0.3.0 released 2026-12-30: Logs tab** (merged from `logs-tab`), drop zones, file-type check, new icon. `Tab::Logs` takes the whole area below the status box (no divider, no log). `proglog::read_log`/`parse_csv` (quoted commas, quotes, line breaks) and `LogTable::get` by column name, so other tools' logs with other columns work. `reload_logs` checks size+mtime every 2 s while the tab shows. Rows are painted by hand (`show_rows`), so AccessKit can't click them: row selection and the details panel are untested here. The user also raised Settings-tab crowding (the divider partly answers it).

The 0.2 notes below are kept for reference.
- **What the user wants** (2026-12-29 feedback on the first pad build, which turned the one window into the pad): a *real tray icon* like their usbwatch app (close to tray, menu), with the pad as its *own window* popping out of the tray icon on click, ideally also when a dragged file hovers the icon. A pad drop with `flash_on_drop` off should not open the main window. They don't want taskbar-button show/hide as a feature (that's just Windows).
- **Tray** (`tray.rs`, hand-rolled `Shell_NotifyIcon`, no crate): hidden top-level window on its own thread (top-level, not message-only, so it hears `TaskbarCreated` and re-adds the icon when Explorer restarts). NOTIFYICON_VERSION_4. Click → `Event::Click` (pad toggle, or main window if `drop_pad` is off), double-click → main window, right-click → native menu (Open, Show/Hide Drop Pad, Update available, Quit). Tray icons aren't drop targets, so a 100 ms timer spots a drag: a button held since it went down *outside* the icon rect, then the pointer over the icon (`Shell_NotifyIconGetRect`) → `Event::DragHover` → pad opens unfocused ("peek") and closes again 0.7 s after the button comes up without a drop.
- **Close to tray:** the root's close request → `CancelClose` + `Visible(false)`; one toast per session. Quit (tray menu) sets `quitting`. Hiding (not minimizing) also avoids the RDP "minimized stub" problem: the user found the old pad as a blank sliver after RDP reconnects, likely a minimized window shown without a taskbar button. `guard_window_size` also restores a visible window smaller than `MIN_WINDOW`.
- **Pad** = an immediate viewport (`show_viewport_immediate`, title `dropflash pad`, no taskbar, always on top, `with_active(false)`), its builder constant while open. eframe runs the hidden root's `ui` as long as a child viewport is visible; to *open* it from `logic` while everything is hidden, send `RequestPaintWhileHidden` to the root. Placement: `win::spot_near` (tray icon rect, monitor DPI from `GetDpiForMonitor`) then `win::move_own_window` (SetWindowPos in physical pixels), since egui positions new windows in ambiguous logical units. Whole pad drags (`ui.interact` on the background first, `selectable_labels` off). A pad drop always flashes (`pad_confirm`'s Flash button now only appears when a file arrives while another job runs). Launch hand-offs while the window is hidden show on the pad. `pick_probe` opens the main window.
- **Layout:** fixed-size status box (`STATUS_HEIGHT`) under the tabs on every tab, the Flash button to its left on the Flash tab; tab content in a fixed `TAB_HEIGHT` scroll area; log below. Settings tab shows `about_ui` (version, links, update check, embedded CHANGELOG) instead of the log. Background scans and Identify don't replace a PASS/FAIL in the box. A file change clears the outcome.
- **Quiet background checks** (2026-12-29 feedback: focus/pad scans cluttered the log and made the GUI jump): `Job::quiet` jobs (`start_quiet`) log nothing unless they fail or something changed, aren't shown in the status box, and don't disable buttons (`busy_loud`). `auto_check` (startup, focus, pad open; at most every 5 s) = quiet scan, then quiet Identify of every probe, selected first (a quiet Refresh). A user command during a quiet job is `queued` (`make_way` kills a quiet Identify, marking it `preempted`); `do_flash` uses `pending_flash` for the same. The chip-UID read is quiet too.
- **0 V cut-off:** any connecting job is killed when a `Voltage` line < 0.5 V streams (`cut_short`), and finish() treats it as exit code 1, not a Cancel. Caveat: an ST-LINK clone that can't sense target voltage and always reports 0 V would now fail every command; nobody has reported one yet.
- **Live target info:** `poll` re-reads the device block when a voltage/device line streams and updates `seen` and the device line mid-job.
- **Refresh = scan + Identify of every probe** (`identify_all`; merged 2026-12-29 at the user's request). The Identify button is gone. - **Live status** (`live_status`, off by default; the user chose it over a 0.5 s poll, which would keep the probes busy, block CubeIDE from opening them and keep a debugger attached): `live_tick` runs a quiet scan every 2 s (`scan_then_identify` false: no target reads) and a full `auto_check` every 10 s, only while the window (not minimized) or the pad shows and nothing is running or waiting. Untested: whether a probe that CubeIDE holds makes `-l st-link-only` drop it from the list, which would flap the selection every 2 s.
- **Flash steps:** `parse::line_phase` maps the CLI's step lines to Connecting/Erasing/Reading the file/Programming/Verifying/Resetting; `Job::phase` shows on a smaller second line in the status box and the pad, and resets the progress bar per step (this answers Still-to-do item 3).
- **Divider:** `divider()` under the tab block; drag sets `Settings::split` (work tabs, default 300) or `settings_split` (Settings, default 560), clamped to leave `LOG_MIN_HEIGHT`. Not dragged by hand in this session (no mouse).
- **Start with Windows** (2026-12-31): the checkbox reads and writes `HKCU\...\CurrentVersion\Run` value `dropflash` = `"<exe>" --tray` directly (`win::run_at_login`/`set_run_at_login`; no settings field, so Task Manager changes show). Ticked only if the value names this exe. `--tray` with no file: the builder starts invisible, and `hide_at_start` keeps sending `Visible(false)` for the first frames because eframe shows the window after its first paint anyway; a second `--tray` launch just exits. Checked: no visible window after `--tray`, plain launch shows it. Registry test: `cargo test -- --ignored run_key_round_trip`.
- **Chip UID on the device line** (2026-12-31): a successful Connect sets `pending_uid` (`uid_addr_for`), the quiet hot-plug `ReadUid` stores `App::uid` and logs it when there's no flash `Attempt`. Shown in full (the user preferred it to a shortened form); click copies. `clear_device()` and a changed device ID clear it. Checked with the fake CLI only.
- **Close to tray in the tray menu:** a checked item (`CMD_CLOSE_TRAY`, `tray::State::close_to_tray`, `Event::ToggleCloseToTray`), plus a mention in the first "still running" toast.
- **Recent files:** `Settings::recent_files` (newest first, `MAX_RECENT` 10, case-insensitive dedupe), added on flash, drop/hand-off and Browse; the `Recent…` menu by Browse.
- **Connect / Info appends `-run`** (`cli::args_connect_info`, skipped for Hot plug) so the core isn't left halted. `-run` ("Run core") and `-halt`/`-score` are in the 2.23.0 `--help`. **Not yet checked on hardware** (no powered target on 2026-12-29): that `-run` after a Normal/UR connect resumes, and doesn't print anything `has_error` takes for a failure.
- **Update check** (`update.rs`): `%SystemRoot%\System32\curl.exe` against GitHub's `releases/latest`, 15 s after start then daily, setting `check_updates`. `is_newer` treats `0.2.0` as newer than `0.2.0-dev`.
- **Checked** with the release exe and the fake CLI (`USERNAME=dftest` to get a separate pipe from the user's running copy): title shows the version; the tray icon is added (rect from `Shell_NotifyIconGetRect`); WM_CLOSE hides to the tray and the process stays; a hand-off while hidden opened the pad right above the tray icon and flashed it (pass row logged), second copy exited in 91 ms; plain launch brings the window back; screenshots of Flash/Settings/Erase tabs; 0 V Identify clears the device line (`NOTARGET_FILE`); the update check reached GitHub.
- **Not checked (no mouse in this session):** tray clicks and the menu, dragging a file onto the tray icon (the peek), a real drop onto the pad, the pad's Open/× (AccessKit only exposes the root window to UI Automation), mixed-DPI placement.

**Later / nice to have:**
- GitHub Actions Windows workflow (build, test, clippy).
- Releases: tag `vX.Y.Z`, attach the release `dropflash.exe`, notes from the CHANGELOG section (`v0.1.0` published 2026-12-29). Bump `Cargo.toml` `version` first.

## Decisions already made (don't revisit without asking)

- **Wrap the CLI. Don't use probe-rs.** We want exact parity with ST's tooling (option bytes, RDP regression, external loaders) and we already trust that engine. Text parsing is the accepted cost.
- **Windows only.** Linux builds exist only for development and CI. Keep Windows-specific code behind `#[cfg(windows)]`.
- **MCU-agnostic.** Never hard-code a part. Get device facts from the CLI's connect output, then from CubeProgrammer's `Data_Base` XML, then from user `[[overrides]]` in settings.
- **The probe is chosen by serial number (`sn=`), never by index.**
- **Drop-to-flash:** a file passed as argv[1] flashes at once (setting `flash_on_launch`, default on). A file dropped on the window above the divider only loads it; below it, it flashes (2026-12-30 user decision, replacing the `flash_on_drop` setting). `drop_split` records the divider's y; `drag_pointer` reads the cursor with `GetCursorPos`, since Windows sends no pointer moves during an OLE drag. The Logs tab has no divider, so there the top third loads and the rest flashes. With more than one probe, an automatic flash always asks which probe to use. Only `cli::FLASH_EXTENSIONS` are taken (`cli::can_flash`, checked in `open_file` and `do_flash`).
- **Probe refresh** happens on startup, on the Refresh button, and when the window regains focus. Don't poll it on a timer: polling could collide with a running flash.
- **Destructive actions** (mass erase, RDP regression, any option-byte write) always go through a confirmation modal.
- **No batch-file fallback.**

## Layout

| File | Role |
|---|---|
| `src/main.rs` | Parses argv (`[--auto] [file]`) and sets up the window. Release builds use `windows_subsystem = "windows"`. |
| `src/cli.rs` | Finds the CLI, defines the `Connection` enums, builds argument lists (`args_*`), and has `spawn()`, which streams stdout/stderr over an mpsc channel as `Event::{Line, Progress, Done}`. Lines are split on `\n` and on `\r`, and `\r` lines that end in `NN%` become progress. **No UI code here.** |
| `src/parse.rs` | Lenient parsers for the probe list, the device-info block, option bytes, progress lines, numbers and sizes, the `Data_Base` XML scan, and a UTC timestamp. Keys match case-insensitively with whitespace collapsed. Unknown lines are ignored. |
| `src/settings.rs` | TOML at `%APPDATA%\dropflash\settings.toml`, with `#[serde(default)]` so old files keep loading. |
| `src/proglog.rs` | Programming log (CSV, one row per flash attempt) per `LOG_FORMAT.md`: the column contract, append-only writing that follows an existing file's header, SHA-256 of the raw file and of the decoded image (`.hex`/`.srec`/`.bin`/`.elf`), the UID address table and `-r32` parsing, and `failed_step` from the flash output. **No UI code here.** |
| `build.rs`, `assets/` | Embeds `assets/icon.ico` and version info in the Windows exe (`winresource`; skipped on other targets, and only a warning if `rc.exe` is missing). `assets/icon.png` is the runtime window icon. Both are drawn by `tools/icon/make_icon.py` (Pillow): a Dracula-coloured drop with a lightning bolt, no background tile (the user's 2026-12-30 request), with a thin dark rim. |
| `src/instance.rs` | One copy per user: the named-pipe claim, the listener thread, and `forward()` for later launches. **No UI code here.** |
| `src/win.rs` | Hand-declared Win32 calls (named pipes, `AllowSetForegroundWindow`, monitor work areas, placing the pad, opening links, mouse-button state). `#[cfg(windows)]` only. |
| `src/tray.rs` | The tray icon: hidden window and message loop on its own thread, menu, toasts, drag-onto-icon detection; sends `tray::Event`s. Stub elsewhere. **No UI code here.** |
| `src/update.rs` | Update check: `curl.exe` against GitHub's latest release, tag parsing and version comparison. **No UI code here.** |
| `src/theme.rs` | Dracula palette and egui visuals, applied in `App::new`. `app.rs` takes its status colours from here. |
| `src/app.rs` | The egui UI. One `Job` at a time; `poll()` drains the channel each frame and `finish()` dispatches on `JobKind`. Every command's output is re-parsed for the device block. |
| `tools/fake-cli/` | Stand-ins for the CLI (`.cmd` for Windows, `.sh` for WSL or Linux). `TWO=1` reports two probes; `BAD=1` adds one the CLI cannot open; `FAIL=1` fails everything; while the file named by `NOTARGET_FILE` exists, connects see 0 V; `SLOW=1` makes a flash take about 10 s and print each step. |

egui 0.38 API notes (it changed a lot recently):
- `App::ui(&mut self, ui, frame)` replaces `update`.
- Panels use `egui::Panel::top/bottom(..).show(ui, ..)`.
- Use `Id::unique` (`Id::new` is deprecated).
- A dropped file is `Arc<dyn DroppedFile>`; call `.path()` on it.
- `Modal::new(id).show(ctx, ..)`.
- `App::logic(ctx, frame)` runs before every `ui` call, and also while the window is minimized or hidden, when `ui` doesn't run. Background work belongs there.

## Commands

```
cargo build --release      # target\release\dropflash.exe
cargo test                 # parser and argument tests, plus a spawn test (unix only)
cargo clippy               # keep at zero warnings
```

Test the UI without hardware:
```
set STM32_PRG_PATH=%CD%\tools\fake-cli\STM32_Programmer_CLI.cmd
set TWO=1
set DROPFLASH_MULTI=1   (else a dropflash that's already open takes the file;
                         or set USERNAME=dftest to test the hand-off against a separate pipe)
cargo run -- some.hex
```
To keep your own settings out of it, point `APPDATA` at a scratch folder first: the settings live in `%APPDATA%\dropflash`.
The CLI is found in this order: Settings path, `STM32_PRG_PATH`, `Program Files\STMicroelectronics\STM32Cube\STM32CubeProgrammer\bin`, `C:\ST\STM32CubeProgrammer\bin`, then `PATH`.

## Status

Compiles on Windows 11 (debug and release; clippy clean, all tests pass). Checked against CubeProgrammer **2.23.0**, with two ST-LINK/V2s and a powered STM32G071.

Done on Windows (2026-12-22):
- The build needed no `#[cfg(windows)]` fixes.
- `-l st-link`: real output is now a test. It came from two attached ST-LINKs, one of which the CLI could not open: it prints `ST-LINK error (DEV_CONNECT_ERR)`, then lists that probe with empty FW and a Windows device-instance path (`9&1636EAC&0&2`) as its SN. `Probe::usable()` separates these out, and the app shows them greyed out in the probe list with a hover explanation. Cause confirmed: the probe was open in another program. Once it was released, both probes (`56FF6C…2587`, `56FF6F…2587`, both V2J48S7) listed normally, and that output is the `probes_2_23_two` test. Note that the STM32Cube VS Code extension runs `stlinkserver.exe`, and the two still coexisted.
- Multi-probe selection (`pick_probe_index` in `app.rs`): after a rescan the app keeps the current probe, else the remembered `last_serial`, else the only probe, else *nothing*. With several probes and nothing selected, every job except a scan is refused ("Choose an ST-LINK first"), because without `sn=` the CLI would take its first probe. If the selected probe disappears, the device info is cleared and a "disconnected" message appears.
- `Data_Base` XML: `regions_from_xml` now reads the real structure (`Storage` peripherals and the summary `<Parameters>` of each `<Configuration>`). `cargo test -- --ignored installed_db --nocapture` runs it over every installed file. All 104 files give results.
- A connect with no target is captured as a test. `parse::failure_hint` adds "target not powered" or "no target found" to failure messages.
- `-hardRst` and `mode=HOTPLUG` are confirmed in the 2.23.0 `--help`.
- Real connect and `-ob displ` from an STM32G071 (0x460) are tests. They exposed four fixes: 2.23.0 prints `NVM size` instead of `Flash size`; option-byte names can carry a note (`nRST_SHDW (Present only on ...): 0x1`); the `Bank`/`Address` lines of the upload header were being read as option bytes (parsing now starts at `OPTION BYTES BANK`); and Windows CRLF made the reader log an empty line after every line.
- **Identify** (now run by Refresh, no button of its own): these ST-LINK/V2 dongles' LEDs stay solid red whatever the host does, and the CLI has no LED command, so LED blinking was dropped. Identify instead hot-plug-connects to each probe in turn (`JobKind::Identify(serial)`, `App::identify_queue`) and stores `parse::target_summary` per serial in `App::seen`, which the probe list shows. When a `Voltage : 0.00V` line arrives, the call is killed: that line streams about 45 ms after start, which saves the CLI's 15 s retry, and the probe was fine afterwards. A hot-plug connect to the running G474 took 243 ms and found it.
- Identify also runs once, automatically, after the first probe scan (`App::identify_at_start`). The ui loop runs the Identify queue before a pending flash, and the "Which ST-LINK?" picker keeps its buttons disabled until the queue is done. Checked with the release exe: both probes were labelled within 4 s of opening.
- Layout: the log is no longer a bottom panel. It fills the central panel under the tab content (minimum `LOG_MIN_HEIGHT`, 150 px), and the option-byte table is height-capped to leave room for it. The window size is remembered: `Settings::window_size` / `window_maximized` in settings.toml (eframe's `persistence` feature stays off, so no extra dependencies). `App::track_window_size` updates them every frame, except while maximized or minimized, and they are saved on exit. The default is 950×1140 and the minimum 560×520. Checked with the release exe: a hand-set 800×900 was restored and saved back. Long probe labels make the Identify and Connect buttons wrap onto a second line.
- **Probe scans use `-l st-link-only`** (150 ms instead of 5.2 s with two probes; `-l st-link` connects to every target while listing). An unknown `-l` option makes 2.23.0 list every interface, and `parse_probes` still reads that (test `probes_2_23_list_variants`), so older CLIs degrade to the slow path. Not yet checked: whether `st-link-only` reports a busy probe the same way (DEV_CONNECT_ERR), and whether it still shows Board Name on Nucleo/Discovery probes.
- With no target (0 V), every connect takes about 15 s before the CLI gives up (measured three times).
- The GUI's flash and full-flash read worked on the G474 (as reported by the user). The read-back matched the flashed hex byte for byte, and the rest of the flash was 0xFF.
- A successful full flash (`-e all -d x.hex -v -rst`, 74 KB, about 2 s) on an STM32G474 (0x469) via ST-LINK `56FF6F067189545523332587` is the `flash_2_23_ok` test. `has_error` raised no false positives on it.
- Progress format (raw bytes): `<50 CP437 bar chars> NN%` redrawn with a bare `\r`, `0xB1` for empty and `0xDB` for full, and the last one is followed by `\r\n`. `cli::tests::reader_crlf_and_progress_2_23` covers it.

### Still to do
1. Still to capture: RDP level 1 and wrong-mode failures.
2. The failed G071 flash (2026-12-22, a test hex, 4 MHz SWD) stopped at 43% with `Error: failed to download  Sector[0]`. After that, every connect mode gave `Unable to get core ID` / `DEV_TARGET_CMD_ERR`. Both outputs are tests (`flash_2_23_failures`), and `failure_hint` covers them. The cause is unknown, and that board was set aside.
3. Done (2026-12-30): the step is labelled from the CLI's step lines (`parse::line_phase`) and the bar restarts per step. Not yet seen with real progress bars on hardware.
4. Optional: when a device has several flash-size variants in the DB (e.g. H7 2 MB / 128 KB), show only the one matching the connect-reported flash size.

Note: the author's checkout lives on Google Drive. A gitignored `.cargo/config.toml` there sends build output to `%LOCALAPPDATA%\cargo-target\dropflash` (an in-tree `target\` grew to 2.9 GB and was being synced), and the release exe is copied to the project root as `dropflash.exe` (gitignored), so logs written next to it land in the root (also gitignored).

### Programming log (added 2026-12-28)
- Format and rules: `LOG_FORMAT.md`, the public description of the format. The first 21 columns match an in-house production programmer's log, so rows from both can be merged. Its spec, a reference log and work firmware live in `private/`, which is gitignored and must never be published or quoted in the repo (no PC names, board serials, chip UIDs or firmware names from it).
- File: `programming_log_<COMPUTERNAME>-dropflash.csv` in `Settings::log_folder()` (default: the exe's folder if writable, checked once per run with a probe file; else `Documents\dropflash logs`). On by default (`log_enabled`).
- Columns: the 21 shared ones, then `tool, port, probe_sn, operator, notes, app_image_sha256`. `script_rev` is the crate version; `hw_setup` is a setting (default `probes`); `option_bytes` and the `bl_*` columns stay blank (a flash here is one file, no option bytes).
- Flow (`app.rs`): `do_flash` flushes queued rows, refuses to start if the log can't be opened for append, hashes the file (cached per path, size and mtime), and keeps an `Attempt`. When the flash ends, `flash_logged` fills in the result (`pass`/`fail`/`aborted` = Cancel) and `failed_step`, then a hot-plug `-r32 <uid> 12` (`JobKind::ReadUid`, not after Cancel) fills `chip_uid`, and `write_attempt` appends the row. A locked file keeps rows in `pending_rows`, retried every 3 s with an amber banner; rows still waiting on exit go to `…-unsaved-<ts>.csv`. Closing mid-flash logs `aborted`.
- Checked against a real production log (392 rows, 3 PCs, CubeProgrammer 2.23.0): the value formats match (timestamp, one-decimal duration, `0x`+3-hex device ID, UID, lowercase SHA-256, results and step names). One fix came from it: real errors often end in `ST-LINK error (DEV_CONNECT_ERR)`, a line that doesn't start with "Error", so `cli_error_line` falls back to any line containing "error".
- UID addresses: the table in `proglog::uid_address`, plus `uid_addr` in `[[overrides]]`.
- `app_image_sha256` decodes `.hex`, `.srec`, `.bin` and `.elf` (`proglog::decode_elf`, following objcopy's section/LMA rules). The ELF test uses a GCC-built ELF in `src/testdata/` (source and linker script beside it) and its objcopy `.hex`/`.srec`.
- Board, MCU, operator and notes are saved settings; Board SN is not saved (it changes per board).
- **On hardware (2026-12-28):** three `pass` rows from an STM32H7 (0x450), about 18 s each, with the `-r32` UID read working and `app_image_sha256` filled in for an `.elf`.
- **Not yet checked on hardware:** a UID against the production tool's log for the same chip, and the Excel-lock behaviour. The fake CLI answers `-r32` with a made-up UID (`00200041-3233510A-35383931`).

### Known gaps and ideas (ask before starting)
- Remember window *position* too. Size is done; position was left out because a saved position can land off-screen when a monitor is unplugged.
- Settings save only when a job starts, on Apply/Save, and on exit. Saving on change might be nicer.
- Cancel kills the CLI mid-operation, which can leave the flash partly written. Consider a warning.
- RDP regression on TrustZone parts (L5/U5/H5/U3/WBA/N6) only shows a warning. Product-state and TZEN handling isn't implemented.
- Writing option bytes is one name per Apply. There's no batching and no per-family validation.
- `DeviceInfo::has_trustzone` matches on name prefix, which is crude.
- No CI yet. A GitHub Actions Windows build plus `cargo test` would be cheap.

## Conventions

- Keep `cli.rs` and `parse.rs` free of egui so they stay unit-testable.
- Every parser fix comes with a test holding the real output that broke it.
- Prefer lenient parsing to strict parsing: a format change should degrade (for example, a missing field), not break the app.
- No new heavy dependencies without reason. Release builds are optimized for size (`opt-level = "z"`, LTO, strip).
- Author for licenses and metadata: Dakota McGilton.
