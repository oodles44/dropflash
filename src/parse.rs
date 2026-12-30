//! Parsers for STM32_Programmer_CLI text output. They are lenient: unknown
//! lines are ignored, keys match without regard to case or padding, and a
//! missing field leaves its value unset rather than failing.
//!
//! The sample outputs in the tests are based on CubeProgrammer 2.x. If a
//! release changes its format, add the new output as a test and adjust here.

use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Probe {
    pub index: u32,
    pub serial: String,
    pub firmware: String,
    pub board: String,
}

impl Probe {
    pub fn label(&self) -> String {
        let board = if self.board.is_empty() || self.board == "--" {
            "ST-LINK".to_string()
        } else {
            self.board.clone()
        };
        format!("{board}  ·  SN {}  ·  FW {}", self.serial, self.firmware)
    }

    /// The CLI also lists probes it could not open, after printing
    /// `ST-LINK error (DEV_CONNECT_ERR)`. Such entries have an empty FW field
    /// and a Windows device-instance path (e.g. `9&1636EAC&0&2`) instead of a
    /// serial, so `sn=` cannot select them. Seen on 2.23.0 when another program
    /// had the probe open; it listed normally once that program let go.
    pub fn usable(&self) -> bool {
        !self.firmware.is_empty() && !self.serial.contains('&')
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceInfo {
    pub device_id: Option<u32>,
    pub name: String,
    pub revision: String,
    pub flash_size: Option<u64>,
    pub device_type: String,
    pub cpu: String,
    pub voltage: String,
    pub board: String,
}

impl DeviceInfo {
    pub fn summary(&self) -> String {
        let mut parts = vec![];
        if !self.name.is_empty() {
            parts.push(self.name.clone());
        }
        if let Some(id) = self.device_id {
            parts.push(format!("ID 0x{id:03X}"));
        }
        if let Some(sz) = self.flash_size {
            parts.push(format_size(sz));
        }
        if !self.cpu.is_empty() {
            parts.push(self.cpu.clone());
        }
        if !self.voltage.is_empty() {
            parts.push(self.voltage.clone());
        }
        parts.join("  ·  ")
    }

    /// Parts with TrustZone use a different RDP / product-state scheme.
    pub fn has_trustzone(&self) -> bool {
        let n = self.name.to_ascii_uppercase();
        ["STM32L5", "STM32U5", "STM32H5", "STM32U3", "STM32WBA", "STM32N6"]
            .iter()
            .any(|f| n.starts_with(f))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OptionByte {
    pub group: String,
    pub name: String,
    pub value: String,
    pub description: String,
}

/// Split `"  Key   : value"` into a normalized key and a trimmed value.
fn kv(line: &str) -> Option<(String, &str)> {
    let (k, v) = line.split_once(':')?;
    let key = k.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    Some((key, v.trim()))
}

pub fn parse_probes(out: &str) -> Vec<Probe> {
    let mut probes = Vec::new();
    let mut cur: Option<Probe> = None;
    for line in out.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("st-link probe") {
            if let Some(p) = cur.take() {
                probes.push(p);
            }
            let index = rest
                .trim_start()
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(probes.len() as u32);
            cur = Some(Probe { index, ..Default::default() });
            continue;
        }
        let Some(p) = cur.as_mut() else { continue };
        if let Some((k, v)) = kv(t) {
            match k.as_str() {
                "st-link sn" | "sn" => p.serial = v.to_string(),
                "st-link fw" | "fw" => p.firmware = v.to_string(),
                "board name" | "board" => p.board = v.to_string(),
                _ => {}
            }
        }
    }
    if let Some(p) = cur {
        probes.push(p);
    }
    probes.retain(|p| !p.serial.is_empty());
    probes
}

pub fn parse_device_info(out: &str) -> DeviceInfo {
    let mut d = DeviceInfo::default();
    for line in out.lines() {
        let Some((k, v)) = kv(line.trim()) else { continue };
        match k.as_str() {
            "device id" => d.device_id = parse_hex(v),
            "device name" => d.name = v.to_string(),
            "revision id" => d.revision = v.to_string(),
            // 2.23.0 says "NVM size"; older releases said "Flash size".
            "flash size" | "nvm size" => d.flash_size = parse_size(v),
            "device type" => d.device_type = v.to_string(),
            "device cpu" => d.cpu = v.to_string(),
            "voltage" => d.voltage = v.to_string(),
            "board" => d.board = v.to_string(),
            _ => {}
        }
    }
    d
}

/// Option bytes come as `NAME : 0xVALUE (description)` lines under headings
/// such as `Read Out Protection:`, after an `OPTION BYTES BANK: n` line. The
/// lines before it (the connect block, and `Bank`/`Address`/`Size` of the
/// upload) are skipped. If no such line exists, the whole output is scanned.
/// 2.23.0 appends notes to some names, as in
/// `nRST_SHDW (Present only on stm32g0x1 devices): 0x1 (...)`; the note is
/// dropped from the name, since the name is what `-ob` takes.
pub fn parse_option_bytes(out: &str) -> Vec<OptionByte> {
    let mut obs = Vec::new();
    let mut group = String::new();
    let start = out
        .lines()
        .position(|l| l.trim_start().to_ascii_uppercase().starts_with("OPTION BYTES BANK"))
        .unwrap_or(0);
    for line in out.lines().skip(start) {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        // A heading: text ending in ':' with nothing after it.
        if let Some(h) = t.strip_suffix(':')
            && !h.contains(':') {
                group = h.trim().to_string();
                continue;
            }
        let Some((name, rest)) = t.split_once(':') else { continue };
        let name = match name.find('(') {
            Some(i) if name.trim_end().ends_with(')') => &name[..i],
            _ => name,
        }
        .trim();
        let is_ident = !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let rest = rest.trim();
        if !is_ident || !rest.starts_with("0x") {
            continue;
        }
        let (value, desc) = match rest.find(char::is_whitespace) {
            Some(i) => (&rest[..i], rest[i..].trim()),
            None => (rest, ""),
        };
        let desc = desc.trim_start_matches('(').trim_end_matches(')').trim();
        obs.push(OptionByte {
            group: group.clone(),
            name: name.to_string(),
            value: value.to_string(),
            description: desc.to_string(),
        });
    }
    obs
}

/// A progress bar line ends in a percentage, e.g. `  ████████  57%`.
pub fn progress_percent(line: &str) -> Option<f32> {
    let t = line.trim_end();
    let num = t.strip_suffix('%')?;
    let digits: String = num.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 3 {
        return None;
    }
    let before = &num[..num.len() - digits.len()];
    // Lines with real text are log messages that merely end in a percentage.
    let has_words = before.chars().any(|c| c.is_ascii_alphabetic());
    if has_words {
        return None;
    }
    let v: f32 = digits.chars().rev().collect::<String>().parse().ok()?;
    Some((v / 100.0).clamp(0.0, 1.0))
}

/// True if any line looks like an error the CLI reported.
pub fn has_error(lines: &[String]) -> bool {
    lines.iter().any(|l| {
        let t = l.trim_start().to_ascii_lowercase();
        t.starts_with("error") || t.contains("failed to")
    })
}

/// The target voltage from a `Voltage     : 3.22V` line.
pub fn line_voltage(line: &str) -> Option<f32> {
    match kv(line.trim()) {
        Some((k, v)) if k == "voltage" => v.trim_end_matches(['V', 'v']).trim().parse().ok(),
        _ => None,
    }
}

/// The step a line shows a command entering, for the status box: the CLI
/// prints one line as each step of a flash starts. `None` for other lines.
pub fn line_phase(line: &str) -> Option<&'static str> {
    let l = line.trim().to_ascii_lowercase();
    if l.starts_with("mass erase") && !l.contains("success") || l.starts_with("erasing") {
        Some("Erasing")
    } else if l.starts_with("opening and parsing file") {
        Some("Reading the file")
    } else if l.starts_with("memory programming") || l.starts_with("download in progress") {
        Some("Programming")
    } else if l.starts_with("verifying") || l.starts_with("read progress") {
        Some("Verifying")
    } else if l.starts_with("mcu reset") || l.starts_with("software reset") || l.starts_with("hardware reset") {
        Some("Resetting")
    } else if l.starts_with("st-link sn") || l.starts_with("voltage") {
        Some("Connecting")
    } else {
        None
    }
}

/// What a connect says about the probe's target, for the probe list: the
/// device name, "no target (0 V)", or "no target". `None` if the output says
/// nothing either way (or the probe itself could not be opened).
pub fn target_summary(out: &str) -> Option<String> {
    let d = parse_device_info(out);
    if d.device_id.is_some() {
        let name = if d.name.is_empty() { format!("ID 0x{:03X}", d.device_id?) } else { d.name };
        return Some(if d.voltage.is_empty() { name } else { format!("{name} at {}", d.voltage) });
    }
    match failure_hint(out) {
        Some(h) if h.starts_with("target not powered") => Some("no target (0 V)".into()),
        Some(h) if h.starts_with("no target") || h.starts_with("target not responding") => {
            Some("no target responding".into())
        }
        _ => None,
    }
}

/// A short likely cause for a failed command, if the output shows one.
pub fn failure_hint(out: &str) -> Option<&'static str> {
    let volts = out.lines().find_map(line_voltage);
    if volts.is_some_and(|v| v < 0.5) {
        return Some("target not powered (0 V on the ST-LINK)");
    }
    let lower = out.to_ascii_lowercase();
    if lower.contains("failed to download") {
        return Some("download stopped part way, so the flash is only partly written: flash again");
    }
    if lower.contains("no stm32 target found") {
        return Some("no target found: check SWD wiring, power and connect mode");
    }
    if lower.contains("unable to get core id") {
        return Some(
            "target not responding on SWD: power-cycle it, or connect under reset (needs NRST wired)",
        );
    }
    None
}

pub fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim();
    let s = s.split_whitespace().next()?;
    let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    u32::from_str_radix(h, 16).ok()
}

