//! Trunk Recorder talkgroup CSV (trunk-recorder/talkgroups.cc): the headed
//! format (first column "Decimal"; columns Decimal, Hex, Mode, Alpha Tag,
//! Description, Tag, Category, Priority, Preferred NAC, Preferred Site in
//! any order) or the legacy headerless one:
//! Decimal,Hex,Mode,Alpha Tag,Description,Tag,Group[,Priority].
//!
//! Delimited by commas, semicolons, tabs or bars (as Trunk Recorder's CSV
//! reader guesses), headers in any case.
//!
//! An `Ignore` column (this app's) marks talkgroups never to record (`true`,
//! `yes`, `1`, `x`); so does Trunk Recorder's priority −1.

use std::collections::HashMap;

use super::names::{may_name, stamp, NameRow, Origin};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Talkgroup {
    pub number: u32,
    pub mode: String,
    pub alpha_tag: String,
    pub description: String,
    pub tag: String,
    /// Trunk Recorder's Category column (its legacy format's Group).
    #[serde(rename = "category")]
    pub group: String,
    #[serde(default = "first_priority")]
    pub priority: i32,
    /// Multi-site: the site whose copy of a call to keep, as Trunk Recorder
    /// writes it — its NAC, or RFSS and site as `RRRRssss` (1 and 23: 10023).
    pub preferred_nac: u32,
    /// Multi-site: the same by the site's short name.
    pub preferred_site: String,
    /// Never record it (the Ignore column, or priority −1).
    pub ignore: bool,
}

/// Trunk Recorder's priority for a talkgroup that doesn't give one.
fn first_priority() -> i32 {
    1
}

impl Talkgroup {
    /// Mode letters Trunk Recorder treats as "encrypted, don't record".
    pub fn encrypted_mode(&self) -> bool {
        matches!(self.mode.as_str(), "E" | "TE" | "DE")
    }

    /// Talkgroup `tg` as a conventional row names it: the `row`'s names over
    /// the talkgroup `file`'s row for it, which still says how it's treated
    /// (Ignore, its mode, priority and preferred site). The one merge for the
    /// engine's calls and the dashboard's names.
    pub fn named_by_row(row: &Talkgroup, tg: u32, file: Option<&Talkgroup>) -> Talkgroup {
        let names = |t: Talkgroup| Talkgroup { number: tg, alpha_tag: row.alpha_tag.clone(), description: row.description.clone(), tag: row.tag.clone(), group: row.group.clone(), ..t };
        match file {
            Some(f) if f.mode.is_empty() => names(Talkgroup { mode: row.mode.clone(), ..f.clone() }),
            Some(f) => names(f.clone()),
            None => names(row.clone()),
        }
    }
}

pub type Talkgroups = HashMap<u32, Talkgroup>;

/// A CSV file's lines that hold something: not blank, not a `#` comment,
/// and without the byte-order mark spreadsheets put at the start.
pub(crate) fn csv_lines(text: &str) -> impl Iterator<Item = &str> {
    text.strip_prefix('\u{feff}').unwrap_or(text).lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
}

/// RFC-4180-ish split: commas, double-quoted fields, "" escapes.
pub(crate) fn split_csv_line(line: &str) -> Vec<String> {
    split_csv_on(line, ',')
}

/// The delimiter a CSV's first line uses: comma, semicolon, tab or bar, as
/// Trunk Recorder's CSV reader guesses (a decimal-comma spreadsheet saves
/// with semicolons).
pub(crate) fn csv_delimiter(line: &str) -> char {
    [',', ';', '\t', '|'].into_iter().fold((',', 0), |best, d| {
        let n = line.matches(d).count();
        if n > best.1 { (d, n) } else { best }
    }).0
}

