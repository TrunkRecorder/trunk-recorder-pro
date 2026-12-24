// Which talkgroups: every one, only some (less any excepted), or all but some (the plugin
// SDK's `Talkgroups`, protocol.ts `TalkgroupPick`). One control and one rule for switching
// between them wherever talkgroups are picked: a system's recorded talkgroups (Setup → the
// system's card) and a plugin delay rule's (Delays.tsx). Entries are numbers, ranges and
// patterns; whether one is a talkgroup, and which talkgroups a pick takes, are the
// recorder's own answers (rules.ts → the SDK's filter), never worked out here.
//
// A list is its entries as chips over a search box. The box finds the talkgroup file's rows
// by number or by any of their names, in a list under it (a thousand rows scroll; a click
// ticks one); a range or pattern typed there shows the rows it takes before it's added.

import { useMemo, useState } from "react";
import { Fig } from "./charts.tsx";
import { talkgroupsPicked } from "./rules.ts";
import { talkgroupList, talkgroupProblem } from "./fieldText.ts";
import type { Talkgroup, TalkgroupMode, TalkgroupPick } from "./protocol.ts";

export type { TalkgroupMode };

/** The choices, as they're offered. */
export const TALKGROUP_MODES: { mode: TalkgroupMode; label: string }[] = [
  { mode: "all", label: "Every talkgroup" },
  { mode: "only", label: "Only these" },
  { mode: "allBut", label: "All but these" },
];

/**
 * `p` switched to `to`. What was typed carries over: only 1001 becomes all but 1001, and back.
 * A list the new choice doesn't use is kept (the SDK keeps it, unused), so choosing back finds it.
 */
export function pickMode(p: TalkgroupPick, to: TalkgroupMode): TalkgroupPick {
  const from = p.talkgroupMode ?? "all";
  const [allow, deny] = [p.talkgroupAllow ?? [], p.talkgroupDeny ?? []];
  if (from === "only" && to === "allBut" && allow.length) return { talkgroupMode: to, talkgroupDeny: allow };
  if (from === "allBut" && to === "only" && deny.length) return { talkgroupMode: to, talkgroupAllow: deny };
  return { ...p, talkgroupMode: to };
}

/** `p` as saved: nothing for every talkgroup with no lists kept, no empty lists. */
export function savedPick(p: TalkgroupPick): TalkgroupPick | undefined {
  const out: TalkgroupPick = {};
  if (p.talkgroupMode && p.talkgroupMode !== "all") out.talkgroupMode = p.talkgroupMode;
  if (p.talkgroupAllow?.length) out.talkgroupAllow = p.talkgroupAllow;
  if (p.talkgroupDeny?.length) out.talkgroupDeny = p.talkgroupDeny;
  return Object.keys(out).length ? out : undefined;
}

/** A file row's name, for a chip or a row of the list. */
const nameOf = (t: Talkgroup) => t.alphaTag || t.description || "";

/** Rows of the list drawn at once: more than these, and typing narrows them. */
const ROWS_SHOWN = 200;

/** What's typed reads as entries (numbers, ranges, patterns), not as a name to look for. */
const ENTRY_TEXT = /^[\d?*\s,;-]+$/;

/** The file's rows `entries` take, by the recorder's own match. */
function taken(entries: string[], names: Talkgroup[]): Talkgroup[] {
  if (!entries.length || !names.length) return [];
  const { picked } = talkgroupsPicked({ talkgroupMode: "only", talkgroupAllow: entries }, names.map((t) => t.number));
  return names.filter((_, i) => picked[i]);
}

/** The file's rows that `typed` finds: a number by how it starts, anything else in any of a row's names. */
function found(typed: string, names: Talkgroup[]): Talkgroup[] {
  const q = typed.trim().toLowerCase();
  if (!q) return names;
  if (/^\d+$/.test(q)) return names.filter((t) => String(t.number).startsWith(q)).sort((a, b) => Number(String(b.number) === q) - Number(String(a.number) === q));
  return names.filter((t) => [t.alphaTag, t.description, t.tag, t.category].some((x) => x.toLowerCase().includes(q)));
}

/**
 * A list of talkgroups: each entry a chip with its name from the talkgroup file (a number) or how
 * many of the file's it takes (a range or pattern), ✕ to take it out; and a search box that finds
 * the file's talkgroups by number or name in a list under it, where a click adds or removes one.
 * A range or pattern typed there lists what it takes before Enter adds it.
 */