/// Parse a user-entered number: `0x08000000`, `131072`, `128K`, `2M`.
pub fn parse_number(s: &str) -> Option<u64> {
    let s = s.trim().replace('_', "");
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).ok();
    }
    let upper = s.to_ascii_uppercase();
    let (num, mult) = if let Some(n) = upper.strip_suffix('K') {
        (n.to_string(), 1024)
    } else if let Some(n) = upper.strip_suffix('M') {
        (n.to_string(), 1024 * 1024)
    } else {
        (upper, 1)
    };
    num.trim().parse::<u64>().ok().map(|n| n * mult)
}

/// `128 KBytes`, `2 MBytes`, `512 Kbytes`, `1024 Bytes`.
pub fn parse_size(s: &str) -> Option<u64> {
    let mut it = s.split_whitespace();
    let n: f64 = it.next()?.parse().ok()?;
    let unit = it.next().unwrap_or("bytes").to_ascii_lowercase();
    let mult = if unit.starts_with('k') {
        1024.0
    } else if unit.starts_with('m') {
        1024.0 * 1024.0
    } else {
        1.0
    };
    Some((n * mult) as u64)
}

pub fn format_size(b: u64) -> String {
    if b >= 1024 * 1024 && b.is_multiple_of(1024 * 1024) {
        format!("{} MB", b / (1024 * 1024))
    } else if b >= 1024 && b.is_multiple_of(1024) {
        format!("{} KB", b / 1024)
    } else {
        format!("{b} B")
    }
}

