# Programming log format

dropflash writes one CSV row for every flash attempt: pass, fail or cancelled. This page describes the file, so that other tools can read it, or write rows in the same layout and have them merged.

The first 21 columns, their order and their value formats are fixed. dropflash's own columns come after them. Columns are only ever added at the end, never renamed, removed or reordered.

## File

| Rule | Detail |
|---|---|
| Name | `programming_log_<PC>-dropflash.csv`, where `<PC>` is the Windows computer name. Each program should write its own file, never a shared one. Names starting with `programming_log_MASTER` are reserved for merged logs. |
| Folder | The folder holding `dropflash.exe` if it can be written to, else `Documents\dropflash logs`. You can change it in Settings. |
| Encoding | UTF-8 without a BOM. Readers should accept a BOM too. |
| CSV | Comma-separated, CRLF line endings, fields quoted only when needed (as Python's `csv` module does). |
| Header | Written once, when the file is new or empty. If the file already has a header, dropflash writes its rows in that header's column order and leaves out any columns the header doesn't have. |
| Writing | Append-only: for each row, open the file, append one row, close it. The file is never held open, rewritten or reordered. |
| Locked file | If the file can't be opened for append (usually because it's open in Excel), dropflash won't start a flash. A row that can't be written is kept and retried every few seconds. Rows still waiting when dropflash closes are saved to `…-unsaved-<time>.csv` next to the log. |

## Columns

| # | Column | Meaning and format | Example |
|---|---|---|---|
| 1 | `timestamp_utc` | End of the attempt, UTC, ISO 8601 to the second with offset | `2026-12-28T20:54:32+00:00` |
| 2 | `pc_name` | Windows `COMPUTERNAME` (else the hostname) | `BENCH-PC` |
| 3 | `script_rev` | Version of the tool that wrote the row | `0.1.0` |
| 4 | `cube_ver` | STM32CubeProgrammer version, from the CLI's banner | `2.23.0` |
| 5 | `hw_setup` | How the target was connected, as a short lowercase word. A setting in dropflash (default `probes`). | `probes`, `fixture` |
| 6 | `board` | Board type (optional, typed by the user) | `controller` |
| 7 | `board_sn` | Board serial number (optional, typed per board) | `SN-0042` |
| 8 | `mcu` | Which MCU on the board (optional) | `main` |
| 9 | `chip_dev_id` | Device ID from the connect output, `0x` + 3 uppercase hex digits. Blank if the chip never answered. | `0x469` |
| 10 | `chip_uid` | 96-bit unique ID: three 32-bit words, 8 uppercase hex digits each, joined by `-`, in the order the CLI prints them. Blank if not read. | `00200041-3233510A-35383931` |
| 11 | `option_bytes` | Option bytes set during the attempt. dropflash leaves it blank. | |
| 12 | `bl_file` | Bootloader file name, for tools that flash one separately. Blank in dropflash. | |
| 13 | `bl_sha256` | SHA-256 of that file | |
| 14 | `bl_addr` | Address it was flashed at | |
| 15 | `app_file` | Name of the file flashed | `app.hex` |
| 16 | `app_sha256` | SHA-256 of the file's bytes as read from disk, lowercase hex | `cc4643…` |
| 17 | `app_addr` | Flash address, for `.bin` files only. Blank for `.hex`/`.elf`/`.srec`. | `0x08000000` |
| 18 | `result` | `pass`, `fail` or `aborted` (cancelled, or dropflash closed mid-flash) | `pass` |
| 19 | `failed_step` | Step that was running when it stopped: `connect`, `erase`, `flash_app`, `verify` or `reset`. Blank on `pass`. | `flash_app` |
| 20 | `error` | One line: dropflash's message, then ` \| ` and the CLI's error line, if there is one | `FAIL: app.hex (exit code 1) \| Error: No STM32 target found!` |
| 21 | `duration_s` | Seconds from the start of the attempt to the end, one decimal | `2.1` |
| 22 | `tool` | Program that wrote the row | `dropflash` |
| 23 | `port` | `SWD` or `JTAG` | `SWD` |
| 24 | `probe_sn` | ST-LINK serial number | `56FF6F067189545523332587` |
| 25 | `operator` | Who ran it (optional) | |
| 26 | `notes` | Free text (optional) | |
| 27 | `app_image_sha256` | Hash of the decoded firmware image (see below) | `0bac44…` |