/// [`split_csv_line`] on `delim`.
pub(crate) fn split_csv_on(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '"' && chars.peek() == Some(&'"') {
                cur.push('"');
                chars.next();
            } else if ch == '"' {
                quoted = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            quoted = true;
        } else if ch == delim {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// A talkgroup file as the engine looks it up, by number: its rows as
/// [`read_rows`] reads them (the one reader of the file).
pub fn parse_csv(text: &str) -> Talkgroups {
    read_rows(text).talkgroups.into_iter().map(|r| (r.tg.number, r.tg)).collect()
}

/// A system's talkgroup, as kept and as the interfaces have it: its
/// [`Talkgroup`], the comment written directly above its row in the file it
/// came from (`#` lines), the columns this app doesn't know ([name,
/// value]), kept for the file it's exported to, and where its names came
/// from (not written to the file).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TalkgroupRow {
    #[serde(flatten)]
    pub tg: Talkgroup,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub comment: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

impl NameRow for TalkgroupRow {
    type Key = u32;
    fn key(&self) -> u32 {
        self.tg.number
    }
    fn origin(&self) -> &Option<Origin> {
        &self.origin
    }
    fn origin_mut(&mut self) -> &mut Option<Origin> {
        &mut self.origin
    }
    fn same_names(&self, other: &Self) -> bool {
        // (Trunk Recorder's way of ignoring, a priority of −1, is Ignore too.)
        let tg = |r: &Self| Talkgroup { ignore: false, priority: if r.tg.priority < 0 { 1 } else { r.tg.priority }, ..r.tg.clone() };
        (tg(self), &self.comment, &self.extra) == (tg(other), &other.comment, &other.extra)
    }
}

/// What [`merge_rows`] did: talkgroups added, rows given new names, rows whose
/// names were kept though the list had others for them (typed in, loaded from
/// a file), and rows dropped because the list no longer has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Merged {
    pub added: usize,
    pub updated: usize,
    pub kept: usize,
    pub removed: usize,
}

impl Merged {
    /// How many of each `changes` are.
    pub fn of(changes: &[RowChange]) -> Merged {
        let n = |k| changes.iter().filter(|c| c.change == k).count();
        Merged { added: n(Change::Added), updated: n(Change::Updated), kept: n(Change::Kept), removed: n(Change::Removed) }
    }
}

/// What [`merge_rows`] did with a talkgroup (as [`Merged`] counts them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Change {
    Added,
    Updated,
    Kept,
    Removed,
}

/// One talkgroup [`merge_rows`] did something with (one that's the same in both isn't one).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowChange {
    pub change: Change,
    /// The row as it was (none: added).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Talkgroup>,
    /// With the list's names (none: removed). Kept: what the list would have named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<Talkgroup>,
}

/// A list from somewhere else (`new`, all of it from `from`'s kind: a
/// RadioReference system's talkgroups) taken into `old` without losing what
/// was there. A row whose names came from that kind ([`may_name`]) takes the list's names
/// (mode, alpha tag, description, tag, group), keeping what's its own (Ignore,
/// priority, preferred NAC and site, comment); one typed in or loaded from
/// elsewhere (or of no known origin) keeps its names. A talkgroup only in
/// `new` is added at the end; a row of `from`'s kind that `new` no longer has
/// is dropped, unless it's ignored (Ignore is the user's). Changed rows get
/// `from` as their origin. The rows, and each that isn't as the other list has it.
pub fn merge_rows(old: &[TalkgroupRow], new: Vec<TalkgroupRow>, from: &Origin) -> (Vec<TalkgroupRow>, Vec<RowChange>) {
    let ours = |r: &TalkgroupRow| may_name(true, r.origin.as_ref(), from.kind);
    let mut by_number: HashMap<u32, TalkgroupRow> = HashMap::new();
    for r in new {
        by_number.insert(r.tg.number, r);
    }
    let mut changes = Vec::new();
    let mut change = |change, was: Option<&TalkgroupRow>, theirs: Option<&TalkgroupRow>| changes.push(RowChange { change, was: was.map(|r| r.tg.clone()), theirs: theirs.map(|r| r.tg.clone()) });
    let mut out: Vec<TalkgroupRow> = Vec::with_capacity(old.len().max(by_number.len()));
    for r in old {
        let Some(n) = by_number.remove(&r.tg.number) else {
            if ours(r) && !r.tg.ignore {
                change(Change::Removed, Some(r), None);
            } else {
                out.push(r.clone());
            }
            continue;
        };
        let mut next = r.clone();
        (next.tg.mode, next.tg.alpha_tag, next.tg.description, next.tg.tag, next.tg.group) = (n.tg.mode, n.tg.alpha_tag, n.tg.description, n.tg.tag, n.tg.group);
        if next.same_names(r) {
            out.push(r.clone());
        } else if ours(r) {
            next.origin = Some(from.clone());
            change(Change::Updated, Some(r), Some(&next));
            out.push(next);
        } else {
            change(Change::Kept, Some(r), Some(&next));
            out.push(r.clone());
        }
    }
    // (By number.)
    let mut added: Vec<TalkgroupRow> = by_number.into_values().collect();
    added.sort_by_key(|r| r.tg.number);
    for r in &added {
        change(Change::Added, None, Some(r));
    }
    out.extend(added.into_iter().map(|r| TalkgroupRow { origin: Some(from.clone()), ..r }));
    (out, changes)
}

