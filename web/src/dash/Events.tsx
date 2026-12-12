// What happened lately: the recorder's events (crates/trunk-app/src/stats/events.rs) as rows, a
// trouble's start and its end one row. The Overview's Lately, a system's on its Radio system page,
// and the Events page: every event kept, filtered, and saved as CSV.

import { useState } from "react";
import { formatMhz } from "../config.ts";
import { downloadText, setView, snapshot, useApp, VIEW_LABEL, type View } from "../controller.ts";
import { Card, Choice, Figs, Light } from "../charts.tsx";
import { ago, clockAt, csvLine, dur, ms } from "../fmt.ts";
import type { MonitorEvent } from "../protocol.ts";
import { FOLDER_LABEL, dashSystems, gainFix, problemText, spoolRemovedFix, type Place } from "./data.ts";
import { TableWrap } from "../scrollRow.tsx";

// ── an event in words ────────────────────────────────────────────────────────

export function eventText(e: MonitorEvent): string {
  // A source by what it was called then ("Source 2 (roof)"), its radio on hover (eventTip).
  const source = () => e.title ?? `Source ${e.source}`;
  switch (e.kind) {
    case "tgFirstSeen":
      return `${e.system}: new talkgroup ${e.alphaTag || e.talkgroup}`;
    case "unitFirstSeen":
      return `${e.system}: new radio ${e.alias || e.unit}`;
    case "tonePattern":
      return `${e.system}: ${e.signals?.length ? `${e.signals.join(", ")} (${e.text})` : e.text} on talkgroup ${e.alphaTag || e.talkgroup}`;
    case "controlLost":
      return `${e.system}${e.site ? ` site ${e.site}` : ""}: control channel lost${e.freqHz ? ` · ${formatMhz(e.freqHz)} MHz` : ""}`;
    case "controlRegained":
      return `${e.system}${e.site ? ` site ${e.site}` : ""}: control channel back`;
    case "sourceDrops":
      return `${source()}: dropping samples`;
    case "sourceClipping":
      return `${source()}: gain too high · ${e.pct}% clipping`;
    case "sourceQuiet":
      return `${source()}: gain may be low · peaks ${e.peakDb} dBFS`;
    case "sourceRecovered":
      return `${source()}: clean again`;
    case "pluginHealth":
      return `${e.plugin}: ${e.state}${e.message ? ` — ${e.message}` : ""}`;
    case "linkDown":
      return `${e.target}: not answering`;
    case "linkUp":
      return `${e.target}: back · down ${e.downS ? `${Math.round(e.downS)} s` : "briefly"}`;
    case "diskLow":
      return `Disk ${e.path}: ${e.freePct}% free`;
    case "folderUnwritable":
      return `Can't write to ${FOLDER_LABEL[e.folder ?? ""] ?? e.folder}: ${e.why}`;
    case "folderWritable":
      return `Can write to ${FOLDER_LABEL[e.folder ?? ""] ?? e.folder} again${e.lost ? ` · ${e.lost} files not saved` : ""}`;
    case "spoolLow":
      return `RAM spool ${e.freePct}% free — ${e.critical ? "calls soon go to disk" : "uploads behind"}`;
    case "spoolFull":
      return `RAM spool full: ${e.calls} call${e.calls === 1 ? "" : "s"} to the recordings folder`;
    case "spoolRecovered":
      return `RAM spool OK · ${e.freePct}% free`;
    case "spoolRemoved":
      return `RAM spool deleted${e.remade ? " · made again" : " — calls go to the recordings folder"}`;
    case "clockOff":
      return e.why ?? "The clock is off";
    case "clockOk":
      return "Clock right again";
    case "clockStep":
      return (e.byMs ?? 0) > 0 ? `Clock jumped ${ms(e.byMs)} forward` : `Clock set back ${ms(e.byMs)}`;
    case "problem":
      return e.problem ? problemText(snapshot(), e.problem) : e.kind;
    case "problemGone":
      return e.problem ? `Cleared · ${problemText(snapshot(), e.problem)}` : e.kind;
    case "alert":
      return `${e.title}${e.text ? ` · ${e.text}` : ""}`;
    default:
      return `${e.kind}${e.system ? ` (${e.system})` : ""}`;
  }
}

