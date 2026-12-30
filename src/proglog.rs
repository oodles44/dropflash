//! Programming log: one CSV row per flash attempt, in the format defined in
//! `LOG_FORMAT.md`. No egui here, so it stays unit-testable.
//!
//! The contract in short: a fixed column order (extras only ever appended),
//! append-only writes that open, write one row and close, a header only for a
//! new or empty file, and rows written to match the header the file already
//! has.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The 21 contract columns, then this tool's extras (section 5 of the spec).
/// Only ever add to the end.
pub const COLUMNS: [&str; 27] = [
    "timestamp_utc",
    "pc_name",
    "script_rev",
    "cube_ver",
    "hw_setup",
    "board",
    "board_sn",
    "mcu",
    "chip_dev_id",
    "chip_uid",
    "option_bytes",
    "bl_file",
    "bl_sha256",
    "bl_addr",
    "app_file",
    "app_sha256",
    "app_addr",
    "result",
    "failed_step",
    "error",
    "duration_s",
    "tool",
    "port",
    "probe_sn",
    "operator",
    "notes",
    "app_image_sha256",
];

/// One attempt. Every field is the column's text, blank when unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    pub timestamp_utc: String,
    pub pc_name: String,
    pub script_rev: String,
    pub cube_ver: String,
    pub hw_setup: String,
    pub board: String,
    pub board_sn: String,
    pub mcu: String,
    pub chip_dev_id: String,
    pub chip_uid: String,
    pub option_bytes: String,
    pub app_file: String,
    pub app_sha256: String,
    pub app_addr: String,
    pub result: String,
    pub failed_step: String,
    pub error: String,
    pub duration_s: String,
    pub port: String,
    pub probe_sn: String,
    pub operator: String,
    pub notes: String,
    pub app_image_sha256: String,
}

pub const TOOL: &str = "dropflash";

impl Record {
    /// The value for a column name; blank for columns this tool doesn't fill
    /// (the bootloader ones) and for names it doesn't know.
    pub fn get(&self, column: &str) -> &str {
        match column {
            "timestamp_utc" => &self.timestamp_utc,
            "pc_name" => &self.pc_name,
            "script_rev" => &self.script_rev,
            "cube_ver" => &self.cube_ver,
            "hw_setup" => &self.hw_setup,
            "board" => &self.board,
            "board_sn" => &self.board_sn,
            "mcu" => &self.mcu,
            "chip_dev_id" => &self.chip_dev_id,
            "chip_uid" => &self.chip_uid,
            "option_bytes" => &self.option_bytes,
            "app_file" => &self.app_file,
            "app_sha256" => &self.app_sha256,
            "app_addr" => &self.app_addr,
            "result" => &self.result,
            "failed_step" => &self.failed_step,
            "error" => &self.error,
            "duration_s" => &self.duration_s,
            "tool" => TOOL,
            "port" => &self.port,
            "probe_sn" => &self.probe_sn,
            "operator" => &self.operator,
            "notes" => &self.notes,
            "app_image_sha256" => &self.app_image_sha256,
            _ => "",
        }
    }
}

// ---------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------

/// Quote only when needed, as Python's `csv` module does.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn csv_line<'a>(fields: impl IntoIterator<Item = &'a str>) -> String {
    let v: Vec<String> = fields.into_iter().map(csv_field).collect();
    format!("{}\r\n", v.join(","))
}

/// Split one CSV line (enough for a header row: quoted fields allowed).
fn split_csv(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// A whole CSV text as rows of fields. Quoted fields may hold commas,
/// doubled quotes and line breaks; blank lines are skipped. Lenient: a
/// missing closing quote just ends the field at the end of the text.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.trim_start_matches('\u{feff}');
    let mut rows = vec![];
    let mut row = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut cur)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut cur));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                }
                row.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() || !row.is_empty() {
        row.push(cur);
        rows.push(row);
    }
    rows
}

/// A programming log read for viewing: its header and its rows, oldest first.
#[derive(Clone, Debug, Default)]
pub struct LogTable {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl LogTable {
    /// A row's value in the named column (blank if the file has no such column).
    pub fn get<'a>(&self, row: &'a [String], col: &str) -> &'a str {
        self.header
            .iter()
            .position(|h| h == col)
            .and_then(|i| row.get(i))
            .map_or("", String::as_str)
    }
}