// ---------------------------------------------------------------------------
// CubeProgrammer device database (best effort)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct MemRegion {
    pub name: String,
    pub address: u64,
    pub size: u64,
}

/// CubeProgrammer ships `Data_Base/STM32_Prog_DB_0xNNN.xml` per device ID.
/// If the file is missing or yields nothing, this returns an empty list and
/// the app falls back to the flash size reported on connect.
pub fn db_regions(install_root: &Path, device_id: u32) -> Vec<MemRegion> {
    let dir = install_root.join("Data_Base");
    let candidates = [
        format!("STM32_Prog_DB_0x{device_id:03X}.xml"),
        format!("STM32_Prog_DB_0x{device_id:03x}.xml"),
    ];
    for c in &candidates {
        if let Ok(xml) = std::fs::read_to_string(dir.join(c)) {
            return regions_from_xml(&xml);
        }
    }
    vec![]
}

/// Layout of the database files (checked against CubeProgrammer 2.23):
///
/// ```text
/// <Peripheral>
///   <Name>Embedded Flash</Name>
///   <Type>Storage</Type>             (option bytes are "Configuration")
///   <Configuration config="0,1,2,3">  (one per flash-size/bank variant)
///     <Parameters address="0x08000000" name="2 MBytes Dual Bank ..." size="0x200000"/>
///     <Bank name="Bank 1"><Field><Parameters ... name="sector0" .../></Field></Bank>
///   </Configuration>
/// </Peripheral>
/// ```
///
/// Only `Storage` peripherals are used, and only the first `<Parameters>` of
/// each `<Configuration>`, which describes the whole region. The later ones
/// describe sectors. Variants with the same address and size are merged.
pub fn regions_from_xml(xml: &str) -> Vec<MemRegion> {
    let xml = strip_comments(xml);
    let mut out: Vec<MemRegion> = Vec::new();
    for periph in elements(&xml, "Peripheral") {
        let is_storage = element_text(periph, "Type").is_some_and(|t| t.eq_ignore_ascii_case("storage"));
        if !is_storage {
            continue;
        }
        let pname = element_text(periph, "Name").unwrap_or("Memory").to_string();
        let mut found: Vec<(u64, u64, String)> = Vec::new();
        for conf in elements(periph, "Configuration") {
            let Some(tag) = start_tag(conf, "Parameters") else { continue };
            let (Some(address), Some(size)) = (
                attr(tag, "address").and_then(|a| parse_number(&a)),
                attr(tag, "size").and_then(|s| parse_number(&s)),
            ) else {
                continue;
            };
            if size == 0 || found.iter().any(|f| f.0 == address && f.1 == size) {
                continue;
            }
            let variant = attr(tag, "name").map(|n| n.trim().to_string()).unwrap_or_default();
            found.push((address, size, variant));
        }
        let several = found.len() > 1;
        for (address, size, variant) in found {
            let name = if several && !variant.is_empty() {
                format!("{pname}: {variant}")
            } else {
                pname.clone()
            };
            let r = MemRegion { name, address, size };
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

fn strip_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find("<!--") {
        out.push_str(&rest[..i]);
        match rest[i..].find("-->") {
            Some(e) => rest = &rest[i + e + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Position just past `<name` where the tag name ends exactly
/// (so `Peripheral` does not match `<Peripherals>`).
fn find_open(s: &str, name: &str, from: usize) -> Option<usize> {
    let pat = format!("<{name}");
    let mut at = from;
    while let Some(i) = s[at..].find(&pat) {
        let end = at + i + pat.len();
        match s[end..].chars().next() {
            Some(c) if c == '>' || c == '/' || c.is_whitespace() => return Some(at + i),
            _ => at = end,
        }
    }
    None
}

/// The contents of each `<name ...>...</name>` element. Same-name elements
/// are not nested in these files.
fn elements<'a>(s: &'a str, name: &str) -> Vec<&'a str> {
    let close = format!("</{name}>");
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = find_open(s, name, at) {
        let Some(gt) = s[start..].find('>') else { break };
        let body_start = start + gt + 1;
        if s[..body_start].ends_with("/>") {
            at = body_start;
            continue;
        }
        let Some(len) = s[body_start..].find(&close) else { break };
        out.push(&s[body_start..body_start + len]);
        at = body_start + len + close.len();
    }
    out
}

/// The trimmed text of the first `<name>text</name>` element.
fn element_text<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    elements(s, name).into_iter().next().map(str::trim)
}

/// The attribute part of the first `<name .../>` tag.
fn start_tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let start = find_open(s, name, 0)? + name.len() + 1;
    let end = s[start..].find('>')?;
    Some(&s[start..start + end])
}

fn attr(tag: &str, key: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(key) {
        let start = from + i;
        let prev_ok = start == 0 || lower.as_bytes()[start - 1].is_ascii_whitespace();
        let after = lower[start + key.len()..].trim_start();
        if prev_ok && after.starts_with('=') {
            let rest = tag[tag.len() - after.len() + 1..].trim_start();
            let q = rest.chars().next()?;
            if q == '"' || q == '\'' {
                let inner = &rest[1..];
                return inner.find(q).map(|e| inner[..e].to_string());
            }
        }
        from = start + key.len();
    }
    None
}

/// UTC date and time now: (year, month, day, hour, minute, second).
fn utc_now() -> (i64, i64, i64, i64, i64, i64) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    utc_parts(secs)
}

fn utc_parts(secs: i64) -> (i64, i64, i64, i64, i64, i64) {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// `YYYYMMDD-HHMMSS` in UTC, for default file names.
pub fn timestamp() -> String {
    let (y, m, d, hh, mm, ss) = utc_now();
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

/// ISO 8601 in UTC to the second with offset, e.g. `2026-12-22T21:24:09+00:00`
/// (the programming log's `timestamp_utc`).
pub fn iso_utc_now() -> String {
    iso_utc(utc_now())
}

fn iso_utc((y, m, d, hh, mm, ss): (i64, i64, i64, i64, i64, i64)) -> String {
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}+00:00")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBES: &str = r#"
      -------------------------------------------------------------------
                        STM32CubeProgrammer v2.17.0
      -------------------------------------------------------------------

===== STLink Interface =====

-------- Connected ST-LINK Probes List --------

ST-Link Probe 0 :
   ST-LINK SN  : 066DFF555654725187131726
   ST-LINK FW  : V2J45M31
   Access Port Number  : 2
   Board Name  : NUCLEO-G474RE
ST-Link Probe 1 :
   ST-LINK SN  : 003A00283132511738363431
   ST-LINK FW  : V3J15M7
   Access Port Number  : 1
   Board Name  : --
-----------------------------------------------
"#;

    const CONNECT: &str = r#"
ST-LINK SN  : 066DFF555654725187131726
ST-LINK FW  : V3J15M7
Board       : NUCLEO-H743ZI
Voltage     : 3.27V
SWD freq    : 8000 KHz
Connect mode: Under Reset
Reset mode  : Hardware reset
Device ID   : 0x450
Revision ID : Rev V
Device name : STM32H7xx
Flash size  : 2 MBytes
Device type : MCU
Device CPU  : Cortex-M7
BL Version  : 0x90
"#;

    const OB: &str = r#"
OPTION BYTES BANK: 0

   Read Out Protection:

     RDP          : 0xAA (Level 0, no protection)

   BOR Level:

     BOR_LEV      : 0x0 (BOR Level 1, reset level threshold is around 1.7 V)

   User Configuration:

     nRST_STOP    : 0x1 (No reset generated when entering Stop mode)
     IWDG_SW      : 0x1
"#;

    #[test]
    fn probes() {
        let p = parse_probes(PROBES);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].serial, "066DFF555654725187131726");
        assert_eq!(p[0].board, "NUCLEO-G474RE");
        assert_eq!(p[1].index, 1);
        assert_eq!(p[1].firmware, "V3J15M7");
        assert!(p[1].label().starts_with("ST-LINK"));
    }

    #[test]
    fn no_probes() {
        assert!(parse_probes("No ST-Link detected!\n").is_empty());
    }

    #[test]
    fn device() {
        let d = parse_device_info(CONNECT);
        assert_eq!(d.device_id, Some(0x450));
        assert_eq!(d.name, "STM32H7xx");
        assert_eq!(d.flash_size, Some(2 * 1024 * 1024));
        assert_eq!(d.cpu, "Cortex-M7");
        assert!(!d.has_trustzone());
    }

    #[test]
    fn option_bytes() {
        let o = parse_option_bytes(OB);
        assert_eq!(o.len(), 4);
        assert_eq!(o[0].name, "RDP");
        assert_eq!(o[0].value, "0xAA");
        assert_eq!(o[0].group, "Read Out Protection");
        assert_eq!(o[0].description, "Level 0, no protection");
        assert_eq!(o[3].name, "IWDG_SW");
        assert_eq!(o[3].description, "");
    }

    #[test]
    fn progress() {
        assert_eq!(progress_percent("  ████████████  57%"), Some(0.57));
        assert_eq!(progress_percent("100%"), Some(1.0));
        assert_eq!(progress_percent("Erasing memory corresponding to 50%"), None);
        assert_eq!(progress_percent("Done"), None);
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_number("0x08000000"), Some(0x0800_0000));
        assert_eq!(parse_number("128K"), Some(131_072));
        assert_eq!(parse_number("2M"), Some(2 * 1024 * 1024));
        assert_eq!(parse_number("4096"), Some(4096));
        assert_eq!(parse_size("512 Kbytes"), Some(512 * 1024));
    }

    /// Real output, CubeProgrammer 2.23.0, Windows 11: one ST-LINK the CLI
    /// could not open (probe 0), and one working ST-LINK/V2.
    const PROBES_2_23_UNOPENABLE: &str = r#"      -------------------------------------------------------------------
                       STM32CubeProgrammer v2.23.0
      -------------------------------------------------------------------