/// A talkgroup file read ([`read_rows`]): its rows, and what in it was
/// passed over or would trouble Trunk Recorder.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TalkgroupFile {
    pub talkgroups: Vec<TalkgroupRow>,
    /// No header: Trunk Recorder's old fixed columns.
    pub legacy: bool,
    /// Rows without a talkgroup number (their text, the first few).
    pub skipped: Vec<String>,
    /// Columns neither Trunk Recorder nor this app knows (kept; Trunk Recorder rejects them).
    pub unknown_columns: Vec<String>,
    /// Columns Trunk Recorder needs that the header lacks (Mode, Description).
    pub missing: Vec<String>,
}

/// The columns a talkgroup file's rows have a field for (any other is `extra`).
const KNOWN: [&str; 11] = ["Decimal", "Hex", "Mode", "Alpha Tag", "Description", "Tag", "Category", "Priority", "Preferred NAC", "Preferred Site", "Ignore"];

fn truthy(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "y" | "1" | "x" | "ignore")
}

/// A talkgroup file's rows ([`read_rows`]).
pub fn parse_rows(text: &str) -> Vec<TalkgroupRow> {
    read_rows(text).talkgroups
}

/// A talkgroup file's rows, in its order (the headed or the legacy format),
/// and what was passed over. A comment
/// line directly above a row is that row's; others (before the header,
/// after a blank line) are dropped. A talkgroup in two rows: the later
/// one, where the first was.
pub fn read_rows(text: &str) -> TalkgroupFile {
    let mut out = TalkgroupFile::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(head) = csv_lines(text).next() else { return out };
    let delim = csv_delimiter(head);
    let header: Vec<String> = split_csv_on(head, delim).iter().map(|h| canonical(h)).collect();
    let headed = header.first().map(String::as_str) == Some("Decimal");
    out.legacy = !headed;
    if headed {
        // (Trunk Recorder's Comment column: kept with the row, as any column of a file's own, and no trouble to it.)
        out.unknown_columns = header.iter().filter(|h| !h.is_empty() && !KNOWN.contains(&h.as_str()) && *h != "Comment").cloned().collect();
        out.missing = ["Mode", "Description"].iter().filter(|h| !header.iter().any(|c| c == *h)).map(|h| h.to_string()).collect();
    }
    let cols: Vec<String> = if headed { header } else { LEGACY.iter().map(|s| s.to_string()).collect() };
    let rows = &mut out.talkgroups;
    let mut at: HashMap<u32, usize> = HashMap::new();
    let mut comment: Vec<&str> = Vec::new();
    let mut header_seen = !headed;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            comment.clear();
            continue;
        }
        if t.starts_with('#') {
            comment.push(line.trim_end());
            continue;
        }
        if !header_seen {
            header_seen = true;
            comment.clear();
            continue;
        }
        let f = split_csv_on(line, delim);
        let get = |name: &str| cols.iter().position(|c| c == name).and_then(|i| f.get(i)).map(String::as_str);
        let Some(number) = get("Decimal").and_then(|s| s.trim().parse::<u32>().ok()) else {
            if out.skipped.len() < 20 {
                out.skipped.push(t.to_string());
            }
            comment.clear();
            continue;
        };
        let s = |name: &str| get(name).unwrap_or("").to_string();
        let priority = get("Priority").and_then(|v| v.parse().ok()).unwrap_or(1);
        let tg = Talkgroup {
            number,
            mode: s("Mode"),
            alpha_tag: s("Alpha Tag"),
            description: s("Description"),
            tag: s("Tag"),
            group: s("Category"),
            priority,
            preferred_nac: get("Preferred NAC").and_then(|v| v.parse().ok()).unwrap_or(0),
            preferred_site: s("Preferred Site"),
            ignore: get("Ignore").is_some_and(truthy) || priority < 0,
        };
        let extra = cols.iter().enumerate().filter(|(_, c)| !KNOWN.contains(&c.as_str()) && !c.is_empty()).filter_map(|(i, c)| Some((c.clone(), f.get(i)?.clone())).filter(|(_, v)| !v.is_empty())).collect();
        let row = TalkgroupRow { tg, comment: comment.join("\n"), extra, origin: None };
        comment.clear();
        match at.get(&number) {
            Some(&i) => rows[i] = row,
            None => {
                at.insert(number, rows.len());
                rows.push(row);
            }
        }
    }
    out
}