/// Read a log for viewing. A plain shared read: it never locks the file, and
/// works while Excel has it open.
pub fn read_log(path: &Path) -> std::io::Result<LogTable> {
    let bytes = std::fs::read(path)?;
    let mut rows = parse_csv(&String::from_utf8_lossy(&bytes));
    if rows.is_empty() {
        return Ok(LogTable::default());
    }
    let header = rows.remove(0).into_iter().map(|h| h.trim().to_string()).collect();
    Ok(LogTable { header, rows })
}

/// One row back as a CSV line (for copying).
pub fn row_csv(row: &[String]) -> String {
    csv_line(row.iter().map(String::as_str)).trim_end().to_string()
}

/// The header of an existing log, or `None` if the file is missing or empty.
fn existing_header(path: &Path) -> std::io::Result<Option<Vec<String>>> {
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut first = String::new();
    std::io::BufReader::new(f).read_line(&mut first)?;
    let first = first.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']);
    if first.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(split_csv(first).into_iter().map(|c| c.trim().to_string()).collect()))
}

/// Append one row: open, write, close. A new or empty file gets the header
/// first. The row follows the file's own header, so a log started by another
/// version (more or fewer columns) stays consistent. Fails if the file can't
/// be opened, usually because Excel has it open; the caller keeps the row.
pub fn append(path: &Path, rec: &Record) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let header = existing_header(path)?;
    let mut text = String::new();
    let cols: Vec<String> = match header {
        Some(h) => h,
        None => {
            text.push_str(&csv_line(COLUMNS));
            COLUMNS.iter().map(|c| c.to_string()).collect()
        }
    };
    text.push_str(&csv_line(cols.iter().map(|c| rec.get(c))));
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(text.as_bytes())
}

/// Whether the log can be appended to right now (it is created if missing).
pub fn check_writable(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path).map(|_| ())
}

/// `programming_log_<PC>-dropflash.csv`: this tool's own file, never shared
/// with another program, and never starting with `programming_log_MASTER`
/// (a name kept for merged logs).
pub fn file_name(pc: &str) -> String {
    let mut pc: String = pc
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if pc.is_empty() {
        pc = "PC".into();
    }
    if pc.to_ascii_uppercase().starts_with("MASTER") {
        pc = format!("PC-{pc}");
    }
    format!("programming_log_{pc}-{TOOL}.csv")
}

/// Windows `COMPUTERNAME`, else the host name, else "unknown".
pub fn pc_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

// ---------------------------------------------------------------------------
// Hashes
// ---------------------------------------------------------------------------

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// The two hashes of a firmware file: the raw bytes (`app_sha256`, which
/// changes with line endings) and the decoded image (`app_image_sha256`).
#[derive(Clone, Debug, PartialEq)]
pub struct FileHashes {
    pub raw: String,
    pub image: Option<String>,
}

/// Hashes files once per session, keyed on path, size and modified time, so
/// a rebuilt file is hashed again.
#[derive(Default)]
pub struct HashCache(HashMap<(PathBuf, u64, Option<SystemTime>), FileHashes>);

impl HashCache {
    /// `bin_addr` places a raw `.bin` for the image hash.
    pub fn get(&mut self, path: &Path, bin_addr: u64) -> std::io::Result<FileHashes> {
        let meta = std::fs::metadata(path)?;
        let key = (path.to_path_buf(), meta.len(), meta.modified().ok());
        if let Some(h) = self.0.get(&key)
            && !is_bin(path)
        {
            return Ok(h.clone());
        }
        let bytes = std::fs::read(path)?;
        let h = FileHashes { raw: hex(&Sha256::digest(&bytes)), image: image_sha256(path, &bytes, bin_addr) };
        self.0.insert(key, h.clone());
        Ok(h)
    }
}

fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn is_bin(path: &Path) -> bool {
    ext(path) == "bin"
}

