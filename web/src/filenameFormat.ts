// Trunk Recorder's filenameFormat, as pieces: tokens, start times, folder
// separators and plain text. The recorder (crates/trunk-app/src/filename.rs)
// takes `/` or `\` as a folder, so a macOS / Linux or a Windows style path
// both work; the pieces are written back with `/`.

import { formatMhz } from "./fmt.ts";
import { filenameFormat, filenamePieceProblem, type FilenamePiece } from "./rules.ts";

export type Piece = FilenamePiece;

/** What plain text typed in may not hold: what Windows can't name, control characters, the folder separators and the token braces. */
export const TEXT_NOT_ALLOWED = /[:*?"<>|\u0000-\u001f/\\{}]/g;

/** The format as pieces, and what's wrong with it (empty: it's fine): the recorder's reading. */
export function parseFormat(format: string): { pieces: Piece[]; problems: string[] } {
  return filenameFormat(format);
}

/** The pieces as a format, folders written `/`. */
export function formatToString(pieces: Piece[]): string {
  return pieces
    .map((p) => (p.kind === "sep" ? "/" : p.kind === "text" ? p.text : p.kind === "time" ? `{${p.utc ? "ztime" : "time"}:${p.fmt}}` : `{${p.name}}`))
    .join("");
}

/** The problem with one piece on its own, or null (the recorder's). */
export function pieceProblem(p: Piece): string | null {
  return filenamePieceProblem(p);
}

/** Why a format can't be used, or null. */
export function filenameProblem(format: string): string | null {
  const { problems } = parseFormat(format);
  return problems.length ? problems.join(" ") : null;
}

// ── a preview ────────────────────────────────────────────────────────────────

/** A made-up call to show a format with. */
export const SAMPLE_CALL = {
  talkgroup: 1201,
  talkgroup_ota: 1,
  talkgroup_tag: "Fire Dispatch",
  talkgroup_alpha_tag: "FD Disp",
  talkgroup_description: "Fire / EMS Dispatch",
  talkgroup_group: "Fire",
  short_name: "county",
  site: "north",
  freq: 851012500,
  call_num: 42,
  tdma_slot: "",
  sys_num: 0,
  source_num: 0,
  recorder_num: 3,
  audio_type: "digital",
  emergency: 0,
  encrypted: 0,
  priority: 1,
  signal: -48,
  noise: -112,
  // (As the recorder writes the NAC in a path: three hex digits.)
  nac: "293",
  color_code: -1,
  ran: -1,
  system_type: "p25",
  voice_mode: "p25",
};

const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/** strftime as filename.rs does it, for `d` (local, or UTC). */
function strftime(fmt: string, d: Date, utc: boolean): string {
  if (fmt === "iso") return strftime("%Y-%m-%dT%H:%M:%S", d, utc) + (utc ? "Z" : "");
  if (fmt === "iso_ms") return strftime("%Y-%m-%dT%H:%M:%S.%f", d, utc) + (utc ? "Z" : "");
  const g = utc
    ? { y: d.getUTCFullYear(), mo: d.getUTCMonth(), d: d.getUTCDate(), h: d.getUTCHours(), mi: d.getUTCMinutes(), s: d.getUTCSeconds(), ms: d.getUTCMilliseconds(), wd: d.getUTCDay() }
    : { y: d.getFullYear(), mo: d.getMonth(), d: d.getDate(), h: d.getHours(), mi: d.getMinutes(), s: d.getSeconds(), ms: d.getMilliseconds(), wd: d.getDay() };
  const jan1 = utc ? Date.UTC(g.y, 0, 1) : new Date(g.y, 0, 1).getTime();
  const yday = Math.floor(((utc ? Date.UTC(g.y, g.mo, g.d) : new Date(g.y, g.mo, g.d).getTime()) - jan1) / 86_400_000) + 1;
  const off = utc ? 0 : -d.getTimezoneOffset();
  let out = "";
  for (let i = 0; i < fmt.length; i++) {
    if (fmt[i] !== "%") {
      out += fmt[i];
      continue;
    }
    let c = fmt[++i];
    const bare = c === "-";
    if (bare) c = fmt[++i];
    const p = (v: number, n = 2) => (bare ? String(v) : String(v).padStart(n, "0"));
    const v: Record<string, () => string> = {
      Y: () => String(g.y),
      y: () => p(g.y % 100),
      m: () => p(g.mo + 1),
      d: () => p(g.d),
      e: () => (bare ? String(g.d) : String(g.d).padStart(2, " ")),
      H: () => p(g.h),
      I: () => p(g.h % 12 || 12),
      p: () => (g.h < 12 ? "AM" : "PM"),
      M: () => p(g.mi),
      S: () => p(g.s),
      f: () => p(g.ms, 3),
      j: () => p(yday, 3),
      a: () => DAYS[g.wd].slice(0, 3),
      A: () => DAYS[g.wd],
      b: () => MONTHS[g.mo].slice(0, 3),
      h: () => MONTHS[g.mo].slice(0, 3),
      B: () => MONTHS[g.mo],
      F: () => `${g.y}-${p(g.mo + 1)}-${p(g.d)}`,
      T: () => `${p(g.h)}:${p(g.mi)}:${p(g.s)}`,
      s: () => String(Math.floor(d.getTime() / 1000)),
      z: () => `${off < 0 ? "-" : "+"}${String(Math.floor(Math.abs(off) / 60)).padStart(2, "0")}${String(Math.abs(off) % 60).padStart(2, "0")}`,
      Z: () => (utc ? "UTC" : ""),
      "%": () => "%",
    };
    out += c === undefined ? "%" : (v[c]?.() ?? `%${bare ? "-" : ""}${c}`);
  }
  return out;
}

const clean = (s: string) => s.trim().replace(/[\\/:*?"<>|\s]/g, "_");
const cleanTime = (s: string) => s.replace(/:/g, "-").replace(/[\\*?"<>|]/g, "_");

/** One piece of the sample call, as the recorder would write it. */
export function pieceSample(p: Piece, when: Date): string {
  if (p.kind === "sep") return "/";
  if (p.kind === "text") return p.text;
  if (p.kind === "time") return cleanTime(strftime(p.fmt, when, p.utc));
  const c = SAMPLE_CALL as Record<string, string | number>;
  switch (p.name) {
    case "talkgroup":
    case "talkgroup_display":
      return String(c.talkgroup);
    case "freq_mhz":
      return formatMhz(c.freq as number, 4);
    case "epoch":
      return String(Math.floor(when.getTime() / 1000));
    default:
      return p.name in c ? (typeof c[p.name] === "string" ? clean(c[p.name] as string) : String(c[p.name])) : `{${p.name}}`;
  }
}

/** Where the sample call would go: its folders and its file name, as filename.rs tidies them. */
export function samplePath(pieces: Piece[], when: Date): string[] {
  const path = pieces.map((p) => pieceSample(p, when)).join("");
  const parts = path.split(/[/\\]/).map((s) => s.trim()).filter((s) => s && s !== "." && s !== "..");
  if (!parts.length) parts.push("call");
  parts[parts.length - 1] += `-call_${SAMPLE_CALL.call_num}`;
  return parts;
}
