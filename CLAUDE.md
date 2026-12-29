# dropflash: notes for Claude Code

A small Windows GUI (Rust + egui/eframe 0.38) that wraps ST's `STM32_Programmer_CLI.exe`. The goal is a minimal alternative to opening the STM32CubeProgrammer GUI. It's a personal bench tool for now, but should stay shareable: no hard-coded paths, and friendly errors instead of panics.

See README.md for user-facing behaviour.

## Handoff (2026-12-28): start here

The project moved PCs mid-way through preparing it for a first public GitHub release. Delete this section once the repo is published.

**Done:**
- Renamed from stflash to dropflash. Settings migrate from `%APPDATA%\stflash` on first run.
- New icon (`tools/icon/make_icon.py`) and Dracula theme.
- ELF support for `app_image_sha256`.
- Logs land next to the exe by default.
- Production material scrubbed from code and docs; `LOG_FORMAT.md` is the public format description.
- MIT OR Apache-2.0 license files, `.gitignore`, `.gitattributes`.
- 39 tests pass and clippy is clean.

**Not done yet:** no git repository exists.

**First steps on the new PC:**
1. **`.cargo/config.toml`** (gitignored) has a path from the old PC: `target-dir = "C:/Users/User/AppData/Local/cargo-target/dropflash"`. Change it to this PC's local app-data folder, or delete the file if the project isn't on a synced drive.
2. **Leftover `target\`:** if a `target\` folder came along with the copy, delete it. It's stale build output.
3. **Build tools:** install Rust (MSVC toolchain) from rustup.rs. CubeProgrammer is only needed to run against hardware: the tests and the fake CLI (`tools/fake-cli/`) don't use it.
4. **Check the build:** `cargo test`, `cargo clippy`, then `cargo build --release`, and copy the exe from the target dir to `dropflash.exe` in the project root.
5. **Settings:** these are per PC (`%APPDATA%\dropflash\settings.toml`), so the old PC's don't come along unless copied.

**To publish (wait for the user at each outward step):**
1. **Git identity, still needed from the user:**
   - GitHub username
   - name to show on commits
   - GitHub `noreply` email (Settings → Emails), never their personal email
   
   Set the name and email with `git config` in this repo only (no `--global`).
2. **First commit:** `git init`, then confirm with `git status` that nothing from `private/`, `.cargo/`, `*.csv`, `*.hex` or `*.exe` is staged. Then make the first commit.
3. **GitHub repo:** create it (the user's choice of public or private), add `repository = "https://github.com/<user>/dropflash"` to `Cargo.toml`, and push only when the user says so.
4. **Nice to have:**
   - a GitHub Actions Windows workflow (build, test, clippy)
   - a README screenshot
   - a GitHub Release with `dropflash.exe` attached

**Never publish `private/`.** It holds the production log spec, a reference log of real production rows, and work firmware. Don't quote PC names, board serials, chip UIDs or firmware names from it in the repo.

## Decisions already made (don't revisit without asking)

- **Wrap the CLI. Don't use probe-rs.** We want exact parity with ST's tooling (option bytes, RDP regression, external loaders) and we already trust that engine. Text parsing is the accepted cost.
- **Windows only.** Linux builds exist only for development and CI. Keep Windows-specific code behind `#[cfg(windows)]`.
- **MCU-agnostic.** Never hard-code a part. Get device facts from the CLI's connect output, then from CubeProgrammer's `Data_Base` XML, then from user `[[overrides]]` in settings.
- **The probe is chosen by serial number (`sn=`), never by index.**
- **Drop-to-flash:** a file passed as argv[1] flashes at once (setting `flash_on_launch`, default on). A file dropped on the window only loads it unless `flash_on_drop` is on. With more than one probe, an automatic flash always asks which probe to use.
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
| `build.rs`, `assets/` | Embeds `assets/icon.ico` and version info in the Windows exe (`winresource`; skipped on other targets, and only a warning if `rc.exe` is missing). `assets/icon.png` is the runtime window icon. Both are drawn by `tools/icon/make_icon.py` (Pillow): a Dracula-coloured drop with a lightning bolt. |
| `src/theme.rs` | Dracula palette and egui visuals, applied in `App::new`. `app.rs` takes its status colours from here. |
| `src/app.rs` | The egui UI. One `Job` at a time; `poll()` drains the channel each frame and `finish()` dispatches on `JobKind`. Every command's output is re-parsed for the device block. |
| `tools/fake-cli/` | Stand-ins for the CLI (`.cmd` for Windows, `.sh` for WSL or Linux). `TWO=1` reports two probes; `BAD=1` adds one the CLI cannot open. |

egui 0.38 API notes (it changed a lot recently):
- `App::ui(&mut self, ui, frame)` replaces `update`.
- Panels use `egui::Panel::top/bottom(..).show(ui, ..)`.
- Use `Id::unique` (`Id::new` is deprecated).
- A dropped file is `Arc<dyn DroppedFile>`; call `.path()` on it.
- `Modal::new(id).show(ctx, ..)`.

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
cargo run -- some.hex
```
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
- **Identify** (button next to Refresh): these ST-LINK/V2 dongles' LEDs stay solid red whatever the host does, and the CLI has no LED command, so LED blinking was dropped. Identify instead hot-plug-connects to each probe in turn (`JobKind::Identify(serial)`, `App::identify_queue`) and stores `parse::target_summary` per serial in `App::seen`, which the probe list shows. When a `Voltage : 0.00V` line arrives, the call is killed: that line streams about 45 ms after start, which saves the CLI's 15 s retry, and the probe was fine afterwards. A hot-plug connect to the running G474 took 243 ms and found it.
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
3. Progress runs 0→100 for the download, then 50→100 for the verify, in one bar. Labelling the phase ("Download", "Verify") from the preceding `Download in Progress:` / `Read progress:` line would be clearer.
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