/// SHA-256 of the decoded flash image, which doesn't depend on how the file is
/// stored (line endings, record length, record order). The image is the data
/// as contiguous runs in address order; each run is hashed as its start
/// address (8 bytes, big endian), its length (8 bytes, big endian), then its
/// bytes. `.hex`, `.srec`/`.s19`, `.elf`/`.axf`/`.out` and `.bin` are decoded,
/// so an `.elf` and the `.hex` made from it get the same value; `None` for
/// anything else or a file that doesn't decode.
pub fn image_sha256(path: &Path, bytes: &[u8], bin_addr: u64) -> Option<String> {
    let runs = match ext(path).as_str() {
        "hex" | "ihex" => decode_ihex(std::str::from_utf8(bytes).ok()?)?,
        "elf" | "axf" | "out" => decode_elf(bytes)?,
        "srec" | "s19" | "s28" | "s37" | "mot" => decode_srec(std::str::from_utf8(bytes).ok()?)?,
        "bin" => vec![(bin_addr, bytes.to_vec())],
        _ => return None,
    };
    Some(hash_runs(&runs))
}

fn hash_runs(runs: &[(u64, Vec<u8>)]) -> String {
    let mut h = Sha256::new();
    for (addr, data) in runs {
        h.update(addr.to_be_bytes());
        h.update((data.len() as u64).to_be_bytes());
        h.update(data);
    }
    hex(&h.finalize())
}

/// Merge `(address, bytes)` pieces into contiguous runs in address order.
/// Where pieces overlap, the later one in the file wins, as when flashing.
fn to_runs(pieces: Vec<(u64, Vec<u8>)>) -> Vec<(u64, Vec<u8>)> {
    let mut mem: std::collections::BTreeMap<u64, u8> = std::collections::BTreeMap::new();
    for (a, d) in pieces {
        for (i, b) in d.into_iter().enumerate() {
            mem.insert(a + i as u64, b);
        }
    }
    let mut runs: Vec<(u64, Vec<u8>)> = vec![];
    for (a, b) in mem {
        match runs.last_mut() {
            Some((start, data)) if *start + data.len() as u64 == a => data.push(b),
            _ => runs.push((a, vec![b])),
        }
    }
    runs
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Intel HEX: data (00), EOF (01), segment (02) and linear (04) address
/// records; checksums are checked.
pub fn decode_ihex(text: &str) -> Option<Vec<(u64, Vec<u8>)>> {
    let mut base = 0u64;
    let mut pieces = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let b = hex_bytes(line.strip_prefix(':')?)?;
        if b.len() < 5 || b.len() != b[0] as usize + 5 || b.iter().fold(0u8, |s, x| s.wrapping_add(*x)) != 0 {
            return None;
        }
        let (n, addr, kind, data) = (b[0] as usize, u16::from_be_bytes([b[1], b[2]]) as u64, b[3], &b[4..4 + b[0] as usize]);
        match kind {
            0 => pieces.push((base + addr, data.to_vec())),
            1 => break,
            2 if n == 2 => base = (u16::from_be_bytes([data[0], data[1]]) as u64) << 4,
            4 if n == 2 => base = (u16::from_be_bytes([data[0], data[1]]) as u64) << 16,
            3 | 5 => {}
            _ => return None,
        }
    }
    Some(to_runs(pieces))
}

/// Motorola S-record: S1/S2/S3 data records; checksums are checked.
pub fn decode_srec(text: &str) -> Option<Vec<(u64, Vec<u8>)>> {
    let mut pieces = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let kind = line.strip_prefix('S')?.chars().next()?;
        let b = hex_bytes(&line[2..])?;
        if b.is_empty() || b.len() != b[0] as usize + 1 || b.iter().fold(0u8, |s, x| s.wrapping_add(*x)) != 0xFF {
            return None;
        }
        let alen = match kind {
            '1' => 2,
            '2' => 3,
            '3' => 4,
            '0' | '4'..='9' => continue,
            _ => return None,
        };
        let body = &b[1..b.len() - 1];
        if body.len() < alen {
            return None;
        }
        let addr = body[..alen].iter().fold(0u64, |a, x| (a << 8) | *x as u64);
        pieces.push((addr, body[alen..].to_vec()));
    }
    Some(to_runs(pieces))
}