A `failed_step` of `connect` means the flash was never touched. Any other failed step means the chip may be blank or partly written.

## Firmware hashes

`app_sha256` is the plain file hash, the same as `Get-FileHash -Algorithm SHA256`. It changes when a `.hex` file is saved with different line endings, even though the firmware is the same.

`app_image_sha256` doesn't change in that case. It is computed over the decoded image: the bytes the file puts into flash, merged into contiguous runs in address order (later data wins where it overlaps). Each run adds three things to the hash:
1. its start address, 8 bytes big-endian
2. its length, 8 bytes big-endian
3. its bytes

It is computed for these files:
- **Intel HEX:** `.hex`, `.ihex`
- **Motorola S-record:** `.srec`, `.s19`, `.s28`, `.s37`, `.mot`
- **ELF:** `.elf`, `.axf`, `.out`. Each section that has contents is placed at the address it is stored in flash, as `objcopy -O ihex` does, so an `.elf` and the `.hex` made from it get the same value.
- **Binary:** `.bin`, placed at the load address.

It is blank for other files.

## Unique ID

After each attempt in which the chip answered, dropflash reads the UID with `-r32 <address> 12`, using a hot-plug connect so the chip isn't reset. The address depends on the device ID:

| Family | Device IDs | UID address |
|---|---|---|
| F0, F3 | 0x440 0x442 0x444 0x445 0x448, 0x422 0x432 0x438 0x439 0x446 | `0x1FFFF7AC` |
| F4 | 0x413 0x419 0x421 0x423 0x431 0x433 0x434 0x441 0x458 0x463 | `0x1FFF7A10` |
| F7 | 0x449 0x451 | `0x1FF0F420` |
| F7 (F72x/F73x) | 0x452 | `0x1FF07A10` |
| H7 | 0x450 0x483 | `0x1FF1E800` |
| H7 | 0x480 | `0x08FFF800` |
| G0, G4, L4/L4+ | 0x456 0x460 0x466 0x467, 0x468 0x469 0x479, 0x415 0x435 0x461 0x462 0x464 0x470 0x471 | `0x1FFF7590` |

For other parts, set `uid_addr` for that device under `[[overrides]]` in the settings file. If the ID is unknown or the read fails, the UID is left blank; that never fails the attempt.

## Example

```csv
timestamp_utc,pc_name,script_rev,cube_ver,hw_setup,board,board_sn,mcu,chip_dev_id,chip_uid,option_bytes,bl_file,bl_sha256,bl_addr,app_file,app_sha256,app_addr,result,failed_step,error,duration_s,tool,port,probe_sn,operator,notes,app_image_sha256
2026-12-28T20:54:32+00:00,BENCH-PC,0.1.0,2.23.0,probes,controller,SN-0042,main,0x469,00200041-3233510A-35383931,,,,,app.hex,cc464351e5c4a4fc12cda2683762fbf3e765460b28a2c366dfdb7d9c80abd72a,,pass,,,2.1,dropflash,SWD,56FF6F067189545523332587,,,0bac446269f320cc66c30b04d07cdab8e8cfe56aab772a0c29dee86739ea4106
2026-12-28T21:02:10+00:00,BENCH-PC,0.1.0,2.23.0,probes,controller,SN-0043,main,,,,,,,app.hex,cc464351e5c4a4fc12cda2683762fbf3e765460b28a2c366dfdb7d9c80abd72a,,fail,connect,FAIL: app.hex (exit code 1): target not powered (0 V on the ST-LINK) | Error: No STM32 target found!,15.2,dropflash,SWD,56FF6F067189545523332587,,,0bac446269f320cc66c30b04d07cdab8e8cfe56aab772a0c29dee86739ea4106
```

The second attempt failed at `connect`, so the chip ID and UID are blank.