===== STLink Interface =====
ST-LINK error (DEV_CONNECT_ERR)

-------- Connected ST-LINK Probes List --------

ST-Link Probe 0 :
   ST-LINK SN  : 9&1636EAC&0&2
   ST-LINK FW  :
   Access Port Number  : 0
   Board Name  :

ST-Link Probe 1 :
   ST-LINK SN  : 56FF6F067189545523332587
   ST-LINK FW  : V2J48S7
   Access Port Number  : 0
   Board Name  :
-----------------------------------------------
"#;

    #[test]
    fn probes_2_23_with_unopenable() {
        let p = parse_probes(PROBES_2_23_UNOPENABLE);
        assert_eq!(p.len(), 2);
        assert!(!p[0].usable());
        assert_eq!(p[1].index, 1);
        assert_eq!(p[1].serial, "56FF6F067189545523332587");
        assert_eq!(p[1].firmware, "V2J48S7");
        assert!(p[1].usable());
        assert!(p[1].label().starts_with("ST-LINK"));
    }

    /// Real output, 2.23.0: the same two ST-LINK/V2s once neither was busy.
    /// Probe 0 is the one listed as `9&1636EAC&0&2` above while another
    /// program had it open.
    const PROBES_2_23_TWO: &str = r#"      -------------------------------------------------------------------
                       STM32CubeProgrammer v2.23.0                  
      -------------------------------------------------------------------

