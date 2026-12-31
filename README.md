# dropflash

A small Windows GUI for `STM32_Programmer_CLI.exe`, for when you don't want to open the full STM32CubeProgrammer GUI.

- **Drop a firmware file on `dropflash.exe`**: it mass-erases, flashes, verifies and resets. If more than one ST-LINK is connected, it asks which one.
- **Open it on its own**: pick the probe and connection settings, then flash, read flash to `.hex`/`.bin`/`.srec`, mass erase, reset, or view and edit option bytes.

It needs STM32CubeProgrammer installed, because it runs ST's own CLI for every operation.

![dropflash with two ST-LINK probes identified](docs/screenshot.png)

Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Build

Install Rust from https://rustup.rs (the default MSVC toolchain is fine). It needs Visual Studio Build Tools with the "Desktop development with C++" workload for the linker and Windows SDK. Then run:

```
cargo build --release
```

The exe is `target\release\dropflash.exe`. Copy it anywhere. A desktop shortcut to it works as a drop target.

`cargo test` runs the output-parser tests.

## Usage

```
dropflash.exe                 open the window
dropflash.exe fw.hex          open with fw.hex loaded and flash it (see "Flash on launch")
dropflash.exe --auto fw.hex   flash immediately even if "Flash on launch" is off
dropflash.exe --tray          start in the tray, no window (used by "Start with Windows")
```

| Tab | What it does |
|---|---|
| Flash | Programs `.hex`/`.elf`/`.srec` at their own addresses. A `.bin` uses the load address shown (default `0x08000000`). You can turn mass erase, verify and reset on or off. An external loader (`.stldr`) dropdown appears if CubeProgrammer has any. |
| Read | Fills in the start address and size from the target after you connect. Preset buttons come from the reported flash size and, where it can read them, from CubeProgrammer's device database. The file extension sets the output format. |
| Erase / Reset | Mass erase (asks first), software reset, or NRST reset. |
| Option bytes | Reads every option byte the part has into an editable table, and has a "Remove read protection" button (RDP=0xAA). Both ask before writing. |
| Logs | The programming log as a table, newest first: search, filter by result, click a row for all its fields. It never locks the file (Excel can have it open). Open file, Show in folder, or view another PC's log. |
| Settings | CLI path (empty = auto-detect), Flash on launch, Live status, tray and Drop Pad options, and the programming log. Instead of the log, this tab shows About: the version, links, the update check and the changelog. |

**Dropping a file on the window:** while you drag a file over the window, it shows what a drop will do. Above the divider the file is only loaded; below it, the file is loaded and flashed. Only firmware files are taken (`.hex`, `.elf`, `.axf`, `.out`, `.bin`, `.srec`, `.s19`, `.s28`, `.s37`, `.mot`); anything else is refused.

**One copy at a time:** if dropflash is already open, dropping a file on the exe or a shortcut (or "Open with", or a "Send to" shortcut) hands the file to the open copy, which comes to the front and flashes it, or only loads it if "Flash on launch" is off. Set `DROPFLASH_MULTI=1` to allow a second copy.

The Flash button and a status box sit at the top on every tab and never change size: it says what's running and which step a flash is on (Erasing, Programming, Verifying…, with a progress bar), the last PASS or FAIL, or that it's ready. Loading another file clears a PASS or FAIL, so it never looks as if the new file was flashed. **Recent** beside Browse lists the last 10 files flashed or loaded. Drag the divider above the log to give the tab or the log more room.

**Live status** (Settings, off by default) keeps the probe list and target voltages current while the window or the Drop Pad is showing: the ST-LINKs are listed every 2 s and their targets read (hot plug, no halt) every 10 s. While dropflash has a probe open, CubeIDE or CubeProgrammer can't, so they may occasionally find it busy.

**Tray icon:** closing the window keeps dropflash running in the notification area ("Close to tray" in Settings). Double-click the icon for the window; right-click for Open, Drop Pad and Quit. "Start with Windows" (Settings) puts dropflash in your sign-in apps (the per-user `Run` registry key, no admin rights needed), starting in the tray with no window.

