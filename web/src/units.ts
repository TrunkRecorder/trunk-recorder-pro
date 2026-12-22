// A system's radios' names: its own (Trunk Recorder's unitTagsFile, kept as
// rows beside the config and read, written and edited by the recorder's own
// code through rules.ts), and the talker aliases heard, as the recorder saves
// them — Trunk Recorder's unitTagsOTA CSV (crates/trunk-core/src/trunk/units.rs):
// headerless, unitID,alias,source,timestamp,WACN,SYS,talkgroup; the newest line wins.

import { systemOf, type CallEntry, type Origin, type UnitName } from "./protocol.ts";
import { unitNamesEdit, unitNamesFromCsv, unitNamesToCsv, type UnitNamesFileReport } from "./rules.ts";
import { splitCsvLine } from "./talkgroups.ts";

/** Unit ID → alias. */
export type UnitAliases = Record<number, string>;

/** Each system's radios whose IDs came in MDC1200 (by short name, then unit ID). */
export type MdcUnits = Record<string, Record<number, true>>;

/** `mdc` with the MDC1200 radios of `calls` (their `srcList`'s `signal_system`); `mdc` itself when there are none new. */
export function mdcHeard(mdc: MdcUnits, calls: CallEntry[]): MdcUnits {
  let out = mdc;
  for (const c of calls) {
    const system = systemOf(c);
    for (const x of c.record.srcList ?? []) {
      if (x.signal_system !== "MDC1200" || out[system]?.[x.src]) continue;
      if (out === mdc) out = { ...mdc };
      out[system] = { ...out[system], [x.src]: true };
    }
  }
  return out;
}

/** A radio's ID as shown: an MDC1200 one in hex, 4 digits, as radios are programmed (7187 → "1C13"); any other in decimal. */
export function unitIdText(mdc: Record<number, true> | undefined, id: number): string {
  return mdc?.[id] ? id.toString(16).toUpperCase().padStart(4, "0") : String(id);
}

/** Whether a radio's ID matches `filter` (lower case) as typed: its decimal, or the hex it's shown in (with or without 0x). */
export function unitIdMatches(mdc: Record<number, true> | undefined, id: number, filter: string): boolean {
  return String(id).includes(filter) || (!!mdc?.[id] && unitIdText(mdc, id).toLowerCase().includes(filter.replace(/^0x/, "")));
}

/** A radio: its ID on system `system` (none: on any system). */
export interface RadioRef {
  system?: string;
  unit: number;
}

/** A radio's key among others ("dcfd:1234"; on any system ":1234"). */
export const radioKey = (r: RadioRef) => `${r.system ?? ""}:${r.unit}`;

/** Radios a name may stand for that are looked up at once at most (more: type more of it). */
export const RADIOS_NAMED_MAX = 8;

/**
 * The radios text `f` (trimmed, lower case) names, to look their calls up in the call store: an ID typed whole (its
 * decimal on any system, or the hex an MDC1200 radio is shown in, with or without 0x), or, from 3 letters, each radio
 * whose own name (`names`, not a pattern's: those name too many to list) or talker alias heard (`aliases`) holds it.
 * More than `max`: none, and how many (`over`).
 */
export function radiosNamed(f: string, names: Record<string, UnitName[]>, aliases: Record<string, UnitAliases>, mdc: MdcUnits, max = RADIOS_NAMED_MAX): { radios: RadioRef[]; over: number } {
  const out = new Map<string, RadioRef>();
  const add = (r: RadioRef) => out.set(radioKey(r), r);
  if (/^\d+$/.test(f)) add({ unit: Number(f) });
  const hex = /^(0x)?([0-9a-f]+)$/.exec(f);
  if (hex) for (const [system, heard] of Object.entries(mdc)) if (heard[parseInt(hex[2], 16)]) add({ system, unit: parseInt(hex[2], 16) });
  if (f.length >= 3) {
    for (const [system, rows] of Object.entries(names)) for (const r of rows) if (!isPattern(r) && r.name.toLowerCase().includes(f)) add({ system, unit: Number(r.unit) });
    for (const [system, heard] of Object.entries(aliases)) for (const [unit, alias] of Object.entries(heard)) if (alias.toLowerCase().includes(f)) add({ system, unit: Number(unit) });
  }
  const radios = [...out.values()].filter((r) => Number.isSafeInteger(r.unit) && r.unit > 0);
  return radios.length > max ? { radios: [], over: radios.length } : { radios, over: 0 };
}

/** A unit names file (Trunk Recorder's unitTagsFile) read as the recorder reads one. */
export function readUnitNamesFile(text: string): UnitNamesFileReport {
  return unitNamesFromCsv(text);
}

/** Radio names as a unit names file to download. */
export function unitNamesFileText(rows: UnitName[]): string {
  return unitNamesToCsv(rows);
}

/** `rows` with radio `unit` named `name` by `origin` ("": its own name taken out; its own row wins over the patterns): the recorder's own edit. */
export function withUnitName(rows: UnitName[], unit: number, name: string, origin: Origin): UnitName[] {
  return unitNamesEdit(rows, unit, name, origin);
}

/** Radio `unit`'s own row of `rows` (not a pattern's). */
export function ownUnitName(rows: UnitName[] | undefined, unit: number): UnitName | undefined {
  return rows?.find((r) => r.unit === String(unit));
}

/** A row naming many radios (a range, a pattern of digits or a regular expression), not one radio's ID (UnitNameRow::is_pattern). */
export const isPattern = (r: UnitName) => !/^\d+$/.test(r.unit);

export function parseUnitsCsv(text: string): UnitAliases {
  const out: UnitAliases = {};
  const when: Record<number, number> = {};
  for (const line of text.split(/\r?\n/)) {
    if (!line.trim() || line.trim().startsWith("#")) continue;
    const [id, alias, , ts] = splitCsvLine(line);
    const unit = Number.parseInt(id ?? "", 10);
    const t = Number.parseInt(ts ?? "", 10) || 0;
    if (!Number.isFinite(unit) || !alias || (when[unit] ?? -1) > t) continue;
    out[unit] = alias;
    when[unit] = t;
  }
  return out;
}