===== STLink Interface =====

-------- Connected ST-LINK Probes List --------

ST-Link Probe 0 :
   ST-LINK SN  : 56FF6C067189545526462587
   ST-LINK FW  : V2J48S7
   Access Port Number  : 0
   Board Name  : 

ST-Link Probe 1 :
   ST-LINK SN  : 56FF6F067189545523332587
   ST-LINK FW  : V2J48S7
   Access Port Number  : 0
   Board Name  : 
-----------------------------------------------
"#;

    #[test]
    fn probes_2_23_two() {
        let p = parse_probes(PROBES_2_23_TWO);
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(Probe::usable));
        assert_eq!(p[0].serial, "56FF6C067189545526462587");
        assert_eq!(p[1].serial, "56FF6F067189545523332587");
        assert_eq!(p[0].board, "");
    }

    /// Real output, 2.23.0: `-l st-link-only` (no target connect, so the
    /// access port is "-").
    const PROBES_2_23_ONLY: &str = r#"===== STLink Interface =====

-------- Connected ST-LINK Probes List --------

ST-Link Probe 0 :
   ST-LINK SN  : 56FF6C067189545526462587
   ST-LINK FW  : V2J48S7
   Access Port Number  : -
   Board Name  : 

ST-Link Probe 1 :
   ST-LINK SN  : 56FF6F067189545523332587
   ST-LINK FW  : V2J48S7
   Access Port Number  : -
   Board Name  : 
-----------------------------------------------
"#;

    /// Real output, 2.23.0, for a list option it doesn't know: it lists every
    /// interface. (COM port details trimmed to one.)
    const PROBES_2_23_ALL: &str = r#"=====  DFU Interface   =====

No STM32 device in DFU mode connected

===== J-Link Interface =====
No J-Link/flasher probe detected.
===== STLink Interface =====

-------- Connected ST-LINK Probes List --------

ST-Link Probe 0 :
   ST-LINK SN  : 56FF6C067189545526462587
   ST-LINK FW  : V2J48S7
   Access Port Number  : 0
   Board Name  : 

ST-Link Probe 1 :
   ST-LINK SN  : 56FF6F067189545523332587
   ST-LINK FW  : V2J48S7
   Access Port Number  : 1
   Board Name  : 
-----------------------------------------------

=====  UART Interface  =====

Total number of serial ports available: 1

Port: COM19
Location: \\.\COM19
Description: STM32 Virtual ComPort
Manufacturer: STMicroelectronics
"#;

    #[test]
    fn probes_2_23_list_variants() {
        for out in [PROBES_2_23_ONLY, PROBES_2_23_ALL] {
            let p = parse_probes(out);
            assert_eq!(p.len(), 2);
            assert_eq!(p[0].serial, "56FF6C067189545526462587");
            assert_eq!(p[1].serial, "56FF6F067189545523332587");
            assert!(p.iter().all(|x| x.usable() && x.board.is_empty()));
        }
    }

    /// Trimmed from the real `Data_Base/STM32_Prog_DB_0x01E.xml` (2.23.0).
    const DB_WB07: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Root><Device><DeviceID>0x01E</DeviceID><Type>MCU</Type><Name>STM32WB07_06</Name>
<Configurations><Interface name="JTAG_SWD"/></Configurations>
<Peripherals>
	<Peripheral>
		<Name>Embedded SRAM</Name>
		<Type>Storage</Type>
		<Configuration>
			<Parameters address="0x20000000" name="SRAM" size="0x4000"/>
			<Bank name="Bank 1"><Field>
				<Parameters address="0x20000000" name="SRAM" occurrence="0x1" size="0x4000"/>
			</Field></Bank>
		</Configuration>
	</Peripheral>
	<Peripheral>
		<Name>Embedded Flash</Name>
		<Type>Storage</Type>
		<FlashSize address="0x40001014" default="0x40000"/>
		<!-- <BootloaderVersion: Not applicable -->
		<Configuration>
			<Parameters address="0x10040000" name=" 256 Kbytes Embedded Flash" size="0x40000"/>
			<Bank name="Bank 0"><Field>
				<Parameters address="0x10040000" name="sector0" occurrence="0x80" size="0x800"/>
			</Field></Bank>
		</Configuration>
	</Peripheral>
	<Peripheral>
		<Name>Option Bytes</Name>
		<Type>Configuration</Type>
		<Bank interface="JTAG_SWD">
			<Parameters address="0xF9F9F9F9" name="Bank 0" size="0x4"/>
			<Category><Name>Read Out Protection</Name><Field>
				<Parameters address="0xF9F9F9F9" name="DeviceID" size="0x4"/>
			</Field></Category>
		</Bank>
	</Peripheral>