/// ELF (32 or 64 bit, either byte order): the bytes `objcopy -O ihex` would
/// emit. Those are the allocated sections that have file contents, each at its
/// load address (LMA). The LMA comes from the `PT_LOAD` segment holding the
/// section, as in BFD, so `.data` lands at its flash copy. If the file has no
/// section headers, the `PT_LOAD` segments are used instead.
pub fn decode_elf(b: &[u8]) -> Option<Vec<(u64, Vec<u8>)>> {
    if b.get(..4)? != b"\x7fELF" {
        return None;
    }
    let wide = match b.get(4)? {
        1 => false,
        2 => true,
        _ => return None,
    };
    let be = match b.get(5)? {
        1 => false,
        2 => true,
        _ => return None,
    };
    let num = |at: usize, len: usize| -> Option<u64> {
        let s = b.get(at..at.checked_add(len)?)?;
        let fold = |a: u64, x: &u8| (a << 8) | *x as u64;
        Some(if be { s.iter().fold(0, fold) } else { s.iter().rev().fold(0, fold) })
    };
    // Field width: 4 bytes in ELF32, 8 in ELF64.
    let w = if wide { 8 } else { 4 };
    let (phoff, shoff) = (num(0x18 + w, w)? as usize, num(0x18 + 2 * w, w)? as usize);
    let at = 0x18 + 3 * w + 4 + 2; // after e_flags and e_ehsize
    let (phentsize, phnum) = (num(at, 2)? as usize, num(at + 2, 2)? as usize);
    let (shentsize, shnum) = (num(at + 4, 2)? as usize, num(at + 6, 2)? as usize);

    // (offset, vaddr, paddr, filesz) of each PT_LOAD segment.
    let mut loads = vec![];
    for i in 0..phnum {
        let p = phoff.checked_add(i.checked_mul(phentsize)?)?;
        if num(p, 4)? != 1 {
            continue;
        }
        let f = |k: usize| num(p + if wide { 8 + k * 8 } else { 4 + k * 4 }, w);
        loads.push((f(0)?, f(1)?, f(2)?, f(3)?));
    }
    let slice = |off: u64, len: u64| -> Option<Vec<u8>> {
        let off = usize::try_from(off).ok()?;
        Some(b.get(off..off.checked_add(usize::try_from(len).ok()?)?)?.to_vec())
    };

    let mut pieces = vec![];
    if shnum == 0 || shoff == 0 {
        for &(off, _, paddr, filesz) in &loads {
            if filesz > 0 {
                pieces.push((paddr, slice(off, filesz)?));
            }
        }
        return Some(to_runs(pieces));
    }
    for i in 0..shnum {
        let s = shoff.checked_add(i.checked_mul(shentsize)?)?;
        let kind = num(s + 4, 4)?;
        let flags = num(s + 8, w)?;
        let (addr, off, size) = (num(s + 8 + w, w)?, num(s + 8 + 2 * w, w)?, num(s + 8 + 3 * w, w)?);
        // SHF_ALLOC set, not SHT_NOBITS (.bss) or SHT_NULL, and not empty.
        if flags & 2 == 0 || kind == 8 || kind == 0 || size == 0 {
            continue;
        }
        let lma = loads
            .iter()
            .find(|&&(po, _, _, pf)| po <= off && off.saturating_add(size) <= po.saturating_add(pf))
            .map(|&(po, _, pa, _)| pa.wrapping_add(off - po))
            .unwrap_or(addr);
        pieces.push((lma, slice(off, size)?));
    }
    Some(to_runs(pieces))
}

// ---------------------------------------------------------------------------
// Chip unique ID
// ---------------------------------------------------------------------------

/// Where the 96-bit unique ID lives, by device ID (from each family's
/// reference manual, per the log spec). Parts not listed get a blank UID
/// unless the settings file gives `uid_addr` in an `[[overrides]]` entry.
pub fn uid_address(device_id: u32) -> Option<u32> {
    Some(match device_id {
        0x440 | 0x442 | 0x444 | 0x445 | 0x448 | 0x422 | 0x432 | 0x438 | 0x439 | 0x446 => 0x1FFF_F7AC,
        0x413 | 0x419 | 0x421 | 0x423 | 0x431 | 0x433 | 0x434 | 0x441 | 0x458 | 0x463 => 0x1FFF_7A10,
        0x449 | 0x451 => 0x1FF0_F420,
        0x452 => 0x1FF0_7A10,
        0x450 | 0x483 => 0x1FF1_E800,
        0x480 => 0x08FF_F800,
        0x456 | 0x460 | 0x466 | 0x467 | 0x468 | 0x469 | 0x479 | 0x415 | 0x435 | 0x461 | 0x462 | 0x464
        | 0x470 | 0x471 => 0x1FFF_7590,
        _ => return None,
    })
}

