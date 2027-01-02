// What happened lately: the recorder's events (crates/trunk-app/src/stats/events.rs) as rows, a
// problem's start and its end one row, in its words (problemText). What's going on now is the
// recorder's problems list, not the feed. The Overview's Lately, a system's on its Radio system
// page, and the Events page: every event kept, filtered, and saved as CSV.

import { useMemo, useState } from "react";
import { clearEvents, downloadText, listEvents, problemEvent, setView, snapshot, useApp, VIEW_LABEL, type AppState, type View } from "../controller.ts";
import { Card, Choice, Figs, Light } from "../charts.tsx";
import { ago, clockAt, csvFile, dur, isoAt, ms } from "../fmt.ts";
import type { Config, MonitorEvent, Problem, ProblemEvent, ProblemWhat, WatchersEvent } from "../protocol.ts";
import { parseLabel } from "../rules.ts";
import { copyTitle } from "../pluginSettings.ts";
import { dashSystems, folderFailing, folderWhy, OUT_OF_BAND, PROBLEM_LIGHT, problems, problemText, sameProblem, systemOfAbout, type Place } from "./data.ts";
import { TableWrap } from "../scrollRow.tsx";

// ── an event in words ────────────────────────────────────────────────────────

/** What a problem's event is about, as the feed names it before the problem's words ("dcfd site south: ", "Source 2 (roof): "): what it was called then, as the event has it; none for the computer's own, whose words say. */
function aboutName(e: ProblemEvent): string {
  const a = e.problem.about;
  switch (a.of) {
    case "source":
      return `${e.title ?? `Source ${a.id}`}: `;
    case "site":
      return `${e.system ?? "A site"}${e.site ? ` site ${e.site}` : ""}: `;
    case "system":
      return `${e.system ?? "A system"}: `;
    case "plugin": {
      // (By the copy's label: a plugin's id for its first copy, `id#N` for copy N.)
      const { id, copy } = parseLabel(a.id);
      const s = snapshot();
      return `${copyTitle(s.config, id, s.plugins?.plugins.find((x) => x.id === id)?.manifest?.name ?? id, copy)}: `;
    }
    default:
      return "";
  }
}

export function eventText(e: MonitorEvent): string {
  switch (e.kind) {
    case "tgFirstSeen":
      return `${e.system}: new talkgroup ${e.alphaTag || e.talkgroup}`;
    case "unitFirstSeen":
      return `${e.system}: new radio ${e.alias || e.unit}`;
    case "tonePattern":
      return `${e.system}: ${e.signals?.length ? `${e.signals.join(", ")} (${e.text})` : e.text} on talkgroup ${e.alphaTag || e.talkgroup}`;
    case "problem":
      return `${aboutName(e)}${problemText(snapshot(), e.problem)}`;
    case "problemGone":
      return `${aboutName(e)}Cleared · ${problemText(snapshot(), e.problem)}`;
    case "spoolFull":
      return `RAM spool full: ${e.calls} call${e.calls === 1 ? "" : "s"} to the recordings folder`;
    case "clockStep":
      return e.byMs > 0 ? `Clock jumped ${ms(e.byMs)} forward` : `Clock set back ${ms(e.byMs)}`;
    case "alert":
      return `${e.title}${e.text ? ` · ${e.text}` : ""}`;
    default:
      return `${e.kind} (${e.system})`;
  }
}

/** The longer why behind an event, if any: its row's tooltip. */
function eventTip(e: MonitorEvent): string | undefined {
  switch (e.kind) {
    case "problem":
    case "problemGone": {
      const a = e.problem.about;
      // A source's radio, as it's called now (its label), else what it was called then; a folder still failing, what the system said and the fix.
      if (a.of === "source") return snapshot().sources.find((x) => x.id === a.id)?.label ?? e.title;
      const f = a.of === "folder" ? folderFailing(snapshot(), a.id) : undefined;
      return f && folderWhy(f);
    }
    case "clockStep":
      return e.byMs > 0 ? "Its time service set it, or the computer slept" : undefined;
    case "alert":
      return [e.plugin, e.rule].filter(Boolean).join(" · ");
    default:
      return undefined;
  }
}