/// `rows` as a talkgroup file (Trunk Recorder's headed CSV): the usual
/// columns, then Priority, Preferred NAC, Preferred Site and Ignore when a
/// row has them, then the columns kept as they came; each row's comment
/// above it. None: "".
pub fn rows_csv(rows: &[TalkgroupRow]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let any = |f: &dyn Fn(&TalkgroupRow) -> bool| rows.iter().any(f);
    let mut cols: Vec<String> = NEW_HEADER.split(',').map(str::to_string).collect();
    if any(&|r| r.tg.priority != 1) {
        cols.push("Priority".into());
    }
    if any(&|r| r.tg.preferred_nac != 0) {
        cols.push("Preferred NAC".into());
    }
    if any(&|r| !r.tg.preferred_site.is_empty()) {
        cols.push("Preferred Site".into());
    }
    if any(&|r| r.tg.ignore && r.tg.priority >= 0) {
        cols.push("Ignore".into());
    }
    for r in rows {
        for (k, _) in &r.extra {
            if !cols.contains(k) {
                cols.push(k.clone());
            }
        }
    }
    let mut out = cols.iter().map(|c| cell(c, ',')).collect::<Vec<_>>().join(",") + "\n";
    for r in rows {
        if !r.comment.is_empty() {
            out.push_str(&r.comment);
            out.push('\n');
        }
        let t = &r.tg;
        let v: Vec<String> = cols
            .iter()
            .map(|c| match c.as_str() {
                "Decimal" => t.number.to_string(),
                "Hex" => format!("{:x}", t.number),
                "Alpha Tag" => t.alpha_tag.clone(),
                "Mode" => t.mode.clone(),
                "Description" => t.description.clone(),
                "Tag" => t.tag.clone(),
                "Category" => t.group.clone(),
                "Priority" => t.priority.to_string(),
                "Preferred NAC" => if t.preferred_nac == 0 { String::new() } else { t.preferred_nac.to_string() },
                "Preferred Site" => t.preferred_site.clone(),
                "Ignore" => if t.ignore && t.priority >= 0 { "x".into() } else { String::new() },
                k => r.extra.iter().find(|(n, _)| n == k).map_or(String::new(), |(_, v)| v.clone()),
            })
            .collect();
        out.push_str(&v.iter().map(|c| cell(c, ',')).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

/// A talkgroup's mode from RadioReference's (`letter`: `D`, `T`, `A`, `M`…, `E` or `e` after it
/// already, or not) and its encryption (`enc`: 0 none, 1 some, 2 all), which Trunk Recorder tells
/// apart by the case: `TE` isn't recorded, `Te` is. A lone lower-case letter is the upper-case
/// one. None: not a mode.
pub fn radioreference_mode(letter: &str, enc: u32) -> Option<String> {
    let m = letter.trim();
    let m = if m.len() == 1 { m.to_ascii_uppercase() } else { m.to_string() };
    if !["A", "D", "T", "E", "M", "DE", "TE", "De", "Te", "DM", "AE", "Ae"].contains(&m.as_str()) {
        return None;
    }
    if enc == 0 || m.ends_with(['E', 'e']) {
        return Some(m);
    }
    Some(match m.as_str() {
        "D" | "T" | "A" => format!("{m}{}", if enc >= 2 { "E" } else { "e" }),
        _ if enc >= 2 => "E".into(),
        _ => m,
    })
}

/// Talkgroup `number`'s row of `rows` with `cells` set, each (column,
/// value), the column named as Trunk Recorder names it ("Alpha Tag",
/// "Ignore"…; one it doesn't know is kept as it's given). A talkgroup
/// without a row gets one when a value is set. Clearing Ignore also undoes
/// Trunk Recorder's way of ignoring, a priority of −1. An edit that adds
/// the row or changes its names (not Ignore) makes `by` its origin. The row
/// as it is now (none: there's none).
pub fn edit_rows(rows: &mut Vec<TalkgroupRow>, number: u32, cells: &[(&str, &str)], by: &Origin) -> Option<TalkgroupRow> {
    let (i, before) = match rows.iter().position(|r| r.tg.number == number) {
        Some(i) => (i, Some(rows[i].clone())),
        None if cells.iter().any(|(_, v)| !v.is_empty()) => {
            rows.push(TalkgroupRow { tg: Talkgroup { number, mode: "D".into(), priority: 1, ..Default::default() }, ..Default::default() });
            (rows.len() - 1, None)
        }
        None => return None,
    };
    let r = &mut rows[i];
    for &(name, v) in cells {
        let t = &mut r.tg;
        match canonical(name).as_str() {
            "Alpha Tag" => t.alpha_tag = v.into(),
            "Mode" => t.mode = v.into(),
            "Description" => t.description = v.into(),
            "Tag" => t.tag = v.into(),
            "Category" => t.group = v.into(),
            "Priority" => t.priority = v.parse().unwrap_or(1),
            "Preferred NAC" => t.preferred_nac = v.parse().unwrap_or(0),
            "Preferred Site" => t.preferred_site = v.into(),
            "Ignore" => {
                if v.is_empty() && t.priority < 0 {
                    t.priority = 1;
                }
                t.ignore = truthy(v) || t.priority < 0;
            }
            "Decimal" | "Hex" => {}
            k => {
                r.extra.retain(|(n, _)| n != k);
                if !v.is_empty() {
                    r.extra.push((k.to_string(), v.to_string()));
                }
            }
        }
    }
    stamp(r, before.as_ref(), by);
    Some(r.clone())
}

/// A column's name as Trunk Recorder spells it, from any case and the names
/// RadioReference's export uses.
fn canonical(h: &str) -> String {
    match h.trim().to_ascii_lowercase().as_str() {
        "decimal" | "dec" => "Decimal",
        "hex" => "Hex",
        "mode" => "Mode",
        "alpha tag" | "alphatag" => "Alpha Tag",
        "description" => "Description",
        "tag" => "Tag",
        "category" | "group" => "Category",
        "priority" => "Priority",
        "preferred nac" => "Preferred NAC",
        "preferred site" => "Preferred Site",
        "ignore" => "Ignore",
        "comment" => "Comment",
        _ => return h.trim().to_string(),
    }
    .to_string()
}

/// A legacy, headerless file's columns (7, or 8 with Priority).
const LEGACY: [&str; 8] = ["Decimal", "Hex", "Mode", "Alpha Tag", "Description", "Tag", "Category", "Priority"];
/// A new file's header.
const NEW_HEADER: &str = "Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category";

/// A cell in the file's delimiter: quoted when it holds the delimiter, a quote or a newline.
fn cell(v: &str, delim: char) -> String {
    if v.contains(delim) || v.contains('"') || v.contains('\n') {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// A file's rows and back: comments directly above a row kept with it,
    /// others dropped; unknown columns kept; the legacy format read; an edit
    /// sets only its cells.
    #[test]
    fn rows_and_back() {
        let file = "# county file\n\nDecimal;Alpha Tag;Agency;Priority\n# dispatch\n101;\"Fire; Disp\";County;1\n102;Tac;;-1\n\n# loose\n";
        let rows = parse_rows(file);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].comment.as_str(), rows[0].tg.alpha_tag.as_str()), ("# dispatch", "Fire; Disp"));
        assert_eq!(rows[0].extra, [("Agency".to_string(), "County".to_string())]);
        assert!(rows[1].tg.ignore && rows[1].comment.is_empty(), "priority -1 ignores");
        let csv = rows_csv(&rows);
        assert_eq!(csv, "Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category,Priority,Agency\n# dispatch\n101,65,Fire; Disp,,,,,1,County\n102,66,Tac,,,,,-1,\n");
        assert_eq!(parse_rows(&csv), rows, "the export reads back the same");
        assert_eq!(parse_csv(&csv), parse_csv(file), "and the engine reads the same talkgroups");
        let mut rows = rows;
        let by = Origin::edited(1000);
        assert!(edit_rows(&mut rows, 102, &[("Ignore", "")], &by).is_some_and(|r| !r.tg.ignore && r.tg.priority == 1 && r.origin.is_none()), "Ignore isn't a name: no origin");
        let added = edit_rows(&mut rows, 205, &[("Alpha Tag", "Data"), ("Ignore", "x")], &by).unwrap();
        assert_eq!((added.tg.mode.as_str(), added.tg.ignore, rows.len(), added.origin.as_ref()), ("D", true, 3, Some(&by)));
        assert_eq!(edit_rows(&mut rows, 101, &[("Alpha Tag", "Fire; Disp")], &by).unwrap().origin, None, "the same name: unchanged");
        assert_eq!(edit_rows(&mut rows, 101, &[("Tag", "Fire")], &by).unwrap().origin, Some(by.clone()));
        assert_eq!(edit_rows(&mut rows, 999, &[("Ignore", "")], &by), None, "nothing to un-ignore");
        let legacy = parse_rows("202,ca,E,Police,Tac 2,Law,City\n");
        assert_eq!((legacy[0].tg.alpha_tag.as_str(), legacy[0].tg.group.as_str()), ("Police", "City"));
        assert_eq!(rows_csv(&[]), "");
    }

    /// What a file held and what in it was passed over, as Setup shows it.
    #[test]
    fn a_file_read_says_what_it_passed_over() {
        let f = read_rows("Decimal,Alpha Tag,Agency,Comment\n101,Disp,County,main\nabc,Bad\n");
        assert_eq!((f.talkgroups.len(), f.legacy, f.skipped.clone(), f.unknown_columns.clone(), f.missing.clone()), (1, false, vec!["abc,Bad".to_string()], vec!["Agency".to_string()], vec!["Mode".to_string(), "Description".to_string()]));
        assert_eq!(f.talkgroups[0].extra, [("Agency".to_string(), "County".to_string()), ("Comment".to_string(), "main".to_string())], "a Comment column kept with its row");
        assert!(read_rows("202,ca,E,Police,Tac 2,Law,City\n").legacy);
    }

    #[test]
    fn headed_and_legacy() {
        let h = parse_csv("Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category\n101,65,\"Fire, Dispatch\",D,Main,Fire,County\n");
        assert_eq!(h[&101].alpha_tag, "Fire, Dispatch");
        assert_eq!(h[&101].mode, "D");
        let p = parse_csv("Decimal,Alpha Tag,Preferred NAC,Preferred Site\n101,Disp,10023,\n102,Tac,,dcfd-east\n");
        assert_eq!((p[&101].preferred_nac, p[&101].preferred_site.as_str()), (10023, ""));
        assert_eq!((p[&102].preferred_nac, p[&102].preferred_site.as_str()), (0, "dcfd-east"));
        let i = parse_csv("Decimal,Alpha Tag,Ignore\n101,Disp,\n102,Data,yes\n103,Tac,X\n");
        assert_eq!([i[&101].ignore, i[&102].ignore, i[&103].ignore], [false, true, true]);
        assert!(parse_csv("Decimal,Alpha Tag,Priority\n104,Old,-1\n")[&104].ignore);
        let l = parse_csv("202,ca,E,Police,Tac 2,Law,City,3\n");
        assert!(l[&202].encrypted_mode());
        assert_eq!(l[&202].priority, 3);
    }

    #[test]
    fn a_spreadsheets_bom_and_header_case_are_fine() {
        let t = parse_csv("\u{feff}DECIMAL,alpha tag,Mode\r\n101,Disp,D\r\n");
        assert_eq!((t[&101].alpha_tag.as_str(), t[&101].mode.as_str()), ("Disp", "D"));
    }

    /// An update from RadioReference adds what's new and renames what came from it, and keeps
    /// what the user typed or loaded, and what's their own of every row (#138).
    #[test]
    fn a_list_from_elsewhere_merges_without_losing_whats_yours() {
        use crate::trunk::OriginKind;
        let at = |kind, at| Some(Origin { kind, name: String::new(), at });
        let rr = Origin { kind: OriginKind::RadioReference, name: "sid 1".into(), at: 9 };
        let mut old = parse_rows("Decimal,Mode,Alpha Tag,Priority,Ignore\n101,D,Fire,2,\n102,D,EMS,,\n103,D,Mine,,\n104,D,Gone,,\n105,D,Gone too,,true\n106,D,Same,,\n");
        for (r, o) in old.iter_mut().zip([at(OriginKind::RadioReference, 1), at(OriginKind::Edited, 2), at(OriginKind::File, 3), at(OriginKind::RadioReference, 4), at(OriginKind::RadioReference, 5), at(OriginKind::Edited, 6)]) {
            r.origin = o;
        }
        old[0].tg.preferred_nac = 0x293;
        let new = parse_rows("Decimal,Mode,Alpha Tag,Description\n101,DE,Fire Dispatch,Main\n102,D,Medic,\n103,D,Theirs,\n106,D,Same,\n107,T,New,\n");
        let (rows, m) = merge_rows(&old, new, &rr);
        assert_eq!(Merged::of(&m), Merged { added: 1, updated: 1, kept: 2, removed: 1 });
        for c in &m {
            assert_eq!((c.was.is_none(), c.theirs.is_none()), (c.change == Change::Added, c.change == Change::Removed), "{c:?}");
            let row = |n: u32| rows.iter().find(|r| r.tg.number == n).map(|r| &r.tg);
            match c.change {
                Change::Added | Change::Updated => assert_eq!(row(c.theirs.as_ref().unwrap().number), c.theirs.as_ref()),
                Change::Kept => assert_eq!(row(c.was.as_ref().unwrap().number), c.was.as_ref()),
                Change::Removed => assert_eq!(row(c.was.as_ref().unwrap().number), None),
            }
        }
        let tg = |n: u32| rows.iter().find(|r| r.tg.number == n);
        let fire = tg(101).unwrap();
        assert_eq!((fire.tg.alpha_tag.as_str(), fire.tg.description.as_str(), fire.tg.mode.as_str()), ("Fire Dispatch", "Main", "DE"));
        assert_eq!((fire.tg.priority, fire.tg.preferred_nac, fire.origin.as_ref()), (2, 0x293, Some(&rr)), "its own settings kept; RadioReference's names, origin");
        assert_eq!(tg(102).unwrap().tg.alpha_tag, "EMS", "typed in: kept");
        assert_eq!(tg(103).unwrap().tg.alpha_tag, "Mine", "loaded from a file: kept");
        assert!(tg(104).is_none(), "RadioReference's, no longer there: dropped");
        assert!(tg(105).is_some_and(|r| r.tg.ignore), "but not one you ignore");
        assert_eq!(tg(106).unwrap().origin, at(OriginKind::Edited, 6), "the same names: as it was");
        assert_eq!((tg(107).unwrap().tg.alpha_tag.as_str(), tg(107).unwrap().origin.as_ref()), ("New", Some(&rr)));
        assert_eq!(rows.iter().map(|r| r.tg.number).collect::<Vec<_>>(), [101, 102, 103, 105, 106, 107], "in the list's order, new ones last");
    }

    #[test]
    fn semicolons_tabs_and_radioreferences_headers() {
        let s = parse_csv("Decimal;Alpha Tag;Mode;Description\n101;\"Fire; Disp\";De;Main\n");
        assert_eq!((s[&101].alpha_tag.as_str(), s[&101].mode.as_str()), ("Fire; Disp", "De"));
        assert!(!s[&101].encrypted_mode());
        let t = parse_csv("DEC\tHEX\tMode\tAlpha Tag\tDescription\tTag\tGroup\n1201\t4b1\tD\tFD Disp\tFire Dispatch\tFire Dispatch\tCounty Fire\n");
        assert_eq!((t[&1201].alpha_tag.as_str(), t[&1201].group.as_str()), ("FD Disp", "County Fire"));
    }
}