/// The UID from `-r32 <addr> 12` output: the line starting with the address,
/// e.g. `0x1FFF7590 : 00200041 3233510A 35383931`, as three upper-case words
/// joined by `-`.
pub fn parse_uid(out: &str, addr: u32) -> Option<String> {
    out.lines().find_map(|l| {
        let (a, rest) = l.trim().split_once(':')?;
        if crate::parse::parse_hex(a)? != addr {
            return None;
        }
        let words: Vec<String> = rest
            .split_whitespace()
            .take(3)
            .map(|w| w.trim_start_matches("0x").trim_start_matches("0X").to_ascii_uppercase())
            .collect();
        let ok = words.len() == 3 && words.iter().all(|w| w.len() == 8 && w.chars().all(|c| c.is_ascii_hexdigit()));
        ok.then(|| words.join("-"))
    })
}

// ---------------------------------------------------------------------------
// Steps and results
// ---------------------------------------------------------------------------

/// The step a flash command (`-e all -d file -v -rst`, one CLI call) was in
/// when it stopped, from its output. Uses the spec's names where they fit:
/// `connect`, `erase`, `flash_app`, plus `verify` and `reset`.
pub fn failed_step(out: &str) -> &'static str {
    let lower = out.to_ascii_lowercase();
    if crate::parse::parse_device_info(out).device_id.is_none() {
        return "connect";
    }
    let has = |s: &str| lower.contains(s);
    if has("mass erase") && !has("mass erase successfully") {
        return "erase";
    }
    if !has("file download complete") {
        return "flash_app";
    }
    if has("verifying") && !has("download verified successfully") {
        return "verify";
    }
    // Download (and verify, if asked) finished, so what's left is the reset.
    "reset"
}

/// The CLI line to quote in the `error` column: the first `Error: ...` line,
/// else the first line mentioning an error, such as
/// `ST-LINK error (DEV_CONNECT_ERR)` (a common real-world error line).
pub fn cli_error_line(lines: &[String]) -> Option<&str> {
    let lines = || lines.iter().map(|l| l.trim());
    lines()
        .find(|l| l.to_ascii_lowercase().starts_with("error"))
        .or_else(|| lines().find(|l| l.to_ascii_lowercase().contains("error")))
}

/// The `error` column: one line, the tool's message then ` | ` and the CLI's
/// error line if there is one.
pub fn error_text(message: &str, cli_line: Option<&str>) -> String {
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    match cli_line {
        Some(c) => format!("{} | {}", one_line(message), one_line(c)),
        None => one_line(message),
    }
}