/** Where a problem is shown: a source's on RF, a site's and a system's left-off channels on Decode, a system's calls on its Radio system page (those out of band at their list), a plugin's on Plugins, the rest on Platform. */
export function problemAt(c: Config | null, p: Problem): Place {
  const a = p.about;
  const sys = systemOfAbout(c, a) ?? "";
  switch (a.of) {
    case "source":
      return ["rf"];
    case "site":
      return ["decode", sys];
    case "system":
      return p.what.kind === "decoderStopped" ? ["decode", sys] : p.what.kind === "outOfBand" ? ["radio", sys, OUT_OF_BAND] : ["radio", sys];
    case "plugin":
      return ["plugins"];
    default:
      return ["platform"];
  }
}

/** Where an event's thing is shown: its row opens it, and the Events page filters by its page. */
export function eventAt(e: MonitorEvent): Place {
  switch (e.kind) {
    case "tgFirstSeen":
      return ["radio", e.system, "tg", e.talkgroup];
    case "unitFirstSeen":
      return ["radio", e.system, "unit", e.unit];
    case "tonePattern":
      return ["radio", e.system];
    case "problem":
    case "problemGone":
      return problemAt(snapshot().config, e.problem);
    case "alert":
      return e.system && e.talkgroup !== undefined ? ["radio", e.system, "tg", e.talkgroup] : e.system ? ["radio", e.system] : ["plugins"];
    default:
      return ["platform"];
  }
}

/** The system (short name, as the config has it now) an event is of: a problem's by what it's about, by id; a one-off's as it names it. */
function eventSystem(c: Config | null, e: MonitorEvent): string | undefined {
  const p = problemEvent(e);
  if (p) return systemOfAbout(c, p.problem.about);
  return "system" in e ? e.system : undefined;
}

const open = (e: MonitorEvent) => () => setView(...eventAt(e));

// ── types ────────────────────────────────────────────────────────────────────

/** What an event is, for choosing which are listed: a problem's kind (its start and its end alike), else its own. */
export type EventType = ProblemWhat["kind"] | Exclude<MonitorEvent["kind"], ProblemEvent["kind"] | WatchersEvent["kind"]>;

export const eventType = (e: MonitorEvent): string => problemEvent(e)?.problem.what.kind ?? e.kind;

/** Every type, by the page it's about (eventAt), and what it's called; those called the same are one choice. */
export const EVENT_TYPES: Record<EventType, [page: View, label: string]> = {
  tgFirstSeen: ["radio", "New talkgroup"],
  unitFirstSeen: ["radio", "New radio"],
  tonePattern: ["radio", "Signal heard"],
  noRecorder: ["radio", "No free recorder"],
  outOfBand: ["radio", "Calls out of band"],
  noCodec: ["radio", "Speech codec missing"],
  updateFailing: ["radio", "Update or sharing failing"],
  controlLost: ["decode", "Control channel lost"],
  controlPoor: ["decode", "Control messages lost"],
  underUsual: ["decode", "Under usual rate"],
  noControlChannel: ["decode", "No control channel"],
  otherSystem: ["decode", "Another system's channel"],
  controlElsewhere: ["decode", "Control channel elsewhere"],
  decoderStopped: ["decode", "Decoding stopped"],
  dropping: ["rf", "Dropping samples"],
  radioError: ["rf", "Radio error"],
  clipping: ["rf", "Gain too high"],
  fullScale: ["rf", "Gain too high"],
  gainLow: ["rf", "Gain may be low"],
  ppmOff: ["rf", "Frequency off"],
  rateOff: ["rf", "Sample rate off"],
  alert: ["plugins", "Alerts"],
  pluginProblem: ["plugins", "Can't run"],
  pluginState: ["plugins", "Plugin's own status"],
  serviceDown: ["plugins", "Service not answering"],
  callsFailing: ["plugins", "Calls failing"],
  callsUnreported: ["plugins", "Calls unreported"],
  unwritable: ["platform", "Can't write files"],
  diskFull: ["platform", "Disk full"],
  spoolFull: ["platform", "RAM spool filling"],
  spoolFilling: ["platform", "RAM spool filling"],
  spoolGone: ["platform", "RAM spool deleted"],
  spoolRemoved: ["platform", "RAM spool deleted"],
  memoryShort: ["platform", "Memory short"],
  cpuBusy: ["platform", "CPU busy"],
  hot: ["platform", "Running hot"],
  throttled: ["platform", "Pi throttled"],
  hostsDown: ["platform", "Hosts not answering"],
  clockOff: ["platform", "Clock off"],
  clockStep: ["platform", "Clock jumped"],
  noEncoder: ["platform", "No M4A encoder"],
  storeOff: ["platform", "Call store failing"],
  writerStopped: ["platform", "Call store failing"],
  writeFailed: ["platform", "Call store failing"],
  backupFailed: ["platform", "Backup failed"],
  retentionFailed: ["platform", "Clean-up failed"],
};

