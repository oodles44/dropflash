# Changelog

All notable changes to dropflash are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the version numbers follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.4.0] - 2026-12-31

### Added
- "Start with Windows" (Settings, with the tray options): adds dropflash to your sign-in apps, starting in the tray with no window. Turning it off in Task Manager's Startup apps shows here too.
- `--tray` starts dropflash in the tray without opening the window.
- Connect / Info also reads the chip's unique ID (as a flash already did for the log). It shows on the device line at the top (click to copy) and in the log.

### Changed
- "Log details (optional)" on the Flash tab starts expanded.

## [0.3.0] - 2026-12-30

### Added
- **Logs** tab: the programming log as a table, newest first, with search, a pass/fail/aborted filter and counts. Click a row for every field (Copy row gives it as a CSV line). It reads the file without locking it, so it works while Excel has it open, and picks up new rows by itself. Open file, Show in folder, and Other log… to view another PC's log.

### Changed
- Dropping a file on the window: the upper part (above the divider) loads it, the lower part loads and flashes it. A faded overlay shows the two zones and lights up the one under the pointer while you drag. This replaces the "flash on drop" setting.
- A file dropped on the Drop Pad always flashes.
- New icon: the drop alone, as big as the icon allows, with no background tile, so the drop and bolt are easier to see in the tray and taskbar.

### Fixed
- Any file could be loaded and flashed. Only firmware files are taken now (`.hex`, `.elf`, `.axf`, `.out`, `.bin`, `.srec`, `.s19`, `.s28`, `.s37`, `.mot`): another file dropped on the window or the pad, or handed over at launch, is refused with a message, and the drag overlay turns red while it's over the window or pad.
- Cancelling a flash logged the attempt as `fail` instead of `aborted` (on Windows a stopped CLI reports exit code 1).

## [0.2.0] - 2026-12-30

### Added
- The divider above the log (or, on Settings, above About) can be dragged to give the tab or the log more room. Settings keeps its own split. Both are remembered.
- The tray icon's right-click menu has a ticked "Closing the window keeps dropflash in the tray" item, to turn closing to the tray off or on without opening Settings.
- The status box and the Drop Pad show which step a flash is on: Connecting, Erasing, Programming, Verifying, Resetting (from the CLI's own step lines). The progress bar starts again for each step.
- Recent files: a **Recent** menu beside Browse lists the last 10 firmware files flashed or loaded, with their folder; picking one loads it.
- Live status (Settings, off by default): while the window or the Drop Pad is showing and nothing runs, the ST-LINKs are listed every 2 s and their targets read every 10 s.
- Tray icon. Closing the window keeps dropflash running there ("Close to tray", on by default). Double-click it for the window; right-click for Open, Drop Pad and Quit.
- Drop Pad: click the tray icon and a small always-on-top drop target pops up beside it. A dropped file flashes (the pad turns green or red), or, with "flash on drop" off, the pad shows a Flash button. Dragging a file onto the tray icon brings the pad up too. Drag it anywhere to move it.
- One copy at a time: launching dropflash with a file while it's already open hands the file to the open copy, which flashes or loads it (on the pad if the window is in the tray). `DROPFLASH_MULTI=1` allows a second copy.
- The version is shown in the title bar and in a new About section on the Settings tab, with links, the changelog, and an update check: GitHub is asked for the latest release 15 s after startup and then daily, and a newer one marks the Settings tab and the tray menu. It can be turned off.
- Fake CLI: `NOTARGET_FILE` makes connects see 0 V while that file exists; `SLOW=1` makes a flash take about 10 s, step by step.

### Changed
- The Flash button and a fixed-size status box sit at the top of every tab. The box shows what's running (with progress), the last PASS or FAIL, or "Ready". The tab content above the log has a fixed height, so the layout no longer moves about between tabs and results.
- Loading another file (drop, Browse, or typing) clears the PASS or FAIL, so it never looks as if the new file was flashed.
- A file dropped while a probe scan or Identify is running now flashes when it finishes, instead of only being loaded.
- Background checks are quiet. The probe scan when the window gets focus, the pad opens or dropflash starts, the Identify after it, and the chip-UID read after a flash no longer write their command and output to the log or show in the status box. The log gets one line when something changed (a probe came or went, a target's label changed), and the full output when a check fails. They run at most every 5 s, and they no longer grey out the buttons: a button pressed meanwhile waits for the check, or stops a background Identify.
- Refresh and Identify are one button: **Refresh** lists the ST-LINKs and then labels each with its target. Connect / Info has a tooltip saying how it differs (it connects like a flash, so it can halt or reset the chip).
- Connect / Info lets the chip run again afterwards (`-run`), instead of leaving it halted. Not in Hot plug mode, which never stops it.
- After that automatic scan, each probe's target is read again (a hot-plug connect: no halt, no reset; the selected probe first), so names and voltages are current each time you come back to the window or open the pad.
- The probe label and device line update while a command runs (as soon as the CLI prints the voltage and device), not only when it ends.
- With 0 V on the ST-LINK, every command (Connect / Info, flash, erase, reads) now stops at once with "target not powered" instead of waiting about 15 s for the CLI to give up. A flash stopped this way is logged as `fail` at the `connect` step.
- While the window is hidden or minimized, finished jobs, the chip-UID read and the log row are handled straight away.

### Fixed
- The log's Copy button, and Ctrl+C on selected text, did nothing: eframe's clipboard support wasn't built in.
- When Identify or a connect finds no target (0 V, nothing on SWD), the device line under the probe list no longer keeps showing the old chip and voltage. It says "no target" instead, and a result banner about the old chip is cleared.
- A window left as a sliver after a remote-desktop reconnect is put back to its saved size. If Explorer restarts, the tray icon comes back.
## [0.1.1] - 2026-12-29

### Fixed
- Identify no longer shows its results in the green pass/fail banner or the window title, where they looked like a successful flash. The results stay in the Probe list, and with several probes and none chosen, a hint points there.
- Fake CLI (`tools/fake-cli`): a connect now answers as the probe named by `sn=` instead of always the first, and the second fake probe reports a different chip (STM32G071).

## [0.1.0] - 2026-12-29

First public release.

### Added
- Drop-to-flash: a firmware file dropped on `dropflash.exe` (or a shortcut to it) is mass-erased, flashed, verified and reset. With more than one ST-LINK, it asks which one.
- Probe list chosen by serial number, with Identify to show which target is on which probe.
- Flash, read flash to `.hex`/`.bin`/`.srec`, mass erase, reset, and view or edit option bytes. Destructive actions ask for confirmation.
- Device facts from the CLI's connect output, then CubeProgrammer's device database, then user overrides in settings.
- Programming log: one CSV row per flash attempt, as described in [LOG_FORMAT.md](LOG_FORMAT.md). It includes SHA-256 hashes of the file and of the decoded image (`.hex`, `.srec`, `.bin`, `.elf`) and the chip's unique ID.
- Dracula theme, app icon, and a remembered window size.

[Unreleased]: https://github.com/oodles44/dropflash/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/oodles44/dropflash/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/oodles44/dropflash/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/oodles44/dropflash/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/oodles44/dropflash/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/oodles44/dropflash/releases/tag/v0.1.0
