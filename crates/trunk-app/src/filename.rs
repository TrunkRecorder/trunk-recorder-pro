//! Where a call's files go: Trunk Recorder's `filenameFormat`. The format is
//! a path under the recordings folder made of `{token}`s, with `/` making
//! folders; `-call_<call number>` is added to the name, as Trunk Recorder does.
//!
//! Tokens: `{talkgroup}`, `{talkgroup_ota}` (a conventional digital call's
//! talkgroup as the air named it; empty for others), `{talkgroup_tag}` (the tag, "Fire Dispatch"),
//! `{talkgroup_alpha_tag}`, `{talkgroup_description}`, `{talkgroup_group}`,
//! `{talkgroup_display}`, `{short_name}`, `{freq}` (Hz), `{freq_mhz}`,
//! `{call_num}`, `{tdma_slot}` (empty when it has none), `{sys_num}`,
//! `{epoch}`, `{source_num}`, `{recorder_num}`, `{audio_type}`,
//! `{emergency}`, `{encrypted}`, `{priority}`, `{signal}`, `{noise}` (dBFS,
//! whole dB cut toward zero as Trunk Recorder does; 0 when unmeasured),
//! `{nac}` (P25's, three hex digits; empty for others), `{color_code}`, `{ran}`,
//! `{system_type}` (`p25`, `smartnet`, `dmr`, `nxdn`, `edacs`, `ltr`, `conventional`),
//! `{voice_mode}` (`p25`, `p25_phase2`, `dmr`, `nxdn48`, `nxdn96`, `provoice`, `fm`, `am`); and the start time, `{time:FORMAT}` in local time or
//! `{ztime:FORMAT}` in UTC, FORMAT being strftime's (`%Y %m %d %H %M %S`,
//! `%f` for milliseconds, `%-m` for no padding, …) or `iso` / `iso_ms`. Text from the talkgroup
//! file has `\ / : * ? " < > |` and spaces made `_`.

use serde_json::Value;

/// The default layout: `<short name>/<year>/<month>/<day>/<base name>`, local time.
pub fn default_path(short_name: &str, base_name: &str, start_s: i64, utc_offset_s: i32) -> String {
    let (y, m, d) = civil(start_s + utc_offset_s as i64).0;
    format!("{short_name}/{y}/{m}/{d}/{base_name}")
}

/// The folder `format` puts a day's calls in, relative to the recordings
/// folder, for a call of system `short_name` (and site `site`, "" for none)
/// that started at `start_s`: the format's leading folders, while they're
/// made only of text, `{short_name}`, `{site}` and dates. None when no folder
/// of the format names the day, or one above the day names something else
/// (a talkgroup, the hour): the day's calls then aren't in one folder.
pub fn day_folder(format: &str, short_name: &str, site: &str, start_s: i64, utc_offset_s: i32) -> Option<String> {
    let record = serde_json::json!({ "short_name": short_name, "site": site, "start_time": start_s });
    let mut out = String::new();
    // (Where the last date token naming the day ended, in `out`.)
    let mut day_end = None;
    let mut rest = format.trim();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}')?;
        let t = &rest[open + 1..open + close];
        let time = t.strip_prefix("time:").or_else(|| t.strip_prefix("ztime:"));
        let kept = match time {
            Some(f) => date_only(f),
            None => matches!(t, "short_name" | "site"),
        };
        if !kept {
            rest = "";
            break;
        }
        out.push_str(&token(t, &record, 0, utc_offset_s));
        if time.is_some_and(names_the_day) {
            day_end = Some(out.len());
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    // (The folders only: what follows the last `/` names the file.)
    let cut = out.rfind(['/', '\\'])?;
    if day_end? > cut {
        return None;
    }
    let path: Vec<&str> = out[..cut].split(['/', '\\']).map(str::trim).filter(|p| !p.is_empty() && *p != "." && *p != "..").collect();
    (!path.is_empty()).then(|| path.join("/"))
}