/** The pages events are about, in the navigation's order. */
const PAGES: View[] = ["radio", "decode", "rf", "plugins", "platform"];

/** Each page's choices: what it's called, and the types it is. */
const CHOICES = PAGES.map((page) => {
  const by = new Map<string, string[]>();
  for (const [kind, [at, label]] of Object.entries(EVENT_TYPES)) if (at === page) by.set(label, [...(by.get(label) ?? []), kind]);
  return { page, choices: [...by].map(([label, kinds]) => ({ label, kinds })) };
});

/** Which types of event are listed, in this browser: here, on the Overview and on each system's page. */
function EventTypes({ off }: { off: string[] }) {
  const on = (kinds: string[]) => !kinds.some((k) => off.includes(k));
  return (
    <Card title="Listed">
      {CHOICES.map(({ page, choices }) => {
        const all = choices.flatMap((x) => x.kinds);
        return (
          <div className="tg-system" key={page} role="group" aria-label={VIEW_LABEL[page]}>
            <label className="tg-system-head">
              <input type="checkbox" checked={on(all)} ref={(x) => void (x && (x.indeterminate = !on(all) && choices.some((c) => on(c.kinds))))} onChange={(e) => listEvents(all, e.target.checked)} />
              <b>{VIEW_LABEL[page]}</b>
            </label>
            <div className="tg-grid">
              {choices.map(({ label, kinds }) => (
                <label className="tg-cell" key={label}>
                  <input type="checkbox" checked={on(kinds)} onChange={(e) => listEvents(kinds, e.target.checked)} />
                  <span className="tg-cell-name">{label}</span>
                </label>
              ))}
            </div>
          </div>
        );
      })}
    </Card>
  );
}

// ── rows ─────────────────────────────────────────────────────────────────────

/** An event, or a trouble's episode: its start (`e`) and its end, if it ended; `at`, the latest of them. */
export interface EventRow {
  e: MonitorEvent;
  end?: MonitorEvent;
  at: number;
}

/** `events` as rows, the latest first: an episode's start and end one row (an end whose start is gone, a row of its own). */
export function eventRows(events: MonitorEvent[]): EventRow[] {
  const starts = new Map<number, EventRow>();
  const rows: EventRow[] = [];
  for (const e of events) {
    const p = problemEvent(e);
    const r = p?.episode !== undefined ? starts.get(p.episode) : undefined;
    if (r && p?.ends) {
      r.end = e;
      r.at = Math.max(r.at, e.t);
      continue;
    }
    const row: EventRow = { e, at: e.t };
    if (p?.episode !== undefined && !p.ends) starts.set(p.episode, row);
    rows.push(row);
  }
  return rows.sort((a, b) => b.at - a.at);
}

/** A row's problem's start (none: a one-off, or an end whose start is gone), and its end. */
const started = (r: EventRow) => (r.e.kind === "problem" ? r.e : undefined);
const ended = (r: EventRow) => (r.end && problemEvent(r.end)) || (r.e.kind === "problemGone" ? r.e : undefined);
/** When a row's trouble first started. */
const since = (r: EventRow) => started(r)?.sinceS ?? ended(r)?.sinceS ?? r.e.t;
/** How many times it started. */
const times = (r: EventRow) => ended(r)?.times ?? started(r)?.times ?? 1;

/** Whether a row's problem is going on: started, not ended, and on the recorder's list now (`s`); the feed is history, the list says what's going on. */
export function going(s: AppState, r: EventRow): boolean {
  const p = started(r);
  return !!p && p.episode !== undefined && !r.end && problems(s).some((x) => sameProblem(x, p.problem));
}

/** How long a row's trouble lasted and how often it came: "3 m", "×12 over 4 h", "going on"; none: a one-off. */
export function lasted(s: AppState, r: EventRow): string | null {
  const p = started(r);
  if (p?.episode === undefined) return null;
  const n = times(r);
  if (!r.end) return going(s, r) ? (n > 1 ? `×${n} · going on` : "going on") : null;
  const d = dur(r.end.t - since(r));
  return n > 1 ? `×${n} over ${d}` : d;
}

/** A row's light: its level's, as a problem's is (PROBLEM_LIGHT); an end of its own, clear. */
const lightOf = (e: MonitorEvent) => (e.kind === "problemGone" ? "ok" : PROBLEM_LIGHT[e.level]);

