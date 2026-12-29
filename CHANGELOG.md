# Changelog

All notable changes to dropflash are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the version numbers follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Drop Pad (Settings): dropflash can start as a small always-on-top drop target. A dropped file flashes (pad turns green or red) or opens the full window with the file loaded, per "flash on drop". Click its taskbar button to hide or show it; Open and Pad switch between it and the full window. Its position is remembered and kept on screen.
- One copy at a time: launching dropflash with a file while it's already open hands the file to the open copy, which comes to the front (even from minimized) and flashes or loads it. `DROPFLASH_MULTI=1` allows a second copy.

### Changed
- A file dropped while a probe scan or Identify is running now flashes when it finishes, instead of only being loaded.
- While the window is minimized, finished jobs, the chip-UID read and the log row are handled straight away instead of when the window is next shown.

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

[Unreleased]: https://github.com/oodles44/dropflash/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/oodles44/dropflash/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/oodles44/dropflash/releases/tag/v0.1.0