**Drop Pad:** click the tray icon and a small always-on-top drop target pops up beside it. Drop a `.hex` or `.elf` on it and it flashes straight away; the pad turns green or red. Dragging a file onto the tray icon brings the pad up too, and it goes away again if you drop the file somewhere else. Drag the pad anywhere to move it; **Open** or a double-click opens the window, **×** or Esc hides it. (Windows doesn't let you drop files on tray icons or taskbar buttons, which is why the pad is a small window.) Untick "Clicking the tray icon shows the Drop Pad" to have the click open the window instead.

**Updates:** with "Check for updates" on (under Settings, About), dropflash asks GitHub for the latest release 15 s after it starts and then once a day, using Windows' own `curl.exe`. A newer release puts a dot on the Settings tab and an item in the tray menu; nothing pops up.

The probe list refreshes at startup, when you press Refresh, and whenever the window regains focus. The probe is always chosen by serial number, so index order doesn't matter.

**Several ST-LINKs:** press **Refresh** to list the probes and label each one with the target it is wired to, for example `STM32G47x/G48x/G414 at 3.19V` or `no target (0 V)`. It connects to each probe once in hot-plug mode, so targets are not halted or reset, and it takes well under a second. dropflash does the same by itself, quietly (the log only notes changes), when it starts, when its window comes back and when the Drop Pad opens. **Connect / Info** is different: it connects with your Mode and Reset settings, as a flash does, so in Normal or Under-reset mode the chip is halted or reset. (ST-LINK/V2 dongles have no LED the CLI can control, so the label is how you tell them apart.) With several probes, nothing is selected until you choose one, so a command never goes to a probe by accident. ST-LINKs that another program has open are listed greyed out. Probe scans use `-l st-link-only`, which doesn't touch the targets and takes about 0.15 s.

## Programming log

Every flash attempt (pass, fail or cancelled) adds one row to `programming_log_<PC>-dropflash.csv`, by default in the folder holding `dropflash.exe`, or `Documents\dropflash logs` if that folder can't be written to, as under Program Files (Settings tab: on/off, folder, Open folder). The format is in [LOG_FORMAT.md](LOG_FORMAT.md): file name, chip ID and unique ID, SHA-256 of the file, result, failed step, error and duration. Optional fields (board, board serial, MCU, operator, notes) are under "Log details" on the Flash tab. The file only ever grows, one row at a time, so it is safe to copy into a shared folder or merge with other logs.

If the log is open in Excel, dropflash won't start a flash, and any row it couldn't write waits and is retried. `app_image_sha256` is a hash of the decoded firmware image (address and data), so the same build saved with different line endings gets the same value, and so does an `.elf` and the `.hex` made from it; `app_sha256` is the plain file hash.

## How it finds things

- **CLI:** the Settings path, then `STM32_PRG_PATH`, then `Program Files\STMicroelectronics\STM32Cube\STM32CubeProgrammer\bin`, then `C:\ST\...`, then `PATH`.
- **Device:** each command's connect block (device ID, name, flash size, CPU) updates the header, so no MCU is hard-coded.
- **Memory regions:** read on a best-effort basis from `Data_Base\STM32_Prog_DB_0x<ID>.xml` next to `bin`. If that file doesn't parse, it falls back to the reported flash size.

## Device overrides

If a part reports the wrong flash size (some F103C8 boards have 128 KB but report 64 KB), add this to `%APPDATA%\dropflash\settings.toml`:

```toml
[[overrides]]
device_id = "0x410"
flash_size = "128K"
flash_base = "0x08000000"
note = "F103C8 boards with 128 KB"
```

## Code layout

- `src/cli.rs` finds the CLI, builds argument lists, and runs it with streamed output. It has no UI code.
- `src/parse.rs` parses probe lists, device info, option bytes, progress bars, and the device database. The tests use sample output.
- `src/settings.rs` loads and saves the TOML settings.
- `src/proglog.rs` writes the programming log and decodes firmware files for the image hash. It has no UI code.
- `src/theme.rs` holds the colour theme.
- `src/app.rs` is the egui UI.
- `tools/fake-cli/` holds stand-ins for the CLI, for trying the UI without hardware (see CLAUDE.md).

If a CubeProgrammer update changes its output format, paste the new output into a test in `parse.rs` and adjust the parser.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

dropflash is not affiliated with or endorsed by STMicroelectronics. STM32, ST-LINK and STM32CubeProgrammer are trademarks of STMicroelectronics. dropflash doesn't include any ST software: it runs the copy of STM32CubeProgrammer you have installed. The colour theme is [Dracula](https://draculatheme.com) (MIT).