/** The longer why behind an event, if any: its row's tooltip. */
function eventTip(e: MonitorEvent): string | undefined {
  // A source event's radio, as it's called now (its label), else what it was called then.
  const radio = () => snapshot().sources.find((x) => x.id === e.source)?.label ?? e.title;
  switch (e.kind) {
    case "spoolRemoved":
      return spoolRemovedFix(e.spool);
    case "folderUnwritable":
      return [e.detail, e.fix].filter(Boolean).join(". ");
    case "folderWritable":
      return e.path;
    case "clockStep":
      return (e.byMs ?? 0) > 0 ? "Its time service set it, or the computer slept" : undefined;
    case "sourceClipping":
      return `${radio()}: samples at full scale${gainFix(snapshot(), "high", " on its RF card")}`;
    case "sourceQuiet":
      return `${radio()}: samples a few ADC steps tall for a minute${gainFix(snapshot(), "low", " on its RF card")}`;
    case "sourceDrops":
    case "sourceRecovered":
      return radio();
    case "alert":
      return [e.plugin, e.rule].filter(Boolean).join(" · ");
    default:
      return undefined;
  }
}

/** Where an event's thing is shown: its row opens it, and the Events page filters by its page. */
export function eventAt(e: MonitorEvent): Place {
  switch (e.kind) {
    case "tgFirstSeen":
      return ["radio", e.system ?? "", "tg", e.talkgroup ?? 0];
    case "unitFirstSeen":
      return ["radio", e.system ?? "", "unit", e.unit ?? 0];
    case "tonePattern":
      return ["radio", e.system ?? ""];
    case "controlLost":
    case "controlRegained":
      return ["decode", e.system ?? ""];
    case "sourceDrops":
    case "sourceClipping":
    case "sourceQuiet":
    case "sourceRecovered":
      return ["rf"];
    case "pluginHealth":
      return ["plugins"];
    case "alert":
      return e.system && e.talkgroup !== undefined ? ["radio", e.system, "tg", e.talkgroup] : e.system ? ["radio", e.system] : ["plugins"];
    default:
      return ["platform"];
  }
}

const open = (e: MonitorEvent) => () => setView(...eventAt(e));

// ── rows ─────────────────────────────────────────────────────────────────────

/** An event, or a trouble's episode: its start (`e`) and its end, if it ended; `at`, the latest of them. */
export interface EventRow {
  e: MonitorEvent;
  end?: MonitorEvent;
  at: number;
}

/** `events` as rows, the latest first: an episode's start and end one row (an end whose start is gone, a row of its own). */
export function eventRows(events: MonitorEvent[]): EventRow[] {
  const started = new Map<number, EventRow>();
  const rows: EventRow[] = [];
  for (const e of events) {
    const r = e.episode !== undefined ? started.get(e.episode) : undefined;
    if (r && e.ends) {
      r.end = e;
      r.at = Math.max(r.at, e.t);
      continue;
    }
    const row: EventRow = { e, at: e.t };
    if (e.episode !== undefined && !e.ends) started.set(e.episode, row);
    rows.push(row);
  }
  return rows.sort((a, b) => b.at - a.at);
}

/** When a row's trouble first started. */
const since = (r: EventRow) => r.e.sinceS ?? r.end?.sinceS ?? r.e.t;
/** How many times it started. */
const times = (r: EventRow) => r.end?.times ?? r.e.times ?? 1;
/** A trouble going on: started, not ended (none for a one-off). */
const going = (r: EventRow) => r.e.episode !== undefined && !r.e.ends && !r.end;

/** How long a row's trouble lasted and how often it came: "3 m", "×12 over 4 h", "going on"; none: a one-off. */
export function lasted(r: EventRow): string | null {
  if (r.e.episode === undefined || r.e.ends) return null;
  const n = times(r);
  if (!r.end) return n > 1 ? `×${n} · going on` : "going on";
  const d = dur(r.end.t - since(r));
  return n > 1 ? `×${n} over ${d}` : d;
}

const lightOf = (e: MonitorEvent) => (e.level === "info" ? "idle" : e.level);

/** A row's words in full: the event's, with when it ended. */
const rowTip = (r: EventRow) => [eventTip(r.e), r.end ? `Ended ${clockAt(r.end.t, true)}${times(r) > 1 ? `, started ${times(r)} times since ${clockAt(since(r))}` : ""}` : undefined].filter(Boolean).join(" · ") || undefined;