export function TalkgroupEntries(props: { label: string; value: string[]; names: Talkgroup[]; placeholder: string; empty?: string; onChange: (v: string[]) => void }) {
  const { value, names, onChange } = props;
  const [typed, setTyped] = useState("");
  const [open, setOpen] = useState(false);
  const asEntries = ENTRY_TEXT.test(typed) && /[?*-]|[\s,;]\S/.test(typed.trim());
  const entries = ENTRY_TEXT.test(typed) ? talkgroupList.parse(typed) : [];
  const problem = entries.length ? talkgroupProblem(entries) : null;
  // The rows the list as it stands takes: each ticked, and by which entry.
  const inList = useMemo(() => new Set(taken(value, names).map((t) => t.number)), [value, names]);
  // What's typed finds (a name, the start of a number), or would take (a range, a pattern).
  const rows = useMemo(() => (asEntries ? (problem ? [] : taken(entries, names)) : found(typed, names)), [typed, names, asEntries, problem]);
  const add = (list: string[]) => {
    const more = list.filter((e) => !value.includes(e));
    if (more.length) onChange([...value, ...more]);
    setTyped("");
  };
  const addTyped = () => {
    if (entries.length && !problem) add(entries);
  };
  const toggle = (t: Talkgroup) => {
    const e = String(t.number);
    if (value.includes(e)) onChange(value.filter((x) => x !== e));
    else if (!inList.has(t.number)) onChange([...value, e]);
  };
  const described = (e: string) => {
    if (/^\d+$/.test(e)) return { text: nameOf(names.find((t) => String(t.number) === e) ?? ({} as Talkgroup)) || "", title: undefined };
    if (!names.length) return { text: "", title: undefined };
    const hit = taken([e], names);
    return { text: `${hit.length} match`, title: hit.slice(0, 12).map((t) => `${t.number} ${nameOf(t)}`).join("\n") + (hit.length > 12 ? `\n… ${hit.length - 12} more` : "") };
  };
  const fresh = rows.filter((t) => !inList.has(t.number));
  const showList = open && (names.length > 0 || asEntries);
  return (
    <div
      className="tg-pick-list"
      onBlur={(e) => {
        if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
        // (Left with numbers typed: they're kept, as any field keeps what's typed.)
        addTyped();
        setOpen(false);
      }}
    >
      <span className="field-label">{props.label}</span>
      <div className="tg-pick-chips" role="list" aria-label={props.label}>
        {value.map((e) => {
          const about = described(e);
          return (
            <span key={e} className="chip tg-pick-chip" role="listitem" title={about.title}>
              <span className="mono">{e}</span>
              {about.text && <span className="muted">{about.text}</span>}
              <button type="button" className="linkish" aria-label={`Remove ${e}`} onClick={() => onChange(value.filter((x) => x !== e))}>
                ✕
              </button>
            </span>
          );
        })}
        {!value.length && <span className="tg-pick-none">{props.empty ?? "None yet"}</span>}
      </div>
      <div className="tg-pick-find">
        <svg viewBox="0 0 16 16" aria-hidden="true">
          <circle cx="7" cy="7" r="4.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
          <path d="M10.5 10.5 14 14" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
        <input
          className="tg-pick-add"
          aria-label={`Add to ${props.label}`}
          aria-expanded={showList}
          value={typed}
          placeholder={names.length ? `Search ${names.length.toLocaleString("en-US")} talkgroups by name or number, or type ${props.placeholder}` : `Type ${props.placeholder}`}
          onFocus={() => setOpen(true)}
          onChange={(e) => {
            setTyped(e.target.value);
            setOpen(true);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              // A number, range or pattern is added as typed; a name that finds one talkgroup adds it.
              if (entries.length) addTyped();
              else if (fresh.length === 1) add([String(fresh[0].number)]);
            } else if (e.key === "Escape") {
              setTyped("");
              setOpen(false);
            }
          }}
        />
        {showList && (
          <button type="button" className="linkish tg-pick-done" onClick={() => setOpen(false)}>
            Done
          </button>
        )}
      </div>
      {showList && (
        // (tabIndex: a click in the list, its scrollbar too, keeps the box open; see onBlur.)
        <div className="tg-pick-results" tabIndex={-1}>
          <div className="tg-pick-results-head">
            {asEntries ? (
              problem ? (
                <span className="bad-text">{problem}</span>
              ) : (
                <>
                  <span>
                    <span className="mono">{talkgroupList.format(entries)}</span> <Fig v={rows.length} u={names.length ? (rows.length === 1 ? "talkgroup in the file" : "talkgroups in the file") : "no talkgroup file to check"} />
                  </span>
                  <button type="button" className="btn small" onClick={addTyped}>
                    Add {talkgroupList.format(entries)}
                  </button>
                </>
              )
            ) : (
              <>
                <Fig v={rows.length.toLocaleString("en-US")} u={typed.trim() ? (rows.length === 1 ? "match" : "matches") : "talkgroups"} />
                {typed.trim() && fresh.length > 1 && (
                  <button type="button" className="btn small" onClick={() => add(fresh.map((t) => String(t.number)))}>
                    Add all {fresh.length}
                  </button>
                )}
              </>
            )}
          </div>
          {rows.length > 0 && (
            <ul className="tg-pick-rows" role="listbox" aria-label="Talkgroups in the file" aria-multiselectable="true">
              {rows.slice(0, ROWS_SHOWN).map((t) => {
                const own = value.includes(String(t.number));
                const on = own || inList.has(t.number);
                return (
                  <li key={t.number} role="option" aria-selected={on} className={`${on ? "on" : ""}${on && !own ? " by-pattern" : ""}`} title={on && !own ? "A range or pattern in the list takes it" : undefined} onClick={() => toggle(t)}>
                    <span className="tg-pick-tick" aria-hidden="true">
                      {on ? "✓" : ""}
                    </span>
                    <span className="mono tg-pick-num">{t.number}</span>
                    <span className="tg-pick-name">
                      <b>{t.alphaTag || "—"}</b>
                      {t.description && t.description !== t.alphaTag && <span className="muted">{t.description}</span>}
                    </span>
                    <span className="muted tg-pick-cat">{t.category || t.tag}</span>
                  </li>
                );
              })}
            </ul>
          )}
          {rows.length > ROWS_SHOWN && <div className="tg-pick-more">{(rows.length - ROWS_SHOWN).toLocaleString("en-US")} more: type to narrow</div>}
        </div>
      )}
      {problem && !showList && <span className="field-hint bad-text">{problem}</span>}
    </div>
  );
}