</Peripherals></Device></Root>"#;

    /// Trimmed from the real `STM32_Prog_DB_0x450.xml` (H7, 2.23.0): two
    /// size variants of the same flash.
    const DB_H7: &str = r#"<Peripherals>
	<Peripheral>
		<Name>Embedded Flash</Name>
		<Type>Storage</Type>
		<Configuration config="0,1,2,3">
			<Parameters address="0x08000000" name="2 MBytes Dual Bank Embedded Flash" size="0x200000"/>
			<Bank name="Bank 1"><Field><Parameters address="0x08000000" name="sector0" occurrence="0x8" size="0x20000"/></Field></Bank>
			<Bank name="Bank 2"><Field><Parameters address="0x08100000" name="sector8" occurrence="0x8" size="0x20000"/></Field></Bank>
		</Configuration>
		<Configuration config="4,5,6,7">
			<Parameters address="0x08000000" name="RomLess 128 KB Embedded Flash" size="0x20000"/>
		</Configuration>
	</Peripheral>
</Peripherals>"#;

    #[test]
    fn xml_regions_wb07() {
        let r = regions_from_xml(DB_WB07);
        assert_eq!(
            r,
            vec![
                MemRegion { name: "Embedded SRAM".into(), address: 0x2000_0000, size: 0x4000 },
                MemRegion { name: "Embedded Flash".into(), address: 0x1004_0000, size: 0x40000 },
            ]
        );
    }

    #[test]
    fn xml_regions_variants() {
        let r = regions_from_xml(DB_H7);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "Embedded Flash: 2 MBytes Dual Bank Embedded Flash");
        assert_eq!(r[0].size, 0x20_0000);
        assert_eq!(r[1].name, "Embedded Flash: RomLess 128 KB Embedded Flash");
    }

    #[test]
    fn xml_regions_garbage() {
        assert!(regions_from_xml("").is_empty());
        assert!(regions_from_xml("<Peripheral><Type>Storage").is_empty());
        assert!(regions_from_xml("not xml <!-- unterminated").is_empty());
    }

    /// Runs over every file of an installed CubeProgrammer:
    /// `cargo test -- --ignored installed_db --nocapture`
    #[test]
    #[ignore]
    fn installed_db() {
        let dir = Path::new(r"C:\Program Files\STMicroelectronics\STM32Cube\STM32CubeProgrammer\Data_Base");
        let mut files = 0;
        for e in std::fs::read_dir(dir).expect("Data_Base not found") {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "xml") {
                let xml = std::fs::read_to_string(&p).unwrap();
                let r = regions_from_xml(&xml);
                println!("{}: {:?}", p.file_name().unwrap().to_string_lossy(), r.iter().map(|m| format!("{} @0x{:X} {}", m.name, m.address, format_size(m.size))).collect::<Vec<_>>());
                files += 1;
            }
        }
        assert!(files > 0);
    }

    /// Real output, 2.23.0: `-c port=SWD sn=...` with no target attached.
    const CONNECT_2_23_NO_TARGET: &str = r#"      -------------------------------------------------------------------
                       STM32CubeProgrammer v2.23.0
      -------------------------------------------------------------------

ST-LINK SN  : 56FF6F067189545523332587
ST-LINK FW  : V2J48S7
Board       : --
Voltage     : 0.00V
Error: Unable to get core ID
Error: No STM32 target found! If your product embeds Debug Authentication, please perform a discovery using Debug Authentication
"#;

    #[test]
    fn connect_2_23_no_target() {
        let lines: Vec<String> = CONNECT_2_23_NO_TARGET.lines().map(String::from).collect();
        assert!(has_error(&lines));
        let d = parse_device_info(CONNECT_2_23_NO_TARGET);
        assert_eq!(d.device_id, None);
        assert_eq!(d.voltage, "0.00V");
        assert_eq!(failure_hint(CONNECT_2_23_NO_TARGET), Some("target not powered (0 V on the ST-LINK)"));
        let powered = CONNECT_2_23_NO_TARGET.replace("0.00V", "3.27V");
        assert!(failure_hint(&powered).unwrap().starts_with("no target found"));
        assert_eq!(failure_hint(CONNECT), None);
    }

    /// Real output, 2.23.0: `-c port=SWD sn=... ` on an STM32G071 (NUCLEO-less
    /// board, ST-LINK/V2).
    const CONNECT_2_23_G0: &str = r#"      -------------------------------------------------------------------
                       STM32CubeProgrammer v2.23.0                  
      -------------------------------------------------------------------