/// The folder every call of `format` goes in, relative to the recordings
/// folder: its leading folders made only of text (`p25/` of
/// `p25/{short_name}/…`). "" for the recordings folder itself: the default
/// layout (`""`), and any format that names a folder by a token first.
pub fn fixed_folder(format: &str) -> String {
    let format = format.trim();
    let text = &format[..format.find('{').unwrap_or(format.len())];
    let Some(cut) = text.rfind(['/', '\\']) else {
        return String::new();
    };
    let path: Vec<&str> = text[..cut].split(['/', '\\']).map(str::trim).filter(|p| !p.is_empty() && *p != "." && *p != "..").collect();
    path.join("/")
}

/// Whether strftime format `f` gives a date and nothing finer.
fn date_only(f: &str) -> bool {
    if matches!(f, "iso" | "iso_ms") {
        return false;
    }
    let mut chars = f.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            let mut n = chars.next();
            if n == Some('-') {
                n = chars.next();
            }
            if matches!(n, Some('H' | 'I' | 'p' | 'M' | 'S' | 'f' | 'T' | 's')) {
                return false;
            }
        }
    }
    true
}

/// Whether strftime format `f` names the day of the month or year.
fn names_the_day(f: &str) -> bool {
    ["%d", "%-d", "%e", "%-e", "%j", "%-j", "%F"].iter().any(|d| f.contains(d))
}

/// The path for a call (`record`: its JSON) by `format`, relative to the
/// recordings folder and without an extension; `sys_num` is its system's
/// number, `utc_offset_s` local time's offset at its start.
pub fn render(format: &str, record: &Value, sys_num: u16, utc_offset_s: i32) -> String {
    let mut out = String::new();
    let mut rest = format.trim();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        out.push_str(&token(&rest[open + 1..open + close], record, sys_num, utc_offset_s));
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    // Folders: none empty, none climbing out of the recordings folder.
    let path: Vec<&str> = out.split(['/', '\\']).map(str::trim).filter(|p| !p.is_empty() && *p != "." && *p != "..").collect();
    numbered(&if path.is_empty() { "call".to_string() } else { path.join("/") }, record["call_num"].as_u64().unwrap_or(0))
}

/// `path` with the call's number added (`-call_<num>`), as Trunk Recorder
/// does to a format's: two calls of one talkgroup and channel begun in the
/// same second (a call per transmission) are named apart.
pub fn numbered(path: &str, call_num: u64) -> String {
    format!("{path}-call_{call_num}")
}

/// Why a format can't be used (every problem, in a sentence each), or None.
pub fn problem(format: &str) -> Option<String> {
    let problems = parse(format).1;
    (!problems.is_empty()).then(|| problems.join(" "))
}

/// A format's pieces: tokens, start times, folder separators and plain text. Setup's
/// editor shows a format as these (`web/src/filenameFormat.ts`, through `trunk-web`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Piece {
    Token { name: String },
    /// `{time:FMT}` (local) or `{ztime:FMT}` (UTC).
    Time { utc: bool, fmt: String },
    /// A folder: `/` or `\`.
    Sep,
    Text { text: String },
}

/// strftime letters [`strftime`] knows; `-` after the % drops the padding (`%-m`).
const TIME_CODES: &str = "YymdeHIpMSfjaAbhBFTszZ%";

/// What a file or folder name can't hold on Windows (macOS and Linux take most, but a recordings folder gets
/// copied around): these and control characters.
const BAD_CHARS: &[char] = &[':', '*', '?', '"', '<', '>', '|'];

/// The format as pieces, and what's wrong with it (empty: it's fine), each said once.
pub fn parse(format: &str) -> (Vec<Piece>, Vec<String>) {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    let text = |pieces: &mut Vec<Piece>, s: &str| match pieces.last_mut() {
        Some(Piece::Text { text }) => text.push_str(s),
        _ => pieces.push(Piece::Text { text: s.into() }),
    };
    let mut rest = format;
    while let Some(ch) = rest.chars().next() {
        let n = ch.len_utf8();
        match ch {
            '/' | '\\' => pieces.push(Piece::Sep),
            '{' => {
                let Some(close) = rest.find('}') else {
                    problems.push("A { has no closing }.".into());
                    text(&mut pieces, rest);
                    break;
                };
                let t = &rest[1..close];
                pieces.push(match t.strip_prefix("time:").map(|f| (false, f)).or_else(|| t.strip_prefix("ztime:").map(|f| (true, f))) {
                    Some((utc, fmt)) => Piece::Time { utc, fmt: fmt.into() },
                    None => Piece::Token { name: t.into() },
                });
                rest = &rest[close + 1..];
                continue;
            }
            '}' => {
                problems.push("A } has no opening {.".into());
                text(&mut pieces, "}");
            }
            _ => text(&mut pieces, &rest[..n]),
        }
        rest = &rest[n..];
    }
    problems.extend(path_problems(&pieces));
    let mut seen = std::collections::HashSet::new();
    problems.retain(|p| seen.insert(p.clone()));
    (pieces, problems)
}