/** The problems going on now that count as trouble (warnings and errors), of the types listed, for "Going on". */
const troubles = (s: AppState) => problems(s).filter((p) => p.level !== "info" && !s.eventsOff.includes(p.what.kind));

/** `rows` as this browser lists them: the types it lists, since its Clear (what's still going on stays). */
export function listed(s: AppState, rows: EventRow[]): EventRow[] {
  const { eventsOff: off, eventsClearedS: cleared } = s;
  return rows.filter((r) => !off.includes(eventType(r.e)) && (cleared === null || r.at > cleared || going(s, r)));
}

/** A row's words in full: the event's, with when it ended. */
const rowTip = (r: EventRow) => [eventTip(r.e), r.end ? `Ended ${clockAt(r.end.t, true)}${times(r) > 1 ? `, started ${times(r)} times since ${clockAt(since(r))}` : ""}` : undefined].filter(Boolean).join(" · ") || undefined;

/** A row's key: its episode, when, and kind. */
const rowKey = (r: EventRow) => `${problemEvent(r.e)?.episode ?? ""}-${r.e.t}-${r.e.kind}`;

function Feed({ rows, empty }: { rows: EventRow[]; empty: string }) {
  const s = useApp();
  if (!rows.length) return <p className="empty">{empty}</p>;
  return (
    <ul className="feed">
      {rows.map((r) => {
        const l = lasted(s, r);
        return (
          <li key={rowKey(r)}>
            <button className="linkish feed-item" onClick={open(r.e)} title={rowTip(r)}>
              <Light level={lightOf(r.e)} />
              <span className="feed-text">{eventText(r.e)}</span>
              <span className={`small ${going(s, r) ? "" : "muted"}`}>{l ?? ""}</span>
              <span className="muted small">{ago(r.at)}</span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

// ── cards ────────────────────────────────────────────────────────────────────

/** The Overview's: the latest few, the rest on the Events page; "Going on", the problems the recorder has now. */
export function EventFeed({ events, limit = 12 }: { events: MonitorEvent[]; limit?: number }) {
  // (Made again as events come, not on every message the page re-renders for: up to 1500 kept.)
  const all = useMemo(() => eventRows(events), [events]);
  const s = useApp();
  const rows = listed(s, all);
  const on = troubles(s).length;
  return (
    <Card
      title="Lately"
      className="events"
      onTitle={() => setView("events")}
      actions={rows.length > 0 && <Figs inline items={[!!on && { k: "Going on", v: on, level: "warn" }, { k: "Kept", v: rows.length }]} />}
    >
      <Feed rows={rows.slice(0, limit)} empty="Nothing notable yet." />
    </Card>
  );
}

/** A system's (its problems and its sites', by id; new talkgroups and radios, signals): on its Radio system page (`system`, its short name). */
export function SystemEvents({ events, system, limit = 8 }: { events: MonitorEvent[]; system: string; limit?: number }) {
  const s = useApp();
  const c = s.config;
  const all = useMemo(() => eventRows(events.filter((e) => eventSystem(c, e) === system)), [events, c, system]);
  const rows = listed(s, all);
  return (
    <Card title={<>Events{rows.length > 0 && <span className="count">{rows.length}</span>}</>} onTitle={() => setView("events", system)}>
      <Feed rows={rows.slice(0, limit)} empty="Nothing notable yet." />
    </Card>
  );
}

// ── the page ─────────────────────────────────────────────────────────────────

type Show = "all" | "problems";

/** The rows as CSV: one line each, its start, end, level, page, system, words, seconds it lasted and times it started. */
export function eventsCsv(rows: EventRow[]): string {
  const c = snapshot().config;
  return csvFile(
    ["start", "end", "level", "page", "system", "event", "lasted_s", "times"],
    rows.map((r) => [isoAt(since(r)), r.end ? isoAt(r.end.t) : "", r.e.level, VIEW_LABEL[eventAt(r.e)[0]], eventSystem(c, r.e) ?? "", eventText(r.e), r.end ? Math.round(r.end.t - since(r)) : "", started(r)?.episode !== undefined ? times(r) : ""]),
  );
}

/** Rows the Events page lists at once (it's drawn again with every message: #449). */
const SHOWN = 300;

/** Every event the recorder keeps (in memory: since it started) of the types listed, filtered by kind, system and words; cleared; saved as CSV. */
export function EventsPage() {
  const s = useApp();
  const system = s.path[0] ?? "";
  const [show, setShow] = useState<Show>("all");
  const [page, setPage] = useState<View | "all">("all");
  const [q, setQ] = useState("");
  const [choosing, setChoosing] = useState(false);
  const systems = dashSystems(s).map((x) => x.name);
  const all = useMemo(() => eventRows(s.events), [s.events]);
  const words = q.trim().toLowerCase();
  const found = useMemo(
    () =>
      all.filter(
        (r) =>
          (show === "all" || r.e.level !== "info") &&
          (page === "all" || eventAt(r.e)[0] === page) &&
          (!system || eventSystem(s.config, r.e) === system) &&
          (!words || eventText(r.e).toLowerCase().includes(words)),
      ),
    [all, show, page, system, s.config, words],
  );
  const rows = listed(s, found);
  const off = CHOICES.flatMap((x) => x.choices).filter((x) => x.kinds.some((k) => s.eventsOff.includes(k))).length;
  const oldest = s.events.reduce((a, e) => Math.min(a, e.t), Infinity);
  // (Going on: the recorder's problems now, of the page and system shown.)
  const on = troubles(s).filter((p) => (page === "all" || problemAt(s.config, p)[0] === page) && (!system || systemOfAbout(s.config, p.about) === system)).length;
  return (
    <div className="page">
      <div className="row">
        <Figs inline items={[{ k: "Shown", v: rows.length }, !!on && { k: "Going on", v: on, level: "warn" }, Number.isFinite(oldest) && { k: "Since", v: clockAt(oldest), title: "Kept in memory: a restart starts over" }]} />
      </div>
      <div className="row filter-row">
        <Choice value={show} options={[{ v: "all", label: "All" }, { v: "problems", label: "Problems" }]} onChange={setShow} label="Show" />
        <Choice value={page} options={[{ v: "all" as const, label: "All" }, ...PAGES.map((v) => ({ v, label: VIEW_LABEL[v] }))]} onChange={setPage} label="About" />
        {systems.length > 0 && (
          <select className="search" value={system} onChange={(e) => setView("events", ...(e.target.value ? [e.target.value] : []))} aria-label="System">
            <option value="">Every system</option>
            {systems.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
        )}
        <input className="search" type="search" placeholder="Find…" value={q} onChange={(e) => setQ(e.target.value)} />
        <span className="spacer" />
        <button className="btn ghost small" aria-expanded={choosing} onClick={() => setChoosing(!choosing)} title="Which types of event are listed, in this browser">
          Types{off > 0 && ` · ${off} off`}
        </button>
        {s.eventsClearedS !== null && (
          <button className="btn ghost small" onClick={() => clearEvents(false)} title={`Cleared up to ${clockAt(s.eventsClearedS)}: list them again`}>
            Show cleared
          </button>
        )}
        <button className="btn ghost small" disabled={!s.events.length} onClick={() => clearEvents(true)} title="Leave the events so far out of this browser's lists; what's still going on stays">
          Clear
        </button>
        <button className="btn ghost small" disabled={!rows.length} onClick={() => downloadText(`events${system ? `-${system}` : ""}.csv`, eventsCsv(rows))} title="These events, as a CSV file">
          Download CSV
        </button>
      </div>
      {choosing && <EventTypes off={s.eventsOff} />}
      <Card title={null}>
        {rows.length === 0 ? (
          <p className="empty">{all.length ? "None like that." : "Nothing notable yet."}</p>
        ) : (
          <TableWrap>
            <table className="calls clickable-rows events-table">
              <thead>
                <tr>
                  <th>When</th>
                  <th />
                  <th>What</th>
                  <th>Lasted</th>
                </tr>
              </thead>
              <tbody>
                {rows.slice(0, SHOWN).map((r) => (
                  <tr key={rowKey(r)} onClick={open(r.e)} title={rowTip(r)}>
                    <td className="mono nowrap">{clockAt(since(r), true)}</td>
                    <td>
                      <Light level={lightOf(r.e)} />
                    </td>
                    <td>{eventText(r.e)}</td>
                    <td className={`nowrap ${going(s, r) ? "" : "muted"}`}>{lasted(s, r) ?? ""}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </TableWrap>
        )}
        {rows.length > SHOWN && (
          <p className="muted small">
            The latest {SHOWN} of {rows.length} shown: Find narrows them, the CSV has them all.
          </p>
        )}
      </Card>
    </div>
  );
}
