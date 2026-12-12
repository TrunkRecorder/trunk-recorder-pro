// Which talkgroups: every one, only some (less any excepted), or all but some (the plugin
// SDK's `Talkgroups`, protocol.ts `TalkgroupPick`). One control and one rule for switching
// between them wherever talkgroups are picked: a system's recorded talkgroups (Setup → the
// system's card) and a plugin delay rule's (Delays.tsx). Entries are numbers, ranges and
// patterns; whether one is a talkgroup, and which talkgroups a pick takes, are the
// recorder's own answers (rules.ts → the SDK's filter), never worked out here.

import { useState } from "react";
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

/** A file row's name, for a chip or a suggestion. */
const nameOf = (t: Talkgroup) => t.alphaTag || t.description || "";

/**
 * A list of talkgroups as chips: each entry with its name from the talkgroup file (a number) or how
 * many of the file's it takes (a range or pattern), ✕ to take it out, and a box to add more, with
 * the file's talkgroups suggested by number and name.
 */
export function TalkgroupEntries(props: { label: string; value: string[]; names: Talkgroup[]; placeholder: string; onChange: (v: string[]) => void }) {
  const { value, names, onChange } = props;
  const [typed, setTyped] = useState("");
  const listId = `tgs-${props.label.replace(/\W+/g, "-").toLowerCase()}`;
  const numbers = names.map((t) => t.number);
  // A suggestion picked from the list reads "101 · Fire Dispatch": its number is what's added.
  const entries = talkgroupList.parse(typed.replace(/\s+·.*$/, ""));
  const problem = typed.trim() ? talkgroupProblem(entries) : null;
  const add = () => {
    if (!entries.length || problem) return;
    onChange([...value, ...entries.filter((e) => !value.includes(e))]);
    setTyped("");
  };
  const described = (e: string) => {
    const row = /^\d+$/.test(e) ? names.find((t) => String(t.number) === e) : undefined;
    if (row) return nameOf(row);
    if (/^\d+$/.test(e) || !names.length) return "";
    const n = talkgroupsPicked({ talkgroupMode: "only", talkgroupAllow: [e] }, numbers).picked.filter(Boolean).length;
    return `${n} in the file`;
  };
  return (
    <div className="tg-pick-list">
      <span className="field-label">{props.label}</span>
      <div className="tg-pick-chips" role="list" aria-label={props.label}>
        {value.map((e) => {
          const about = described(e);
          return (
            <span key={e} className="chip tg-pick-chip" role="listitem">
              <span className="mono">{e}</span>
              {about && <span className="muted">{about}</span>}
              <button type="button" className="linkish" aria-label={`Remove ${e}`} onClick={() => onChange(value.filter((x) => x !== e))}>
                ✕
              </button>
            </span>
          );
        })}
        <input
          className="mono tg-pick-add"
          aria-label={`Add to ${props.label}`}
          list={names.length ? listId : undefined}
          value={typed}
          placeholder={value.length ? "Add…" : props.placeholder}
          onChange={(e) => setTyped(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === ",") {
              e.preventDefault();
              add();
            } else if (e.key === "Backspace" && !typed && value.length) onChange(value.slice(0, -1));
          }}
          onBlur={add}
        />
        {names.length > 0 && (
          <datalist id={listId}>
            {names.map((t) => (
              <option key={t.number} value={nameOf(t) ? `${t.number} · ${nameOf(t)}` : String(t.number)} />
            ))}
          </datalist>
        )}
      </div>
      <span className={`field-hint${problem ? " bad-text" : ""}`}>{problem ?? "Numbers, ranges like 1000-1099, patterns like 2???? (? one digit, * any)"}</span>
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
  return (
    <div className="field wide tg-pick">
      <div className="seg small" role="radiogroup" aria-label={props.label}>
        {TALKGROUP_MODES.map((m) => (
          <button key={m.mode} type="button" role="radio" aria-checked={mode === m.mode} className={mode === m.mode ? "on" : ""} onClick={() => set(pickMode(p, m.mode))}>
            {m.label}
          </button>
        ))}
      </div>
      {mode === "only" && (
        <TalkgroupEntries label="Only these" value={p.talkgroupAllow ?? []} names={props.names} placeholder="101, 1000-1099, 507*" onChange={(v) => set({ ...p, talkgroupAllow: v })} />
      )}
      {mode !== "all" && (
        <TalkgroupEntries
          label={mode === "only" ? "Except these" : "All but these"}
          value={p.talkgroupDeny ?? []}
          names={props.names}
          placeholder={mode === "only" ? "none" : "2????, 20000-29999"}
          onChange={(v) => set({ ...p, talkgroupDeny: v })}
        />
      )}
      <span className={`field-hint${result?.problem ? " bad-text" : ""}`}>
        {result?.problem
          ? result.problem
          : listed.length
            ? `${taken} of the file's ${listed.length} talkgroups${mode === "all" ? "" : `; ${listed.length - taken} left out`}. Talkgroups not in the file go by the same rule.`
            : mode === "all"
              ? "Every talkgroup it hears"
              : "Talkgroups heard go by this rule, in the file or not"}
      </span>
    </div>
  );
}