impl Piece {
    /// What's wrong with this piece on its own, if anything.
    pub fn problem(&self) -> Option<String> {
        match self {
            Piece::Token { name } if !TOKENS.contains(&name.as_str()) => Some(format!("Unknown token {{{name}}}.")),
            Piece::Time { utc, fmt } => {
                if fmt.is_empty() {
                    return Some(format!("{{{}:}} needs a format, %Y-%m-%d say.", if *utc { "ztime" } else { "time" }));
                }
                if fmt == "iso" || fmt == "iso_ms" {
                    return None;
                }
                let mut chars = fmt.chars();
                while let Some(c) = chars.next() {
                    if c != '%' {
                        continue;
                    }
                    let code = match chars.next() {
                        Some('-') => chars.next(),
                        c => c,
                    };
                    match code {
                        None => return Some("A time format can't end with %.".into()),
                        Some(c) if !TIME_CODES.contains(c) => return Some(format!("Unknown time code %{c}.")),
                        _ => {}
                    }
                }
                fmt.contains(['*', '?', '"', '<', '>', '|']).then(|| "A time format can't hold * ? \" < > |.".into())
            }
            Piece::Text { text } => text.chars().find(|&c| BAD_CHARS.contains(&c) || c < ' ').map(|c| {
                if c < ' ' { "Text can't hold control characters.".into() } else { format!("\"{c}\" isn't allowed in a file or folder name on Windows.") }
            }),
            _ => None,
        }
    }
}

/// A name Windows keeps for a device (`con`, `nul`, `com1`…), with or without an extension.
fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && ('1'..='9').contains(&n.chars().next().unwrap()));
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt")
}

/// Each piece's problems, and the whole path's: where its folders go.
fn path_problems(pieces: &[Piece]) -> Vec<String> {
    let mut out: Vec<String> = pieces.iter().filter_map(Piece::problem).collect();
    let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else { return out };
    if *first == Piece::Sep {
        out.push("Starts with /: drop it (always inside the recordings folder)".into());
    }
    if let Piece::Text { text } = first {
        let b = text.as_bytes();
        if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            out.push("No drive (C:): always inside the recordings folder".into());
        }
        if text.starts_with('~') {
            out.push("~ isn't home here: always inside the recordings folder".into());
        }
    }
    if *last == Piece::Sep {
        out.push("Ends with /: the file name goes last".into());
    }
    // Folder by folder (the last one is the file name, which -call_<number> follows).
    let segments: Vec<&[Piece]> = pieces.split(|p| *p == Piece::Sep).collect();
    for (k, seg) in segments.iter().enumerate() {
        let inner = k > 0 && k < segments.len() - 1;
        if seg.is_empty() && inner {
            out.push("Two / in a row: a folder with no name".into());
        }
        let literal: Option<String> = seg.iter().map(|p| if let Piece::Text { text } = p { Some(text.as_str()) } else { None }).collect();
        let named = literal.as_deref().map(str::trim);
        match named {
            Some(n @ ("." | "..")) => out.push(format!("A folder can't be named \"{n}\".")),
            Some(n) if reserved(n) => out.push(format!("\"{n}\" is a name Windows reserves.")),
            Some("") if !seg.is_empty() => out.push("A folder name can't be only spaces.".into()),
            _ => {}
        }
        if let (true, Some(Piece::Text { text })) = (k < segments.len() - 1, seg.last()) {
            if (text.ends_with(' ') || text.ends_with('.')) && !matches!(named, Some("." | "..")) {
                out.push(format!("Windows drops a space or dot at the end of a folder name (\"{text}\")."));
            }
        }
    }
    out
}