ST-LINK SN  : 56FF6C067189545526462587
ST-LINK FW  : V2J48S7
Board       : --
Voltage     : 3.22V
SWD freq    : 4000 KHz
Connect mode: Normal
Reset mode  : Software reset
Device ID   : 0x460
Revision ID : Rev Y
Device name : STM32G07x/STM32G08x
NVM size    : 128 KBytes
Device type : MCU
Device CPU  : Cortex-M0+
BL Version  : 0xB4
Debug in Low Power mode enabled
"#;

    #[test]
    fn connect_2_23_g0() {
        let lines: Vec<String> = CONNECT_2_23_G0.lines().map(String::from).collect();
        assert!(!has_error(&lines));
        let d = parse_device_info(CONNECT_2_23_G0);
        assert_eq!(d.device_id, Some(0x460));
        assert_eq!(d.name, "STM32G07x/STM32G08x");
        assert_eq!(d.revision, "Rev Y");
        assert_eq!(d.flash_size, Some(128 * 1024));
        assert_eq!(d.cpu, "Cortex-M0+");
        assert_eq!(d.voltage, "3.22V");
        assert_eq!(failure_hint(CONNECT_2_23_G0), None);
    }

    /// Real output, 2.23.0: `-ob displ` on the same G071, after the connect
    /// block above. The progress bar lines are left out (the reader turns them
    /// into progress events).
    const OB_2_23_G0: &str = r#"
UPLOADING OPTION BYTES DATA ...

  Bank          : 0x00
  Address       : 0x40022020 
  Size          : 112 Bytes


OPTION BYTES BANK: 0

   Read Out Protection:

     RDP          : 0xAA (Level 0, no protection) 

   BOR Level (Present only on stm32g0x1 devices):

     BOR_EN       : 0x0 (Configurable brown out reset disabled, power-on reset defined by POR/PDR levels) 
     BORR_LEV     : 0x3 (BOR rising level 4 with threshold around 2.9 V) 
     BORF_LEV     : 0x3 (BOR falling level 4 with threshold around 2.8 V) 

   User Configuration:

     nRST_STOP    : 0x1 (No reset generated when entering Stop mode) 
     nRST_STDBY   : 0x1 (No reset generated when entering Standby mode) 
     nRST_SHDW (Present only on stm32g0x1 devices): 0x1 (No reset generated when entering the Shutdown mode) 
     IWDG_SW      : 0x1 (Software independent watchdog) 
     IWDG_STOP    : 0x1 (IWDG counter active in stop mode) 
     IWDG_STDBY   : 0x1 (IWDG counter active in standby mode) 
     WWDG_SW      : 0x1 (Software window watchdog) 
     RAM_PARITY_CHECK: 0x1 (SRAM parity check disable) 
     nBOOT_SEL    : 0x1 (BOOT0 signal is defined by nBOOT0 option bit) 
     nBOOT1       : 0x1 (Boot from Flash if BOOT0 = 0, otherwise system memory) 
     nBOOT0       : 0x1 (nBOOT0=1) 
     NRST_MODE (Present only on stm32g0x1 devices): 0x3 (Bidirectional reset: NRST pin configured in reset input/output mode (legacy mode)) 
     IRHEN (Present only on stm32g0x1 devices): 0x1 (Internal resets drives NRST pin low until it is seen as low level) 

   PCROP Protection (Present only on stm32g0x1 devices):

     PCROP1A_STRT : 0xFF  (0x801FE00) 
     PCROP1A_END  : 0x0  (0x8000200) 
     PCROP_RDP    : 0x0 (PCROP zone is kept when RDP is decreased) 
     PCROP1B_STRT : 0xFF  (0x801FE00) 
     PCROP1B_END  : 0x0  (0x8000200) 

   Write Protection:

     WRP1A_STRT   : 0x3F  (0x801F800) 
     WRP1A_END    : 0x0  (0x8000000) 
     WRP1B_STRT   : 0x3F  (0x801F800) 
     WRP1B_END    : 0x0  (0x8000000) 

   FLASH security (Present only on stm32g0x1 devices):

     BOOT_LOCK    : 0x0 (Boot based on the pad/option bit configuration) 
     SEC_SIZE     : 0x0  (0x8000000) 
"#;

    #[test]
    fn option_bytes_2_23_g0() {
        let full = format!("{CONNECT_2_23_G0}{OB_2_23_G0}");
        let o = parse_option_bytes(&full);
        let names: Vec<&str> = o.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(o.len(), 28, "{names:?}");
        assert!(!names.contains(&"Bank") && !names.contains(&"Address"));
        assert_eq!(o[0].name, "RDP");
        assert_eq!(o[0].value, "0xAA");
        assert_eq!(o[0].description, "Level 0, no protection");
        let shdw = o.iter().find(|b| b.name == "nRST_SHDW").unwrap();
        assert_eq!(shdw.value, "0x1");
        assert_eq!(shdw.group, "User Configuration");
        let nrst = o.iter().find(|b| b.name == "NRST_MODE").unwrap();
        assert_eq!(nrst.value, "0x3");
        assert!(o.iter().any(|b| b.name == "RAM_PARITY_CHECK" && b.value == "0x1"));
        let wrp = o.iter().find(|b| b.name == "WRP1A_STRT").unwrap();
        assert_eq!((wrp.value.as_str(), wrp.description.as_str()), ("0x3F", "0x801F800"));
        assert_eq!(o.last().unwrap().name, "SEC_SIZE");
    }

    /// Real output, 2.23.0: flashing a 128 KB hex to the G071 at 4 MHz SWD
    /// stopped at 43% (cause not known). Bars are CP437 blocks in the raw
    /// output; here they are '#'. Note "21%" and the next bar share a redraw.
    const FLASH_2_23_FAIL_MIDWAY: &str = r#"Mass erase ... 

Mass erase successfully achieved


Opening and parsing file: test.hex


Memory Programming ...
  File          : test.hex
  Size          : 128.00 KB 
  Address       : 0x08000000