/**
 * Which talkgroups something takes (`value`; left out: every one): the choice, its lists, and,
 * with the talkgroup file's rows (`names`), how many of them it takes, by the recorder's own match.
 */
export function TalkgroupPicker(props: { label: string; value: TalkgroupPick | undefined; names: Talkgroup[]; onChange: (v: TalkgroupPick | undefined) => void }) {
  const p = props.value ?? {};
  const mode = p.talkgroupMode ?? "all";
  const set = (next: TalkgroupPick) => props.onChange(savedPick(next));
  const listed = props.names.filter((t) => !t.ignore);
  const result = mode === "all" ? null : talkgroupsPicked(p, listed.map((t) => t.number));
  const taken = result?.picked.filter(Boolean).length ?? listed.length;
  // "Only these" with nothing listed yet isn't a mistake to shout about: the list says what to do.
  const unlisted = mode === "only" && !(p.talkgroupAllow ?? []).length;
  // Exceptions to "Only these" (1000-1099, but not 1050) are rare: offered, and shown once there are some.
  const [excepting, setExcepting] = useState(false);
  const exceptions = (p.talkgroupDeny ?? []).length > 0 || excepting;
  return (
    <div className="field wide tg-pick">
      <div className="row tg-pick-top">
        <div className="seg small" role="radiogroup" aria-label={props.label}>
          {TALKGROUP_MODES.map((m) => (
            <button key={m.mode} type="button" role="radio" aria-checked={mode === m.mode} className={mode === m.mode ? "on" : ""} onClick={() => set(pickMode(p, m.mode))}>
              {m.label}
            </button>
          ))}
        </div>
        {listed.length > 0 && !result?.problem && (
          <span className="tg-pick-count" title={mode === "all" ? undefined : "Of the talkgroup file's. Talkgroups not in the file go by the same rule"}>
            <Fig v={taken.toLocaleString("en-US")} u={`of ${listed.length.toLocaleString("en-US")} in the file`} />
            {mode !== "all" && <Fig v={(listed.length - taken).toLocaleString("en-US")} u="left out" />}
          </span>
        )}
      </div>
      {mode === "only" && (
        <TalkgroupEntries label="Only these" value={p.talkgroupAllow ?? []} names={props.names} placeholder="101, 1000-1099, 507*" empty="None yet: add the talkgroups below" onChange={(v) => set({ ...p, talkgroupAllow: v })} />
      )}
      {mode === "only" && !exceptions && (
        <button type="button" className="linkish tg-pick-except" onClick={() => setExcepting(true)}>
          + Leave some of these out
        </button>
      )}
      {(mode === "allBut" || (mode === "only" && exceptions)) && (
        <TalkgroupEntries
          label={mode === "only" ? "Except these" : "All but these"}
          value={p.talkgroupDeny ?? []}
          names={props.names}
          placeholder={mode === "only" ? "1050, 10??" : "2????, 20000-29999"}
          empty={mode === "only" ? "None" : "None yet: every talkgroup until some are added"}
          onChange={(v) => set({ ...p, talkgroupDeny: v })}
        />
      )}
      {mode !== "all" && <span className="field-hint">Ranges like 1000-1099 · patterns like 2???? (? one digit, * any)</span>}
      {result?.problem && !unlisted && <span className="field-hint bad-text">{result.problem}</span>}
      {mode === "all" && !listed.length && <span className="field-hint">Every talkgroup it hears</span>}
    </div>
  );
}