/// The tokens a format may use.
pub const TOKENS: &[&str] = &[
    "talkgroup",
    "talkgroup_ota",
    "talkgroup_tag",
    "talkgroup_alpha_tag",
    "talkgroup_description",
    "talkgroup_group",
    "talkgroup_display",
    "short_name",
    "site",
    "freq",
    "freq_mhz",
    "call_num",
    "tdma_slot",
    "sys_num",
    "epoch",
    "source_num",
    "recorder_num",
    "audio_type",
    "emergency",
    "encrypted",
    "priority",
    "signal",
    "noise",
    "nac",
    "color_code",
    "ran",
    "system_type",
    "voice_mode",
];

fn token(t: &str, r: &Value, sys_num: u16, utc_offset_s: i32) -> String {
    let num = |k: &str| r[k].as_i64().unwrap_or(0).to_string();
    let text = |k: &str| clean(r[k].as_str().unwrap_or(""));
    let start_ms = r["start_time_ms"].as_i64().unwrap_or_else(|| r["start_time"].as_i64().unwrap_or(0) * 1000);
    if let Some(f) = t.strip_prefix("time:") {
        return clean_time(&strftime(f, start_ms, utc_offset_s, false));
    }
    if let Some(f) = t.strip_prefix("ztime:") {
        return clean_time(&strftime(f, start_ms, 0, true));
    }
    match t {
        "talkgroup" | "talkgroup_display" => num("talkgroup"),
        "talkgroup_ota" => r["talkgroup_ota"].as_u64().map_or(String::new(), |t| t.to_string()),
        // Trunk Recorder's JSON names the alpha tag talkgroup_tag, and the tag talkgroup_group_tag.
        "talkgroup_tag" => text("talkgroup_group_tag"),
        "talkgroup_alpha_tag" => text("talkgroup_tag"),
        "talkgroup_description" => text("talkgroup_description"),
        "talkgroup_group" => text("talkgroup_group"),
        "short_name" => text("short_name"),
        // The site its copy was kept from (a conventional call has none).
        "site" => text("site"),
        "freq" => num("freq"),
        "freq_mhz" => format!("{:.4}", r["freq"].as_f64().unwrap_or(0.0) / 1e6),
        "call_num" => num("call_num"),
        "tdma_slot" => {
            let slotted = r["phase2_tdma"].as_i64().unwrap_or(0) != 0 || r["color_code"].as_i64().unwrap_or(-1) >= 0;
            if slotted {
                num("tdma_slot")
            } else {
                String::new()
            }
        }
        "sys_num" => sys_num.to_string(),
        "epoch" => num("start_time"),
        // Decimal dBFS (or null) in the JSON; Trunk Recorder casts to int.
        "signal" | "noise" => (r[t].as_f64().unwrap_or(0.0) as i64).to_string(),
        "source_num" | "recorder_num" | "emergency" | "encrypted" | "priority" | "color_code" | "ran" => num(t),
        "audio_type" | "system_type" | "voice_mode" => text(t),
        // Hex in the JSON already ("293").
        "nac" => text("nac"),
        _ => format!("{{{t}}}"),
    }
}

/// Text from the talkgroup file, safe in a file name.
fn clean(s: &str) -> String {
    s.trim().chars().map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_whitespace() { '_' } else { c }).collect()
}

/// A formatted time may make folders (`%Y/%m`), but nothing else unsafe.
/// `:` (`iso`, `%H:%M`) becomes `-`: on Windows it would name an alternate
/// data stream, and the call would vanish.
fn clean_time(s: &str) -> String {
    s.chars().map(|c| match c {
        ':' => '-',
        '\\' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
        c => c,
    }).collect()
}

/// (year, month, day), (hour, minute, second), weekday 0 = Sunday, day of the year 1..
type Civil = ((i64, u32, u32), (u32, u32, u32), u32, u32);