function Feed({ rows, empty }: { rows: EventRow[]; empty: string }) {
  if (!rows.length) return <p className="empty">{empty}</p>;
  return (
    <ul className="feed">
      {rows.map((r) => {
        const l = lasted(r);
        return (
          <li key={`${r.e.episode ?? ""}-${r.e.t}-${r.e.kind}`}>
            <button className="linkish feed-item" onClick={open(r.e)} title={rowTip(r)}>
              <Light level={lightOf(r.e)} />
              <span className="feed-text">{eventText(r.e)}</span>
              <span className={`small ${going(r) ? "" : "muted"}`}>{l ?? ""}</span>
              <span className="muted small">{ago(r.at)}</span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

// ── cards ────────────────────────────────────────────────────────────────────

/** The Overview's: the latest few, the rest on the Events page. */
export function EventFeed({ events, limit = 12 }: { events: MonitorEvent[]; limit?: number }) {
  const rows = eventRows(events);
  const on = rows.filter((r) => going(r) && (r.e.level === "warn" || r.e.level === "bad")).length;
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

/** A system's (its control channels, new talkgroups and radios, signals): on its Radio system page. */
export function SystemEvents({ events, system, limit = 8 }: { events: MonitorEvent[]; system: string; limit?: number }) {
  const rows = eventRows(events.filter((e) => e.system === system));
  return (
    <Card title={`Events${rows.length ? ` (${rows.length})` : ""}`} onTitle={() => setView("events", system)}>
      <Feed rows={rows.slice(0, limit)} empty="Nothing notable yet." />
    </Card>
  );
}

// ── the page ─────────────────────────────────────────────────────────────────

type Show = "all" | "problems";
/** The pages events are about, in the navigation's order. */
const PAGES: View[] = ["radio", "decode", "rf", "plugins", "platform"];

const iso = (t: number) => new Date(t * 1000).toISOString();

/** The rows as CSV: one line each, its start, end, level, page, system, words, seconds it lasted and times it started. */
export function eventsCsv(rows: EventRow[]): string {
  const head = csvLine(["start", "end", "level", "page", "system", "event", "lasted_s", "times"]);
  const lines = rows.map((r) => csvLine([iso(since(r)), r.end ? iso(r.end.t) : "", r.e.level, VIEW_LABEL[eventAt(r.e)[0]], r.e.system ?? "", eventText(r.e), r.end ? Math.round(r.end.t - since(r)) : "", r.e.episode !== undefined ? times(r) : ""]));
  return [head, ...lines].join("\n") + "\n";
}

/** Every event the recorder keeps (in memory: since it started), filtered by kind, system and words; saved as CSV. */
export function EventsPage() {
  const s = useApp();
  const system = s.path[0] ?? "";
  const [show, setShow] = useState<Show>("all");
  const [page, setPage] = useState<View | "all">("all");
  const [q, setQ] = useState("");
  const systems = dashSystems(s).map((x) => x.name);
  const all = eventRows(s.events);
  const words = q.trim().toLowerCase();
  const rows = all.filter(
    (r) =>
      (show === "all" || r.e.level === "warn" || r.e.level === "bad") &&
      (page === "all" || eventAt(r.e)[0] === page) &&
      (!system || r.e.system === system) &&
      (!words || eventText(r.e).toLowerCase().includes(words)),
  );
  const oldest = s.events.reduce((a, e) => Math.min(a, e.t), Infinity);
  const on = rows.filter((r) => going(r) && (r.e.level === "warn" || r.e.level === "bad")).length;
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
        <button className="btn ghost small" disabled={!rows.length} onClick={() => downloadText(`events${system ? `-${system}` : ""}.csv`, eventsCsv(rows))} title="These events, as a CSV file">
          Download CSV
        </button>
      </div>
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
                {rows.map((r) => (
                  <tr key={`${r.e.episode ?? ""}-${r.e.t}-${r.e.kind}`} onClick={open(r.e)} title={rowTip(r)}>
                    <td className="mono nowrap">{clockAt(since(r), true)}</td>
                    <td>
                      <Light level={lightOf(r.e)} />
                    </td>
                    <td>{eventText(r.e)}</td>
                    <td className={`nowrap ${going(r) ? "" : "muted"}`}>{lasted(r) ?? ""}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </TableWrap>
        )}
      </Card>
    </div>
  );
}