/// The CubeProgrammer version from the banner every command prints
/// (`STM32CubeProgrammer v2.23.0`) or from `--version` (`version: 2.23.0`).
pub fn cube_version(out: &str) -> Option<String> {
    let digits = |rest: &str| -> Option<String> {
        let v: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        (!v.is_empty()).then_some(v)
    };
    out.lines().find_map(|l| {
        let l = l.trim();
        let banner = l.strip_prefix("STM32CubeProgrammer v").and_then(digits);
        banner.or_else(|| {
            let i = l.to_ascii_lowercase().find("version:")?;
            digits(&l[i + 8..])
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quoting() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(split_csv("a,\"b,c\",\"d\"\"e\""), vec!["a", "b,c", "d\"e"]);
    }

    #[test]
    fn columns_start_with_the_contract() {
        let contract = "timestamp_utc,pc_name,script_rev,cube_ver,hw_setup,board,board_sn,mcu,chip_dev_id,chip_uid,option_bytes,bl_file,bl_sha256,bl_addr,app_file,app_sha256,app_addr,result,failed_step,error,duration_s";
        assert_eq!(COLUMNS[..21].join(","), contract);
    }

    fn temp_log(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("dropflash-test-{}-{name}.csv", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn append_writes_header_once_and_follows_existing_header() {
        let p = temp_log("append");
        let r = Record { app_file: "fw.hex".into(), result: "pass".into(), error: "a, b".into(), ..Default::default() };
        append(&p, &r).unwrap();
        append(&p, &r).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = text.split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], COLUMNS.join(","));
        assert_eq!(split_csv(lines[1]).len(), COLUMNS.len());
        assert_eq!(split_csv(lines[1])[19], "a, b");
        assert_eq!(split_csv(lines[1])[21], "dropflash");

        // A file started by an older tool with only the 21 columns (and a BOM):
        // rows must not get more fields than its header.
        let p2 = temp_log("old");
        std::fs::write(&p2, format!("\u{feff}{}\r\n", COLUMNS[..21].join(","))).unwrap();
        append(&p2, &r).unwrap();
        let text = std::fs::read_to_string(&p2).unwrap();
        let row = text.split("\r\n").nth(1).unwrap();
        assert_eq!(split_csv(row).len(), 21);
        assert_eq!(split_csv(row)[17], "pass");
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&p2);
    }

    #[test]
    fn log_reads_back_with_awkward_fields() {
        let p = temp_log("readback");
        let a = Record { app_file: "a.hex".into(), result: "pass".into(), ..Default::default() };
        let b = Record {
            app_file: "b \"v2\".hex".into(),
            result: "fail".into(),
            error: "FAIL: b, at 43%\nError: failed to download  Sector[0]".into(),
            ..Default::default()
        };
        append(&p, &a).unwrap();
        append(&p, &b).unwrap();
        let t = read_log(&p).unwrap();
        assert_eq!(t.header.len(), COLUMNS.len());
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.get(&t.rows[1], "app_file"), "b \"v2\".hex");
        assert_eq!(t.get(&t.rows[1], "error"), b.error);
        assert_eq!(t.get(&t.rows[1], "result"), "fail");
        assert_eq!(t.get(&t.rows[0], "no_such_column"), "");
        assert_eq!(parse_csv(&row_csv(&t.rows[1]))[0], t.rows[1]);
        let _ = std::fs::remove_file(&p);
        // Blank lines and a BOM are skipped; a missing file is an error.
        assert_eq!(parse_csv("\u{feff}x,y\r\n\r\n1,2\r\n").len(), 2);
        assert!(read_log(&p).is_err());
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name("BENCH-PC"), "programming_log_BENCH-PC-dropflash.csv");
        assert_eq!(file_name("MASTERPC"), "programming_log_PC-MASTERPC-dropflash.csv");
        assert_eq!(file_name("my pc/1"), "programming_log_my_pc_1-dropflash.csv");
    }

    // Built with ST's arm-none-eabi-gcc 14.3 from src/testdata/t.c and t.ld;
    // the .hex and .srec are `objcopy -O ihex/srec` of it. `.data` runs at
    // 0x20000000 but is stored at 0x08000055, there's an alignment gap at
    // 0x30..0x40, and the first PT_LOAD also covers the ELF headers (at
    // 0x07ffff4c), which must not count as image.
    const TINY_ELF: &[u8] = include_bytes!("testdata/tiny.elf");
    const TINY_HEX: &str = include_str!("testdata/tiny.hex");
    const TINY_SREC: &str = include_str!("testdata/tiny.srec");

    #[test]
    fn elf_decodes_like_objcopy() {
        let elf = decode_elf(TINY_ELF).unwrap();
        assert_eq!(elf, decode_ihex(TINY_HEX).unwrap());
        assert_eq!(elf, decode_srec(TINY_SREC).unwrap());
        let starts: Vec<u64> = elf.iter().map(|r| r.0).collect();
        assert_eq!(starts, vec![0x0800_0000, 0x0800_0040]);
        // .data's initial values follow .rodata in flash.
        let tail = &elf[1].1;
        assert_eq!(&tail[tail.len() - 9..], &[0x44, 0x33, 0x22, 0x11, 1, 2, 3, 4, 5]);
        let sha = |name: &str, bytes: &[u8]| image_sha256(Path::new(name), bytes, 0).unwrap();
        assert_eq!(sha("a.elf", TINY_ELF), sha("a.hex", TINY_HEX.as_bytes()));
        assert_eq!(sha("a.axf", TINY_ELF), sha("a.s19", TINY_SREC.as_bytes()));

        // No section headers: fall back to PT_LOAD segments (which here also
        // pick up the headers, so only check that .data is still placed right).
        let mut no_sections = TINY_ELF.to_vec();
        no_sections[0x30] = 0;
        no_sections[0x31] = 0;
        let segs = decode_elf(&no_sections).unwrap();
        let last = segs.last().unwrap();
        assert_eq!(last.0 + last.1.len() as u64, 0x0800_005e);

        // Junk and truncated files don't decode, and don't panic.
        assert!(decode_elf(b"not an elf").is_none());
        for n in [4, 20, 52, 200, 400] {
            let _ = decode_elf(&TINY_ELF[..n]);
        }
    }

    #[test]
    fn ihex_and_srec_decode_the_same_image() {
        // Two data records at 0x08000000, the second written first and with
        // LF line endings; then the same data as one record with CRLF.
        let a = ":020000040800F2\n:02000200CCDD53\n:02000000AABB99\n:00000001FF\n";
        let b = ":020000040800F2\r\n:04000000AABBCCDDEE\r\n:00000001FF\r\n";
        let ra = decode_ihex(a).unwrap();
        assert_eq!(ra, vec![(0x0800_0000, vec![0xAA, 0xBB, 0xCC, 0xDD])]);
        assert_eq!(hash_runs(&ra), hash_runs(&decode_ihex(b).unwrap()));
        // The same 4 bytes as an S3 record.
        let s = "S00600004844521B\nS30908000000AABBCCDDE0\nS70508000000F2\n";
        assert_eq!(decode_srec(s).unwrap(), ra);
        // And as a .bin placed at 0x08000000.
        let bin = image_sha256(Path::new("x.bin"), &[0xAA, 0xBB, 0xCC, 0xDD], 0x0800_0000).unwrap();
        assert_eq!(bin, hash_runs(&ra));
        // A bad checksum is not an image.
        assert!(decode_ihex(":02000000AABB98\n").is_none());
    }

    #[test]
    fn uid() {
        assert_eq!(uid_address(0x469), Some(0x1FFF_7590));
        assert_eq!(uid_address(0x460), Some(0x1FFF_7590));
        assert_eq!(uid_address(0x999), None);
        // Format of 2.23.0's `-r32` output.
        let out = "Reading 32-bit memory content\n  Size          : 12 Bytes\n  Address:      : 0x1FFF7590\n\n0x1FFF7590 : 00200041 3233510A 35383931\n";
        assert_eq!(parse_uid(out, 0x1FFF_7590).as_deref(), Some("00200041-3233510A-35383931"));
        assert_eq!(parse_uid("0x1FFF7590 : 00200041\n", 0x1FFF_7590), None);
    }

    #[test]
    fn versions_and_errors() {
        assert_eq!(cube_version("      STM32CubeProgrammer v2.23.0                  ").as_deref(), Some("2.23.0"));
        assert_eq!(cube_version("STM32CubeProgrammer version: 2.23.0 ").as_deref(), Some("2.23.0"));
        let lines = vec!["ok".to_string(), "Error: failed to download  Sector[0]".to_string()];
        assert_eq!(
            error_text("FAIL: x.hex (exit code 1)\nmore", cli_error_line(&lines)),
            "FAIL: x.hex (exit code 1) more | Error: failed to download Sector[0]"
        );
        // Real 2.23.0 lines: an `Error:` line wins over an earlier mention, and
        // a bare `ST-LINK error (...)` is used when it is the only one (as in
        // logs whose error ends in `| ST-LINK error (DEV_CONNECT_ERR)`).
        let real = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = real(&["ST-LINK error (DEV_CONNECT_ERR)", "Error: Unable to get core ID"]);
        assert_eq!(cli_error_line(&a), Some("Error: Unable to get core ID"));
        let b = real(&["===== STLink Interface =====", "ST-LINK error (DEV_CONNECT_ERR)"]);
        assert_eq!(cli_error_line(&b), Some("ST-LINK error (DEV_CONNECT_ERR)"));
        assert_eq!(cli_error_line(&real(&["Download verified successfully"])), None);
    }
}