/// Unix time `t` as a calendar date and time.
fn civil(t: i64) -> Civil {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400) as u32;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    const BEFORE: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let yday = BEFORE[m as usize - 1] + d + u32::from(leap && m > 2);
    let wday = (days + 4).rem_euclid(7) as u32;
    ((y, m, d), (secs / 3600, secs / 60 % 60, secs % 60), wday, yday)
}

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// strftime's common specifiers, `%f` (milliseconds) and the `iso` / `iso_ms` presets.
pub(crate) fn strftime(f: &str, ms: i64, utc_offset_s: i32, utc: bool) -> String {
    let z = if utc { "Z" } else { "" };
    match f {
        "iso" => return strftime("%Y-%m-%dT%H:%M:%S", ms, utc_offset_s, utc) + z,
        "iso_ms" => return strftime("%Y-%m-%dT%H:%M:%S.%f", ms, utc_offset_s, utc) + z,
        _ => {}
    }
    let ((y, mo, d), (h, mi, s), wday, yday) = civil(ms.div_euclid(1000) + utc_offset_s as i64);
    let mut out = String::new();
    let mut chars = f.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        // `%-m`: without the padding (glibc's flag).
        let mut next = chars.next();
        let bare = next == Some('-');
        if bare {
            next = chars.next();
        }
        let start = out.len();
        match next {
            Some('Y') => out += &y.to_string(),
            Some('y') => out += &format!("{:02}", y.rem_euclid(100)),
            Some('m') => out += &format!("{mo:02}"),
            Some('d') => out += &format!("{d:02}"),
            Some('e') => out += &format!("{d:>2}"),
            Some('H') => out += &format!("{h:02}"),
            Some('I') => out += &format!("{:02}", if h % 12 == 0 { 12 } else { h % 12 }),
            Some('p') => out += if h < 12 { "AM" } else { "PM" },
            Some('M') => out += &format!("{mi:02}"),
            Some('S') => out += &format!("{s:02}"),
            Some('f') => out += &format!("{:03}", ms.rem_euclid(1000)),
            Some('j') => out += &format!("{yday:03}"),
            Some('a') => out += &DAYS[wday as usize][..3],
            Some('A') => out += DAYS[wday as usize],
            Some('b') | Some('h') => out += &MONTHS[mo as usize - 1][..3],
            Some('B') => out += MONTHS[mo as usize - 1],
            Some('F') => out += &format!("{y}-{mo:02}-{d:02}"),
            Some('T') => out += &format!("{h:02}:{mi:02}:{s:02}"),
            Some('s') => out += &ms.div_euclid(1000).to_string(),
            Some('z') => {
                let o = if utc { 0 } else { utc_offset_s };
                out += &format!("{}{:02}{:02}", if o < 0 { '-' } else { '+' }, o.abs() / 3600, o.abs() / 60 % 60);
            }
            Some('Z') => out += if utc { "UTC" } else { "" },
            Some('%') => out.push('%'),
            Some(o) => {
                out.push('%');
                if bare {
                    out.push('-');
                }
                out.push(o);
                continue;
            }
            None => {
                out.push('%');
                continue;
            }
        }
        if bare && matches!(next, Some('y' | 'm' | 'd' | 'e' | 'H' | 'I' | 'M' | 'S' | 'j')) {
            let v = out[start..].trim_start_matches([' ', '0']).to_string();
            out.truncate(start);
            out += if v.is_empty() { "0" } else { &v };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call() -> Value {
        // 2025-11-21 21:19:39.250 UTC.
        json!({ "call_num": 42, "freq": 851012500, "talkgroup": 12345, "talkgroup_tag": "FD Disp", "talkgroup_group_tag": "Fire Dispatch",
                "talkgroup_description": "Fire / EMS: Main", "talkgroup_group": "Fire", "short_name": "dcsys", "start_time": 1763759979,
                "start_time_ms": 1763759979250i64, "tdma_slot": 0, "phase2_tdma": 0, "color_code": -1, "audio_type": "digital", "emergency": 0 })
    }

    /// A call's number names apart two begun in the same second.
    #[test]
    fn a_number_names_calls_apart() {
        assert_eq!(numbered("dc/2026/10/25/101-1792900000_851012500", 42), "dc/2026/10/25/101-1792900000_851012500-call_42");
    }

    #[test]
    fn trunk_recorders_examples() {
        let c = call();
        // Local time 5 hours behind.
        let est = -5 * 3600;
        assert_eq!(
            render("{short_name}/{time:%Y}/{time:%m}/{time:%d}/{talkgroup}-{talkgroup_alpha_tag}-{epoch}_{freq}", &c, 0, est),
            "dcsys/2025/11/21/12345-FD_Disp-1763759979_851012500-call_42"
        );
        assert_eq!(
            render("{short_name}/{ztime:%Y-%m-%d}/{talkgroup_group}/{talkgroup}-{ztime:iso}_{freq_mhz}", &c, 0, est),
            "dcsys/2025-11-21/Fire/12345-2025-11-21T21-19-39Z_851.0125-call_42"
        );
        assert_eq!(
            render("{short_name}/{ztime:%Y-%m-%d}/{talkgroup}-{ztime:%Y-%m-%dT%H%M%S.%fZ}_{freq}", &c, 3, est),
            "dcsys/2025-11-21/12345-2025-11-21T211939.250Z_851012500-call_42"
        );
        assert_eq!(render("{talkgroup_tag}/{talkgroup_description}/{tdma_slot}x{sys_num}", &c, 3, 0), "Fire_Dispatch/Fire___EMS__Main/x3-call_42");
        assert_eq!(render("{time:%Y/%m}/../{time:%a %b %e %j %I%p %z}", &c, 0, est), "2025/11/Fri Nov 21 325 04PM -0500-call_42");
        assert_eq!(default_path("dcsys", "12345-1763759979_851012500", 1763759979, est), "dcsys/2025/11/21/12345-1763759979_851012500");
        // Just after midnight UTC is still the day before in New York.
        assert_eq!(default_path("x", "b", 1763769600, est), "x/2025/11/21/b");
        assert_eq!(default_path("x", "b", 1709164800, 0), "x/2024/2/29/b");
    }

    #[test]
    fn no_padding_gives_the_default_layout() {
        let c = json!({ "call_num": 7, "freq": 851012500, "talkgroup": 101, "short_name": "x", "start_time": 1709164800 });
        let f = "{short_name}/{time:%Y}/{time:%-m}/{time:%-d}/{talkgroup}-{epoch}_{freq}";
        assert_eq!(render(f, &c, 0, 0), format!("{}-call_7", default_path("x", "101-1709164800_851012500", 1709164800, 0)));
        assert_eq!(render("{time:%-H}{time:%-M}{time:%-S}{time:%-q}", &c, 0, 0), "000%-q-call_7");
    }

    /// Every call of a format goes in its leading folders of plain text (#447: `p25/…` on a share, the root not written).
    #[test]
    fn a_formats_fixed_folder() {
        assert_eq!(fixed_folder(""), "");
        assert_eq!(fixed_folder("{short_name}/{time:%F}/{talkgroup}"), "");
        assert_eq!(fixed_folder("p25/{short_name}/{time:%F}/{talkgroup}"), "p25");
        assert_eq!(fixed_folder(" /dmr//cap+/ {talkgroup}"), "dmr/cap+");
        assert_eq!(fixed_folder("calls/p25-{short_name}/{talkgroup}"), "calls", "a folder named partly by a token isn't fixed");
        assert_eq!(fixed_folder("../p25\\./x"), "p25", "nothing climbs out");
        assert_eq!(fixed_folder("all-in-one"), "", "a name with no folder");
    }

    #[test]
    fn a_formats_day_folder() {
        // 2026-11-28 13:10 in California (UTC-8).
        let (t, pst) = (1_795_900_200, -8 * 3600);
        let tg = "{talkgroup}-{talkgroup_alpha_tag}/{time:%H%M%S}";
        assert_eq!(day_folder(&format!("redding/{{time:%Y}}/{{time:%m}}/{{time:%d}}/{tg}"), "Redding", "", t, pst).as_deref(), Some("redding/2026/11/28"));
        assert_eq!(day_folder(&format!("cris/{{short_name}}/{{time:%Y}}/{{time:%m}}/{{time:%d}}/{tg}"), "CRIS", "", t, pst).as_deref(), Some("cris/CRIS/2026/11/28"));
        assert_eq!(day_folder("{short_name}/{site}/{time:%Y/%-m/%-d}/{talkgroup}-{epoch}", "x", "north", t, pst).as_deref(), Some("x/north/2026/11/28"));
        assert_eq!(day_folder("{short_name}/{ztime:%F}/{talkgroup}", "x", "", t, pst).as_deref(), Some("x/2026-11-28"), "UTC: 21:10 there, the same day");
        // As the default layout gives it.
        assert_eq!(
            day_folder("{short_name}/{time:%Y}/{time:%-m}/{time:%-d}/{talkgroup}-{epoch}_{freq}", "x", "", t, pst).map(|d| format!("{d}/b")),
            Some(default_path("x", "b", t, pst))
        );
        // No folder for the day, or something else above it: none.
        assert_eq!(day_folder("{short_name}/{time:%Y}/{time:%m}/{talkgroup}", "x", "", t, pst), None, "a month folder");
        assert_eq!(day_folder("{short_name}/{talkgroup}/{time:%F}/{epoch}", "x", "", t, pst), None, "talkgroups above the day");
        assert_eq!(day_folder("{short_name}/{time:%F}-{talkgroup}", "x", "", t, pst), None, "the day in the file name");
        assert_eq!(day_folder("{time:%F/%H}/{talkgroup}", "x", "", t, pst), None, "an hour folder");
    }

    #[test]
    fn a_calls_site() {
        let c = json!({ "call_num": 1, "short_name": "dcfd", "site": "south" });
        assert_eq!(render("{short_name}/{site}", &c, 0, 0), "dcfd/south-call_1");
        assert_eq!(render("{short_name}/{site}", &json!({ "call_num": 2, "short_name": "fire" }), 0, 0), "fire-call_2", "a conventional call has none: no folder");
    }

    #[test]
    fn a_calls_air_talkgroup() {
        let c = json!({ "call_num": 3, "talkgroup": 46012, "talkgroup_ota": 1 });
        assert_eq!(render("{talkgroup}/{talkgroup_ota}", &c, 0, 0), "46012/1-call_3");
        assert_eq!(render("{talkgroup}_{talkgroup_ota}", &json!({ "call_num": 4, "talkgroup": 5 }), 0, 0), "5_-call_4", "none named: empty");
        assert_eq!(problem("{talkgroup_ota}"), None);
        let c = json!({ "call_num": 5, "nac": "293", "system_type": "conventional", "voice_mode": "p25" });
        assert_eq!(render("{system_type}/{voice_mode}/{nac}", &c, 0, 0), "conventional/p25/293-call_5");
        assert_eq!(render("{nac}x", &json!({ "call_num": 6, "nac": "" }), 0, 0), "x-call_6", "none: empty");
    }

    #[test]
    fn signal_and_noise_are_whole_db() {
        let c = json!({ "call_num": 1, "signal": -45.7, "noise": -88.2 });
        assert_eq!(render("{signal}_{noise}", &c, 0, 0), "-45_-88-call_1");
        let c = json!({ "call_num": 1, "signal": null, "noise": -3 });
        assert_eq!(render("{signal}_{noise}", &c, 0, 0), "0_-3-call_1");
    }

    #[test]
    fn mistakes_are_named() {
        assert_eq!(problem("{short_name}/{time:%Y}/{talkgroup}"), None);
        assert_eq!(problem("{shortName}/{tg}").as_deref(), Some("Unknown token {shortName}. Unknown token {tg}."));
        assert!(problem("{talkgroup").is_some());
        // As strict as Setup's editor: what Windows can't name, and folders that go nowhere.
        for (bad, why) in [
            ("/{talkgroup}", "Starts with /"),
            ("{talkgroup}/", "Ends with /"),
            ("C:/{talkgroup}", "No drive"),
            ("~/{talkgroup}", "~ isn't home"),
            ("a//{talkgroup}", "Two / in a row"),
            ("../{talkgroup}", "can't be named \"..\""),
            ("con/{talkgroup}", "Windows reserves"),
            ("fire. /{talkgroup}", "drops a space or dot"),
            ("{talkgroup}:{freq}", "\":\" isn't allowed"),
            ("{time:%Q}", "Unknown time code %Q"),
            ("{time:}", "needs a format"),
            ("{talkgroup}}", "no opening {"),
        ] {
            assert!(problem(bad).is_some_and(|p| p.contains(why)), "{bad}: {:?}", problem(bad));
        }
        assert_eq!(problem("{short_name}/{time:%-m}/{talkgroup} {freq}-x"), None, "a space between tokens");
        assert_eq!(parse("a/{time:%Y}").0, [Piece::Text { text: "a".into() }, Piece::Sep, Piece::Time { utc: false, fmt: "%Y".into() }]);
    }
}