Erasing memory corresponding to segment 0:
Download in Progress:

Error: failed to download  Sector[0]
Error: failed to download the File
"#;

    /// Real output, 2.23.0: every connect mode after that failed flash.
    const CONNECT_2_23_CMD_ERR: &str = r#"ST-LINK SN  : 56FF6C067189545526462587
ST-LINK FW  : V2J48S7
Board       : --
Voltage     : 3.21V
Error: Unable to get core ID
Error: ST-LINK error (DEV_TARGET_CMD_ERR)
"#;

    #[test]
    fn flash_2_23_failures() {
        let lines: Vec<String> = FLASH_2_23_FAIL_MIDWAY.lines().map(String::from).collect();
        assert!(has_error(&lines));
        assert!(failure_hint(FLASH_2_23_FAIL_MIDWAY).unwrap().contains("partly written"));
        assert_eq!(progress_percent("##### 21%##### 43%"), Some(0.43));
        // "Mass erase successfully achieved" and "Erasing memory ..." are not errors.
        assert!(!has_error(&lines[..lines.len() - 2]));

        let lines: Vec<String> = CONNECT_2_23_CMD_ERR.lines().map(String::from).collect();
        assert!(has_error(&lines));
        assert!(failure_hint(CONNECT_2_23_CMD_ERR).unwrap().starts_with("target not responding"));
    }

    /// Real output, 2.23.0: a successful `-e all -d x.hex -v -rst` on an
    /// STM32G474 (0x469), after the connect block. There are two progress
    /// phases (download, then verify), each a CP437 bar redrawn with '\r';
    /// here the bars are '#' and the reader has already removed them.
    const FLASH_2_23_OK: &str = r#"Mass erase ... 

Mass erase successfully achieved


Opening and parsing file: firmware.hex


Memory Programming ...
  File          : firmware.hex
  Size          : 73.69 KB 
  Address       : 0x08000000


Erasing memory corresponding to segment 0:
Erasing internal memory sector 0
Erasing memory corresponding to segment 1:
Erasing internal memory sectors [0 18]
Download in Progress:

File download complete
Time elapsed during download operation: 00:00:01.801



Verifying...


Read progress:

Time elapsed during verifying operation: 00:00:00.513


Download verified successfully



MCU Reset

Software reset is performed
"#;

    #[test]
    fn flash_2_23_ok() {
        let lines: Vec<String> = FLASH_2_23_OK.lines().map(String::from).collect();
        assert!(!has_error(&lines));
        assert_eq!(failure_hint(FLASH_2_23_OK), None);
        assert!(lines.iter().all(|l| progress_percent(l).is_none()));
    }

    #[test]
    fn phases_of_a_2_23_flash() {
        let full = format!("{CONNECT_2_23_G0}\n{FLASH_2_23_OK}");
        let mut seen: Vec<&str> = full.lines().filter_map(line_phase).collect();
        seen.dedup();
        assert_eq!(
            seen,
            ["Connecting", "Erasing", "Reading the file", "Programming", "Erasing", "Programming", "Verifying", "Resetting"]
        );
        assert_eq!(line_phase("Mass erase successfully achieved"), None);
    }

    #[test]
    fn voltage_lines() {
        assert_eq!(line_voltage("Voltage     : 0.00V"), Some(0.0));
        assert_eq!(line_voltage("Voltage     : 3.19V"), Some(3.19));
        assert_eq!(line_voltage("ST-LINK FW  : V2J48S7"), None);
    }

    #[test]
    fn target_summaries() {
        assert_eq!(target_summary(CONNECT_2_23_G0).as_deref(), Some("STM32G07x/STM32G08x at 3.22V"));
        assert_eq!(target_summary(CONNECT_2_23_NO_TARGET).as_deref(), Some("no target (0 V)"));
        assert_eq!(target_summary(CONNECT_2_23_CMD_ERR).as_deref(), Some("no target responding"));
        assert_eq!(target_summary(PROBES_2_23_TWO), None);
    }

    #[test]
    fn failed_steps_from_real_output() {
        use crate::proglog::failed_step;
        assert_eq!(failed_step(CONNECT_2_23_NO_TARGET), "connect");
        assert_eq!(failed_step(CONNECT_2_23_CMD_ERR), "connect");
        let midway = format!("{CONNECT_2_23_G0}{FLASH_2_23_FAIL_MIDWAY}");
        assert_eq!(failed_step(&midway), "flash_app");
        // Cut short (Cancel) during the mass erase.
        let erasing = format!("{CONNECT_2_23_G0}\nMass erase ... \n");
        assert_eq!(failed_step(&erasing), "erase");
        // Cut short during verify.
        let ok = format!("{CONNECT_2_23_G0}{FLASH_2_23_OK}");
        let i = ok.find("Download verified").unwrap();
        assert_eq!(failed_step(&ok[..i]), "verify");
        // A failure after everything else passed is the reset.
        assert_eq!(failed_step(&ok), "reset");
    }

    #[test]
    fn iso_time() {
        // 2026-12-22T21:24:09Z, the spec's example row.
        assert_eq!(iso_utc(utc_parts(1_797_974_649)), "2026-12-22T21:24:09+00:00");
        assert_eq!(iso_utc_now().len(), 25);
    }

    #[test]
    fn errors() {
        assert!(has_error(&["Error: No STM32 target found!".into()]));
        assert!(!has_error(&["Download verified successfully".into()]));
    }
}
