// The radio system as heard: which talkgroups are busy (and which are new,
// unknown, or ignored), which radios are on the air, what they're
// affiliated with and who they talk with — and, for one talkgroup or one
// radio, its week and its connections.

import { memo, useEffect, useMemo, useRef, useState } from "react";
import { formatMhz, placeText, siteLabel, systemColor } from "../config.ts";
import { editTalkgroup, mayEdit, nameUnit, radioQuery, setTalkgroupIgnore, setUnitIds, setView, usePolled, useApp, useSelect, type AppState } from "../controller.ts";
import { NameFields, ranked, Suggestions, TALKGROUP_NAME_FIELDS, type NameFieldDef } from "../NameFields.tsx";
import { originText } from "../origins.ts";
import { isPattern, ownUnitName, unitIdMatches } from "../units.ts";
import { BackBar, Bipartite, Card, Choice, Clip, Fig, Figs, Heatmap, HeatStrip, Histogram, Info, Light, Meter, RadialEgo, Stat, SystemTag, type Node } from "../charts.tsx";
import { ago, clockAt, compact, dur, formatter, hmm, num, hex, dateAt } from "../fmt.ts";
import { callFates, fateLabel } from "../rules.ts";
import type { CipherSeen, LengthHistogram, Origin, OutOfBandRow, RadioResult, TgRow, TgSiteRow, UnitRow } from "../protocol.ts";
import { playable, playNow } from "../listen.ts";
import { hasMore, nextPages, NO_PAGES, withPages, type CallsFilter, type Cursors, type Pages } from "../callPages.ts";
import { ActiveCalls, aliasOf, Log, Unit, unitIdOf } from "./Calls.tsx";
import { SitesCell } from "./Channels.tsx";
import { Tones } from "./Tones.tsx";
import { CallQuality } from "./CallQuality.tsx";
import { SystemEvents } from "./Events.tsx";
import { Products } from "./Products.tsx";
import { coverage, dashSystems, goTo, K, KIND_LABEL, OUT_OF_BAND, running, scoped, sourceHover, sourceName, systemRadioHealth, total, useHistory, type DashSystem, type Health } from "./data.ts";
import { LiveTable, TableWrap } from "../scrollRow.tsx";
import { sortRows, useSortedRows, type SortColumns } from "../sortTable.tsx";

type Hours = "24" | "168";
const HOURS: { v: Hours; label: string }[] = [
  { v: "24", label: "24 h" },
  { v: "168", label: "7 days" },
];

/** What became of a site's or channel's copies of calls: recorded, or why not (`calls/why/<k>`); "monitored" is what's left of `calls/started`.
 * The reasons' names are the recorder's own ([`fateLabel`]); here only how each is drawn, in the order shown. `at`: the part of the system's page listing them. */
const REASONS: { k: string; color: string; hint: string; at?: string }[] = [
  { k: "recorded", color: "var(--series-1)", hint: "" },
  { k: "monitored", color: "var(--series-3)", hint: "Followed, not recorded" },
  { k: "ignored", color: "var(--muted-mark)", hint: "Set to Ignore in the talkgroup file" },
  { k: "notPicked", color: "var(--muted-mark)", hint: "Left out by the system's Talkgroups recorded (Setup)" },
  { k: "encrypted", color: "var(--series-6)", hint: "Encrypted calls are off" },
  { k: "unknownTg", color: "var(--series-4)", hint: "Unknown talkgroups are off" },
  { k: "noRecorder", color: "var(--critical)", hint: "All recorders busy" },
  { k: "noSource", color: "var(--serious)", hint: "No source covers the frequency: which ones", at: OUT_OF_BAND },
  { k: "noFrequency", color: "var(--series-5)", hint: "Granted on a channel never turned into a frequency" },
  { k: "noDecoder", color: "var(--series-3)", hint: "Its speech codec isn't set up (TETRA)" },
  { k: "decoderFailed", color: "var(--critical)", hint: "Its channel's decoding broke (a bug: see the log)" },
];

/** A reason's name: the recorder's, but for the two that aren't a call's fate. */
const reasonLabel = (k: string) => (k === "recorded" ? "Recorded" : k === "monitored" ? "Followed only" : fateLabel("notRecorded", k));

/** A reason's series under one scope. */
const reasonKey = (k: string) => (k === "recorded" ? "calls/recorded" : `calls/why/${k}`);

const hourLabel = (hours: number) => (i: number) => {
  const t = (Math.floor(Date.now() / 3600_000) - (hours - 1 - i)) * 3600;
  return clockAt(t);
};

/** The tooltip of a cell of an hourly strip over `hours` ("14:00: 3 calls"), for a table's rows: made as it's hovered. */
const hourTitles = (hours: number) => {
  const label = hourLabel(hours);
  return (v: readonly (number | null)[]) => (i: number) => `${label(i)}: ${v[i]} calls`;
};

function TgName({ r }: { r: { tg: number; alphaTag: string } }) {
  return r.alphaTag ? (
    <span className="tg-name" title={`Talkgroup ${r.tg}`}>
      {r.alphaTag}
    </span>
  ) : (
    <span className="tg">{r.tg}</span>
  );
}

export function IgnoreToggle({ sys, r }: { sys: DashSystem; r: TgRow }) {
  if (sys.kind === "conventional" || !mayEdit()) return null;
  return (
    <button
      className={`btn ghost small${r.ignore ? " on" : ""}`}
      onClick={(e) => {
        e.stopPropagation();
        setTalkgroupIgnore(sys.name, r.tg, !r.ignore, r.alphaTag);
      }}
      title={r.ignore ? "Record again" : "Stop recording"}
    >
      {r.ignore ? "Ignored ✕" : "Ignore"}
    </button>
  );
}

/** Where a row's names came from, and when: "Copied from RadioReference, 3 d ago" (none: not known). */
export function OriginNote({ origin }: { origin: Origin | undefined }) {
  const said = originText(origin);
  if (!said || !origin) return null;
  return <span title={origin.at ? dateAt(origin.at, true, true) : undefined}>{origin.at ? `${said}, ${ago(origin.at)}` : said}</span>;
}

/** A button that opens a row's names editor: "Name it" when it has none. */
export function NameButton(props: { named: boolean; open: boolean; onClick: () => void }) {
  if (!mayEdit()) return null;
  return (
    <button className={`btn small${props.named ? " ghost" : ""}`} aria-expanded={props.open} onClick={props.onClick}>
      {props.open ? "Done" : props.named ? "Edit names" : "Name it"}
    </button>
  );
}

/**
 * Talkgroup `tg`'s names, edited (only here: the lists stay read-only), as
 * its talkgroup file's row: each kept as its box is left, at once, for the
 * recording, its calls and plugins too. Its Tag and Category offer the
 * system's own.
 */
export function TalkgroupNamesEditor({ sys, tg }: { sys: DashSystem; tg: number }) {
  const rows = useApp().talkgroups[sys.name];
  const row = rows?.find((t) => t.number === tg);
  const offered = useMemo(() => ({ tag: ranked((rows ?? []).map((t) => t.tag)), category: ranked((rows ?? []).map((t) => t.category)) }), [rows]);
  const lists = { tag: `tg-tags-${sys.name}`, category: `tg-categories-${sys.name}` };
  return (
    <div className="row-editor names-editor">
      <fieldset>
        <legend>Names</legend>
        <NameFields fields={TALKGROUP_NAME_FIELDS} value={(k) => row?.[k] ?? ""} lists={lists} onChange={(k, v) => editTalkgroup(sys.name, tg, { [k]: v })} />
      </fieldset>
      <Suggestions id={lists.tag} values={offered.tag} />
      <Suggestions id={lists.category} values={offered.category} />
      <span className="field-hint">
        Saved to {sys.name}'s talkgroups · new calls carry them<Info>Kept as a talkgroup file's row (Setup → Systems).</Info>
      </span>
    </div>
  );
}

/** Why a radio's own name may not be what it shows: its system's unit names mode puts the alias heard first, or shows none. */
function unitNameHint(mode: string, heard: string | undefined): string | undefined {
  if (mode === "none") return "Unit names are off here (Setup → Systems → Unit names)";
  if (mode === "ota" && heard) return `Alias heard (${heard}) shows first (Setup → Systems → Unit names)`;
  return undefined;
}

// ── the system ───────────────────────────────────────────────────────────────

function Reasons({ x, range, health }: { x: DashSystem; range: "24h" | "7d"; health: Health }) {
  const name = x.name;
  // Every site's and channel's copies, added up.
  const counted = REASONS.filter((r) => r.k !== "monitored");
  const hist = useHistory([...scoped(x.scopes, "calls/started"), ...counted.flatMap((r) => scoped(x.scopes, reasonKey(r.k))), ...callFates().notSaved.flatMap((f) => scoped(x.scopes, `notSaved/why/${f.key}`))], range, 48);
  const of = (key: string) => scoped(x.scopes, key).reduce((a, k) => a + (total(hist?.[k]) ?? 0), 0);
  const told = counted.reduce((a, r) => a + of(reasonKey(r.k)), 0);
  const counts = REASONS.map((r) => Math.round(r.k === "monitored" ? Math.max(0, of("calls/started") - told) : of(reasonKey(r.k))));
  const sum = counts.reduce((a, b) => a + b, 0);
  // Of those recorded, the ones not kept, by why.
  const unsaved = callFates().notSaved.map((f) => ({ ...f, n: Math.round(of(`notSaved/why/${f.key}`)) })).filter((f) => f.n > 0);
  return (
    <Card title="Call outcomes" level={health.level} why={health.why} onWhy={goTo(health)}>
      {sum === 0 ? (
        <p className="empty">No calls yet.</p>
      ) : (
        <>
          <div className="stackbar" role="img" aria-label="calls by what happened">
            {REASONS.map((r, i) =>
              counts[i] > 0 ? <span key={r.k} style={{ flexGrow: counts[i], background: r.color }} title={`${reasonLabel(r.k)}: ${Math.round(counts[i])} (${Math.round((100 * counts[i]) / sum)}%)`} /> : null,
            )}
          </div>
          <ul className="legend-list">
            {REASONS.map((r, i) =>
              counts[i] > 0 ? (
                <li key={r.k} title={r.hint} className={r.at ? "opens" : undefined} onClick={r.at ? () => setView("radio", name, r.at!) : undefined}>
                  <i style={{ background: r.color }} />
                  {r.at ? <button className="linkish">{reasonLabel(r.k)} →</button> : reasonLabel(r.k)}
                  <b>{compact(counts[i])}</b>
                  <span className="muted">{Math.round((100 * counts[i]) / sum)}%</span>
                </li>
              ) : null,
            )}
          </ul>
          {unsaved.length > 0 && (
            <ul className="legend-list" aria-label="recorded, not kept">
              {unsaved.map((f) => (
                <li key={f.key} title="Recorded, not kept">
                  <i style={{ background: "var(--muted-mark)" }} />
                  Not kept · {f.label}
                  <b>{compact(f.n)}</b>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </Card>
  );
}

/** A system's calls lost lately (`callDropped`): recorded and not kept, or never recorded for want of a radio. */
function LostCalls({ s, sys }: { s: AppState; sys: DashSystem }) {
  const rows = s.dropped.filter((d) => d.system === sys.name);
  return (
    <Card title={<>Lost calls <span className="count">{rows.length}</span></>}>
      <LiveTable
        compact
        empty={rows.length ? undefined : "No lost calls."}
        note={rows.length > 20 && <p className="muted small">20 of {rows.length} shown.</p>}
      >
        <table className="calls">
          <thead>
            <tr>
              <th>Talkgroup</th>
              <th>Why</th>
              <th>Length</th>
              <th>Lost</th>
            </tr>
          </thead>
          <tbody>
            {rows.slice(0, 20).map((d) => (
              <tr key={`${d.stage}-${d.callNum}`} title={d.detail}>
                <td>
                  <TgName r={{ tg: d.talkgroup, alphaTag: d.alphaTag }} />
                  {d.site && d.site !== sys.name && <span className="muted small"> · {d.site}</span>}
                </td>
                <td title={d.stage === "notSaved" ? "Recorded, not kept" : "Never recorded"}>{fateLabel(d.stage, d.why)}</td>
                <td className="mono">{dur(d.lengthS)}</td>
                <td className="small">{ago(d.startTime + d.lengthS)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </LiveTable>
    </Card>
  );
}

type TgFilter = "all" | "new" | "unknown" | "ignored" | "encrypted";

/** What the talkgroups sort by. */
const TG_SORTS: SortColumns<TgRow, "secs" | "calls" | "last" | "first" | "site"> = {
  secs: { by: (r) => r.secs, first: "down" },
  calls: { by: (r) => r.calls, first: "down" },
  last: { by: (r) => r.last, first: "down" },
  first: { by: (r) => r.first, first: "down" },
  site: { by: (r) => r.site },
};

/**
 * A system's talkgroups heard in the span. Drawn again when its rows come (every 30 s), not on
 * every message the page re-renders for (#449): a week's is up to 300 rows of 168 hours.
 */
export const Talkgroups = memo(TalkgroupsCard, (a, b) => a.rows === b.rows && a.hours === b.hours && a.sys.name === b.sys.name && a.sys.kind === b.sys.kind && !!a.sys.bySite === !!b.sys.bySite);

function TalkgroupsCard({ sys, rows, hours }: { sys: DashSystem; rows: TgRow[]; hours: number }) {
  // (Its Ignore buttons are there as the connection may edit.)
  useSelect((s) => s.access);
  const [filter, setFilter] = useState<TgFilter>("all");
  const [q, setQ] = useState("");
  // A system of several sites says where each talkgroup is most active (when that's kept).
  const sited = !!sys.bySite;
  const titles = hourTitles(hours);
  // (By airtime first: it's what sets apart those of one site.)
  const found = useMemo(() => {
    const f = q.trim().toLowerCase();
    const its = rows
      .filter((r) => (filter === "all" ? true : filter === "new" ? r.new : filter === "unknown" ? !r.known : filter === "ignored" ? r.ignore : r.encPct > 50))
      .filter((r) => !f || String(r.tg).includes(f) || r.alphaTag.toLowerCase().includes(f));
    return sortRows(its, TG_SORTS, { column: "secs", way: "down" });
  }, [rows, filter, q]);
  const table = useSortedRows(found, TG_SORTS, { start: { column: "secs", way: "down" }, id: (r) => r.tg, list: `${sys.name} ${filter} ${q}` });
  const { sort, onSort } = table.heads;
  const n = (k: TgFilter) => rows.filter((r) => (k === "new" ? r.new : k === "unknown" ? !r.known : k === "ignored" ? r.ignore : r.encPct > 50)).length;
  return (
    <Card
      title="Talkgroups"
      actions={
        <>
          <input className="search" placeholder="Find a talkgroup…" value={q} onChange={(e) => setQ(e.target.value)} />
        </>
      }
    >
      <div className="row">
        <Choice
          value={filter}
          onChange={setFilter}
          label="Show"
          options={[
            { v: "all", label: `All ${rows.length}` },
            { v: "new", label: `New ${n("new")}` },
            { v: "unknown", label: `Unknown ${n("unknown")}` },
            { v: "ignored", label: `Ignored ${n("ignored")}` },
            { v: "encrypted", label: `Encrypted ${n("encrypted")}` },
          ]}
        />
        <span className="spacer" />
        <Choice
          value={sort.column}
          onChange={(by) => by !== sort.column && onSort(by)}
          label="Sort"
          options={[
            { v: "secs", label: "Airtime" },
            { v: "calls", label: "Calls" },
            { v: "last", label: "Latest" },
            { v: "first", label: "Newest" },
            ...(sited ? [{ v: "site" as const, label: "Site" }] : []),
          ]}
        />
      </div>
      <TableWrap className="tall">
        <table className="calls clickable-rows">
          <thead>
            <tr>
              <th>Talkgroup</th>
              <th>Calls</th>
              <th>Airtime</th>
              {sited && <th title="Where it was most active in this range, and how many other sites heard it">Most active site</th>}
              <th>By hour</th>
              <th>Last heard</th>
              <th />
            </tr>
          </thead>
          <tbody {...table.body}>
            {table.rows.slice(0, 300).map((r) => (
              <tr key={r.tg} className={r.ignore ? "ignored" : ""} onClick={() => setView("radio", sys.name, "tg", r.tg)}>
                <td>
                  <TgName r={r} />
                  {r.alphaTag && <span className="tag mono">{r.tg}</span>}
                  {r.new && <span className="badge new">NEW</span>}
                  {!r.known && <span className="badge unknown">NOT IN FILE</span>}
                  {r.encPct > 50 && (
                    <span className="badge enc" title={r.ciphers.map(cipherText).join(", ")}>
                      ENC
                    </span>
                  )}
                  {r.ignore && <span className="badge ign">IGNORED</span>}
                </td>
                <td className="mono">{r.calls}</td>
                <td className="mono">{dur(r.secs)}</td>
                {sited && (
                  <td className="small" title={r.siteCount ? `Heard on ${r.siteCount} site${r.siteCount === 1 ? "" : "s"} in this range` : undefined}>
                    {r.site ?? ((r.siteCount ?? 0) > 1 ? <span className="muted">level</span> : "—")}
                    {r.site && (r.siteCount ?? 0) > 1 && <span className="muted"> +{(r.siteCount ?? 1) - 1}</span>}
                  </td>
                )}
                <td className="spark-cell">
                  <HeatStrip v={r.hourly} title={titles(r.hourly)} />
                </td>
                <td className="small">{ago(r.last)}</td>
                <td>
                  <IgnoreToggle sys={sys} r={r} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </TableWrap>
      {found.length > 300 && <p className="muted small">300 of {found.length} shown.</p>}
    </Card>
  );
}

/** A system's radios heard in the span: drawn again when its rows or its radios' names change, not on every message (#449). */
const Units = memo(function Units({ system, rows, total: n }: { system: string; rows: UnitRow[]; total: number }) {
  const sys = { name: system };
  // (What its names are made from: this system's.)
  const named = useSelect((x) => ({ config: x.config, units: x.units[system], unitNames: x.unitNames[system], mdc: x.mdcUnits[system] }));
  const s = { config: named.config, units: { [system]: named.units ?? {} }, unitNames: { [system]: named.unitNames ?? [] }, mdcUnits: { [system]: named.mdc } };
  const [q, setQ] = useState("");
  const f = q.trim().toLowerCase();
  const shown = rows.filter((r) => !f || unitIdMatches(s.mdcUnits[sys.name], r.unit, f) || (aliasOf(s, sys.name, r.unit) ?? r.alias).toLowerCase().includes(f));
  return (
    <Card title={<>Radios <span className="count">{compact(n)}</span></>} actions={<input className="search" placeholder="Find a radio…" value={q} onChange={(e) => setQ(e.target.value)} />}>
      <TableWrap className="tall">
        <table className="calls clickable-rows">
          <thead>
            <tr>
              <th>Radio</th>
              <th>Affiliated</th>
              <th>Transmitted</th>
              <th>Talks on</th>
              <th>Last heard</th>
            </tr>
          </thead>
          <tbody>
            {shown.slice(0, 300).map((r) => {
              const alias = aliasOf(s, sys.name, r.unit) ?? r.alias;
              return (
                <tr key={r.unit} onClick={() => setView("radio", sys.name, "unit", r.unit)}>
                  <td>
                    <Unit id={unitIdOf(s, sys.name, r.unit)} alias={alias} both />
                    {r.new && <span className="badge new">NEW</span>}
                  </td>
                  <td className="mono">{r.aff ?? "—"}</td>
                  <td className="mono">
                    {r.tx} · {dur(r.txSecs)}
                  </td>
                  <td className="small">{r.tgs.slice(0, 3).map(([tg, k]) => `${tg}×${k}`).join(" · ") || "—"}</td>
                  <td className="small">{ago(r.lastTx ?? r.last)}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </TableWrap>
    </Card>
  );
});

/** A radio in a chart: by its name when known, its ID then on hover. */
function unitNode(s: AppState, system: string, u: { unit: number; alias: string }, weight: number): Node {
  const id = unitIdOf(s, system, u.unit);
  const name = aliasOf(s, system, u.unit) || u.alias;
  return { id: `u${u.unit}`, label: name || id, sub: name ? id : undefined, weight };
}

/** Who talks on what: the busiest talkgroups and the radios on them. */
function Network({ s, sys, tgs, units }: { s: AppState; sys: DashSystem; tgs: TgRow[]; units: UnitRow[] }) {
  const top = units.filter((u) => u.tgs.length).sort((a, b) => b.tx - a.tx).slice(0, 18);
  const tgSet = new Map<number, number>();
  for (const u of top) for (const [tg, n] of u.tgs) tgSet.set(tg, (tgSet.get(tg) ?? 0) + n);
  const tgTop = [...tgSet].sort((a, b) => b[1] - a[1]).slice(0, 14);
  const name = (tg: number) => tgs.find((r) => r.tg === tg)?.alphaTag || String(tg);
  const left: Node[] = tgTop.map(([tg, n]) => ({ id: `t${tg}`, label: name(tg), weight: n }));
  const right: Node[] = top.map((u) => unitNode(s, sys.name, u, u.tx));
  const edges = top.flatMap((u) => u.tgs.filter(([tg]) => tgSet.has(tg) && tgTop.some((t) => t[0] === tg)).map(([tg, n]) => ({ a: `t${tg}`, b: `u${u.unit}`, w: n })));
  if (left.length < 2 || right.length < 2) return null;
  return (
    <Card title="Who talks on what">
      <Bipartite
        left={left}
        right={right}
        edges={edges}
        leftTitle="Talkgroups"
        rightTitle="Radios (busiest)"
        onClick={(n) => (n.id.startsWith("t") ? setView("radio", sys.name, "tg", n.id.slice(1)) : setView("radio", sys.name, "unit", n.id.slice(1)))}
      />
    </Card>
  );
}

function Lengths({ h }: { h: LengthHistogram | undefined }) {
  if (!h) return null;
  const labels = h.edges.map((e, i) => (i === h.edges.length - 1 ? `${e}+ s` : `${e}–${h.edges[i + 1]}`));
  return (
    <Card title="Call lengths">
      <Histogram counts={h.counts} labels={labels} title="calls by length, seconds" />
    </Card>
  );
}

/**
 * The frequencies granted that no source covered, in the span: how often,
 * when last, and the nearest source with how far past its usable edge each
 * is. Shown when there are some, or when asked for (`focus`: scrolled to).
 */
export function OutOfBand({ s, sys, rows, hours, focus }: { s: AppState; sys: DashSystem; rows: OutOfBandRow[]; hours: number; focus: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (focus) ref.current?.scrollIntoView({ block: "start" });
  }, [focus]);
  if (!rows.length && !focus) return null;
  const n = rows.reduce((a, r) => a + r.calls, 0);
  const titles = hourTitles(hours);
  return (
    <div ref={ref}>
      <Card
        title={
          <>
            Out of band <span className="count">{rows.length}</span>
            <Info>Calls granted on these frequencies weren't recorded: no source covers them. Move a source's centre toward them, widen its sample rate, or add a source.</Info>
          </>
        }
        actions={rows.length > 0 && <Figs inline items={[{ k: "Calls missed", v: compact(n), level: "bad" }]} />}
      >
        {rows.length === 0 ? (
          <p className="empty">None in the last {hours === 24 ? "24 h" : "7 days"}: every grant was in band</p>
        ) : (
          <>
            <TableWrap className="tall">
              <table className="calls">
                <thead>
                  <tr>
                    <th>MHz</th>
                    {sys.bySite && <th title="The sites that granted it, the latest first">Site</th>}
                    <th>Calls</th>
                    <th>By hour</th>
                    <th>Last</th>
                    <th>Nearest source</th>
                    <th>Past its edge</th>
                  </tr>
                </thead>
                <tbody>
                  {rows.map((r) => {
                    const c = coverage(s, r.freqHz);
                    return (
                      <tr key={r.freqHz}>
                        <td className="mono">{placeText(r.freqHz)}</td>
                        {sys.bySite && <SitesCell sites={r.sites} />}
                        <td className="mono" title={`${r.totalCalls} all told`}>{r.calls}</td>
                        <td className="spark-cell">
                          <HeatStrip v={r.hourly} title={titles(r.hourly)} />
                        </td>
                        <td className="small">{ago(r.last)}</td>
                        <td>{c ? <Clip text={sourceName(s, c.src)} title={sourceHover(c.src)} /> : "—"}</td>
                        <td title="Past the source's usable edge">{!c ? "—" : c.beyondHz > 0 ? <Fig v={c.beyondHz >= 1e6 ? num(c.beyondHz / 1e6, 2) : num(c.beyondHz / 1000, 1)} u={c.beyondHz >= 1e6 ? "MHz" : "kHz"} level="warn" /> : <span className="muted">covers it now</span>}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </TableWrap>
          </>
        )}
      </Card>
    </div>
  );
}

/** (None yet: the same none, so what's drawn from them isn't drawn again.) */
const NO_ROWS: never[] = [];

function SystemView({ s, sys, focus }: { s: AppState; sys: DashSystem; focus?: string }) {
  const [hours, setHours] = useState<Hours>("24");
  const h = Number(hours);
  const live = running(s);
  const every = live ? 30_000 : 0;
  const tgsR = usePolled(`tgs:${sys.name}:${hours}`, () => radioQuery({ what: "talkgroups", system: sys.name, hours: h, limit: 2000 }), every);
  const unitsR = usePolled(`units:${sys.name}:${hours}`, () => radioQuery({ what: "units", system: sys.name, hours: h, limit: 1000 }), every);
  const sumR = usePolled(`sum:${sys.name}`, () => radioQuery({ what: "summary" }), every * 2);
  const lenR = usePolled(`len:${sys.name}:${hours}`, () => radioQuery({ what: "lengths", system: sys.name, hours: h }), every * 2);
  const freqsR = usePolled(`oob:${sys.name}:${hours}`, () => radioQuery({ what: "freqs", system: sys.name, hours: h }), every * 2);
  const tgs = (tgsR?.rows ?? NO_ROWS) as TgRow[];
  const units = (unitsR?.rows ?? NO_ROWS) as UnitRow[];
  const summary = sumR?.systems?.[sys.name];
  const calls = tgs.reduce((a, r) => a + r.calls, 0);
  const secs = tgs.reduce((a, r) => a + r.secs, 0);
  const busy = useMemo(() => [...tgs].sort((a, b) => b.calls - a.calls).slice(0, 40), [tgs]);
  // (The same rows until new ones come: the heatmap's drawn again only then.)
  const busyRows = useMemo(() => busy.map((r) => ({ label: r.alphaTag || String(r.tg), sub: `${r.calls} calls`, v: r.hourly })), [busy]);
  const error = tgsR?.error;
  return (
    <div className="stack">
      <div className="row">
        <span className="spacer" />
        <Choice value={hours} options={HOURS} onChange={setHours} label="Span" />
      </div>
      {error && <p className="empty">{error}</p>}
      <div className="kpis">
        <Stat size="hero" label="Calls" value={compact(calls)} sub={h === 24 ? "24 h" : "7 days"} />
        <Stat label="Airtime" value={hmm(secs)} sub={calls ? <Figs inline items={[{ k: "Avg call", v: dur(secs / calls) }]} /> : undefined} />
        <Stat label="Talkgroups heard" value={compact(tgsR?.total ?? tgs.length)} sub={summary ? <Figs inline items={[{ k: "All time", v: compact(summary.talkgroups) }]} /> : undefined} />
        <Stat label="Radios heard" value={compact(unitsR?.total ?? units.length)} sub={summary ? <Figs inline items={[{ k: "Last hour", v: compact(summary.units1h) }]} /> : undefined} />
        <Stat
          label="New in 24 h"
          value={summary ? summary.newTgs.length : "—"}
          level={summary && summary.newTgs.length ? "warn" : undefined}
          sub={summary?.baseline === false ? "learning (first hour)" : "talkgroups"}
          hint="Talkgroups first heard in the last 24 hours"
        />
        <Stat label="Not in file" value={summary ? summary.unknownTgs24h : "—"} sub="talkgroups, 24 h" hint="Heard in the last 24 hours, not in the talkgroup file" />
      </div>
      <ActiveCalls s={s} sys={sys} />
      <LostCalls s={s} sys={sys} />
      <div className="columns">
        <Reasons x={sys} range={hours === "24" ? "24h" : "7d"} health={systemRadioHealth(s, sys)} />
        <Lengths h={lenR?.histogram} />
      </div>
      <OutOfBand s={s} sys={sys} rows={freqsR?.outOfBand ?? []} hours={h} focus={focus === OUT_OF_BAND} />
      {busy.length > 0 && (
        <Card title={`Busiest ${busy.length} by hour`}>
          <Heatmap
            rows={busyRows}
            colLabel={hourLabel(h)}
            valueText={(v) => `${v} call${v === 1 ? "" : "s"}`}
            onRow={(i) => setView("radio", sys.name, "tg", busy[i].tg)}
          />
        </Card>
      )}
      <Network s={s} sys={sys} tgs={tgs} units={units} />
      <Talkgroups sys={sys} rows={tgs} hours={h} />
      <Units system={sys.name} rows={units} total={unitsR?.total ?? units.length} />
      <SystemEvents events={s.events} system={sys.name} />
      <Log s={s} system={sys.name} />
      <Tones s={s} sys={sys} hours={h} />
    </div>
  );
}

// ── one talkgroup ────────────────────────────────────────────────────────────

function TgView({ s, sys, tg }: { s: AppState; sys: DashSystem; tg: number }) {
  const r = usePolled(`tg:${sys.name}:${tg}`, () => radioQuery({ what: "tg", system: sys.name, key: tg, hours: 168 }), running(s) ? 30_000 : 0);
  const row = r?.row as TgRow | null | undefined;
  const [naming, setNaming] = useState(false);
  // Its names as kept (shown at once as they're edited), else as heard.
  const kept = s.talkgroups[sys.name]?.find((t) => t.number === tg);
  if (!r) return <p className="empty">Loading…</p>;
  if (!row) return <p className="empty">Talkgroup {tg} hasn't been heard on {sys.name}.</p>;
  // The week's hours laid out by local day (a row each, today at the bottom) and local hour.
  const week = r.week ?? [];
  const nowH = Math.floor(Date.now() / 3600_000);
  const byDay = new Map<string, { label: string; v: number[] }>();
  week.forEach((v, j) => {
    const d = new Date((nowH - (week.length - 1) + j) * 3600_000);
    const k = d.toDateString();
    if (!byDay.has(k)) byDay.set(k, { label: formatter({ weekday: "short", day: "numeric" }).format(d), v: Array(24).fill(0) });
    byDay.get(k)!.v[d.getHours()] += v;
  });
  const days = [...byDay.values()];
  const talkers = r.talkers ?? [];
  const maxN = Math.max(1, ...talkers.map((t) => t.n));
  return (
    <div className="stack">
      <section className="hero">
        <div>
          <h2 className="big">{(kept ? kept.alphaTag : row.alphaTag) || `Talkgroup ${tg}`}</h2>
          <Figs inline items={[{ k: "TG", v: tg }, { k: "First heard", v: clockAt(row.first) }, { k: "Last", v: ago(row.last) }]} />
          {kept?.origin && (
            <p className="muted small">
              <OriginNote origin={kept.origin} />
            </p>
          )}
        </div>
        <div className="row">
          {!kept && !row.known && <span className="badge unknown" title="Not in the talkgroup file">NOT IN FILE</span>}
          {row.ignore && <span className="badge ign">IGNORED</span>}
          {sys.kind !== "conventional" && <NameButton named={!!(kept?.alphaTag || row.alphaTag)} open={naming} onClick={() => setNaming(!naming)} />}
          <IgnoreToggle sys={sys} r={row} />
        </div>
        {naming && mayEdit() && sys.kind !== "conventional" && <TalkgroupNamesEditor sys={sys} tg={tg} />}
      </section>
      <div className="kpis">
        <Stat label="Calls, 7 days" value={compact(row.calls)} sub={<Figs inline items={[{ k: "All time", v: compact(row.totalCalls) }]} />} />
        <Stat label="Airtime, 7 days" value={hmm(row.secs)} />
        <Stat label="Encrypted" value={`${row.encPct}%`} />
        <Stat label="Affiliated now" value={(r.affiliated ?? []).length} sub="radios" />
      </div>
      <Card title="Last 7 days">
        <Heatmap rows={days} colLabel={(i) => `${String(i).padStart(2, "0")}:00–${String(i + 1).padStart(2, "0")}:00`} valueText={(v) => `${v} calls`} rowH={22} />
      </Card>
      <div className="columns">
        <Card title="Who talks here">
          {talkers.length === 0 ? (
            <p className="empty">No radio IDs heard on it.</p>
          ) : (
            <ul className="barlist">
              {talkers.map((t) => (
                <li key={t.unit} className="opens" onClick={() => setView("radio", sys.name, "unit", t.unit)}>
                  <button className="linkish">
                    <Unit id={unitIdOf(s, sys.name, t.unit)} alias={aliasOf(s, sys.name, t.unit) ?? t.alias} />
                  </button>
                  <span className="bar" style={{ width: `${(t.n / maxN) * 100}%` }} />
                  <b className="mono">{t.n}</b>
                </li>
              ))}
            </ul>
          )}
        </Card>
        <div className="stack">
          {sys.bySite && <Sites sys={sys} tg={tg} running={running(s)} />}
          <Lengths h={r.lengths} />
          {row.ciphers.length > 0 && <Ciphers ciphers={row.ciphers} />}
          <CallsCard sys={sys} talkgroup={tg} />
          <Card title="Affiliated with it">
            {(r.affiliated ?? []).length === 0 ? (
              <p className="empty">None right now.</p>
            ) : (
              <div className="row">
                {(r.affiliated ?? []).map((a) => (
                  <button key={a.unit} className="chip" onClick={() => setView("radio", sys.name, "unit", a.unit)}>
                    <Unit id={unitIdOf(s, sys.name, a.unit)} alias={aliasOf(s, sys.name, a.unit) ?? a.alias} />
                  </button>
                ))}
              </div>
            )}
          </Card>
        </div>
      </div>
    </div>
  );
}

/**
 * Where a talkgroup is heard, for a system of several sites: each site's grants of it, its airtime
 * and share of the air, the radios affiliated there now, when it was last heard there, and the most
 * active marked. Counted from each site's own grants, so a call heard on two sites counts on both
 * (and the calls here can add up to more than the talkgroup's). Hidden for a system of one site.
 */
function Sites({ sys, tg, running: live }: { sys: DashSystem; tg: number; running: boolean }) {
  const [hours, setHours] = useState<Hours>("24");
  const r = usePolled(`tgsites:${sys.name}:${tg}:${hours}`, () => radioQuery({ what: "sites", system: sys.name, key: tg, hours: Number(hours) }), live ? 30_000 : 0);
  const rows = (r?.sites ?? []) as TgSiteRow[];
  return (
    <Card title="Sites" actions={<Choice value={hours} options={HOURS} onChange={setHours} label="Span" />}>
      <SitesTable rows={rows} />
    </Card>
  );
}

/** A talkgroup's sites as a table (see [`Sites`]); the most active marked once any heard it. */
export function SitesTable({ rows }: { rows: TgSiteRow[] }) {
  if (rows.length === 0) return <p className="empty">Not heard on any site in this range.</p>;
  const heard = rows.some((x) => x.calls > 0);
  return (
    <TableWrap>
      <table className="calls">
        <thead>
          <tr>
            <th>Site</th>
            <th title="Grants on the site's control channel, recorded or not">Calls</th>
            <th>Airtime</th>
            <th>Share</th>
            <th title="Radios affiliated with the talkgroup at that site now">Radios</th>
            <th>Last heard</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((x) => (
            <tr key={x.siteId}>
              <td>
                <b>{x.site}</b>
                {x.top && heard && <span className="badge new">MOST ACTIVE</span>}
              </td>
              <td className="mono">{x.calls}</td>
              <td className="mono">{dur(x.secs)}</td>
              <td className="spark-cell">
                <span className="mono small">{x.share}%</span>
                <Meter value={x.share} max={100} label={`${x.site}: share of the airtime`} />
              </td>
              <td className="mono">{x.affiliated || "—"}</td>
              <td className="small">{x.last ? ago(x.last) : "—"}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </TableWrap>
  );
}

/** Calls a page of the Calls card asks for. */
const CALLS_PAGE = 25;

/**
 * A talkgroup's or a radio's recorded calls, newest first, a page at a time
 * (`callsQuery`, paged as every list of calls is: [`nextPages`]; the call store
 * on the desktop app, as far back as it keeps them; the browser build, its own
 * list). Each plays from here.
 */
function CallsCard({ sys, talkgroup, unit }: { sys: DashSystem; talkgroup?: number; unit?: number }) {
  const [page, setPage] = useState<Pages | null>(null);
  const filter = { system: sys.name, talkgroup, unit };
  useEffect(() => {
    let live = true;
    setPage(null);
    void callsPage(filter, NO_PAGES.cursors)?.then((got) => live && setPage(withPages(NO_PAGES, got)));
    return () => {
      live = false;
    };
  }, [sys.name, talkgroup, unit]);
  const older = () => void (page && callsPage(filter, page.cursors)?.then((got) => setPage((was) => was && withPages(was, got))));
  return <CallsList sys={sys} unit={unit} page={page} older={older} />;
}

/**
 * The Calls card's next page of its one list (`cursors` empty: the first): a list of its own, so
 * the recent calls the store answers with when it can't look it up are shown and paged as its.
 */
export const callsPage = (filter: CallsFilter, cursors: Cursors) => nextPages({ calls: filter }, cursors, { older: "calls" in cursors, limit: CALLS_PAGE, recent: true });

/** The Calls card as paged so far (null: the first page not in yet); `older` asks for the next. */
export function CallsList({ sys, unit, page, older }: { sys: DashSystem; unit?: number; page: Pages | null; older: () => void }) {
  return (
    <Card title="Calls">
      {!page ? (
        <p className="empty">Loading…</p>
      ) : page.entries.length === 0 ? (
        <p className="empty">No recorded calls.</p>
      ) : (
        <ul className="timeline">
          {page.entries.map((c) => (
            <li key={c.path}>
              <span className="muted small">{clockAt(c.record.start_time_ms / 1000, true)}</span>
              {unit !== undefined ? (
                <button className="linkish" onClick={() => setView("radio", sys.name, "tg", c.record.talkgroup)}>
                  {c.record.talkgroup_tag || c.record.talkgroup}
                </button>
              ) : (
                <span className="small">{(c.record.srcList ?? []).length} talking</span>
              )}
              <span className="mono small">{num(c.record.call_length, 0)} s</span>
              {playable(c) && (
                <button className="btn ghost small" onClick={() => playNow(c)}>
                  Play
                </button>
              )}
              <Products call={c} />
              <CallQuality call={c} />
            </li>
          ))}
        </ul>
      )}
      {page?.error && <p className="small muted">{page.error}</p>}
      {page && hasMore(page.cursors, "calls") && (
        <button className="btn ghost small" onClick={older}>
          Load older
        </button>
      )}
    </Card>
  );
}

const cipherText = (c: CipherSeen) => `${c.name} key 0x${hex(c.keyId, 4)}`;

/** The ciphers its calls were encrypted with: what a user with keys needs. */
function Ciphers({ ciphers }: { ciphers: CipherSeen[] }) {
  return (
    <Card title="Encryption heard">
      <TableWrap className="tall">
        <table className="calls">
          <thead>
            <tr>
              <th>Cipher</th>
              <th>Key ID</th>
              <th>Calls</th>
              <th>Last heard</th>
            </tr>
          </thead>
          <tbody>
            {ciphers.map((c) => (
              <tr key={`${c.algid}:${c.keyId}`}>
                <td>
                  {c.name} <span className="tag mono">0x{hex(c.algid, 2)}</span>
                </td>
                <td className="mono">0x{hex(c.keyId, 4)}</td>
                <td className="mono">{c.calls}</td>
                <td className="small">{ago(c.last)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </TableWrap>
    </Card>
  );
}

// ── one radio ────────────────────────────────────────────────────────────────

/** A radio's name, as a unit names file's row. */
const UNIT_NAME_FIELDS: NameFieldDef<"name">[] = [{ key: "name", label: "Name", placeholder: "Bus 14, Paddock" }];

function UnitView({ s, sys, unit }: { s: AppState; sys: DashSystem; unit: number }) {
  const [naming, setNaming] = useState(false);
  const r = usePolled(`unit:${sys.name}:${unit}`, () => radioQuery({ what: "unit", system: sys.name, key: unit }), running(s) ? 15_000 : 0) as RadioResult | null;
  const row = r?.row as UnitRow | null | undefined;
  if (!r) return <p className="empty">Loading…</p>;
  const id = unitIdOf(s, sys.name, unit);
  if (!row) return <p className="empty">Radio {id} hasn't been heard on {sys.name}.</p>;
  const alias = aliasOf(s, sys.name, unit) ?? row.alias;
  const own = ownUnitName(s.unitNames[sys.name], unit);
  const mode = (s.config?.systems.find((x) => x.shortName === sys.name)?.unitNames ?? s.config?.conventional.find((x) => x.shortName === sys.name)?.unitNames)?.mode || "user";
  const hint = unitNameHint(mode, s.units[sys.name]?.[unit]);
  const tgs = r.tgs ?? [];
  const partners = r.partners ?? [];
  const affTag = row.aff !== null ? (tgs.find((t) => t.tg === row.aff)?.alphaTag ?? "") : "";
  return (
    <div className="stack">
      <section className="hero">
        <div>
          <h2 className="big">{alias || `Radio ${id}`}</h2>
          <Figs inline items={[{ k: "Unit", v: id }, id !== String(unit) && { k: "Decimal", v: unit }, { k: "First heard", v: clockAt(row.first) }, { k: "Last", v: ago(row.last) }]} />
          {own?.origin && (
            <p className="muted small">
              <OriginNote origin={own.origin} />
            </p>
          )}
        </div>
        <div className="row">
          {row.new && <span className="badge new">NEW</span>}
          {row.reg === false && <span className="badge ign">DEREGISTERED</span>}
          <NameButton named={!!own} open={naming} onClick={() => setNaming(!naming)} />
        </div>
        {naming && mayEdit() && (
          <div className="row-editor names-editor">
            <fieldset>
              <legend>Name</legend>
              <NameFields fields={UNIT_NAME_FIELDS} value={() => own?.name ?? ""} onChange={(_, v) => nameUnit(sys.name, unit, v)} />
            </fieldset>
            <span className="field-hint">
              Saved to {sys.name}'s unit names · new calls carry it
              <Info>Kept in its unit names (Setup → Systems). Empty: none of its own{(s.unitNames[sys.name] ?? []).some(isPattern) ? " (a pattern may name it)" : ""}.</Info>
              {hint && <span className="warn-text"> · {hint}</span>}
            </span>
          </div>
        )}
      </section>
      <div className="kpis">
        <Stat label="Transmissions" value={compact(row.tx)} sub={<Figs inline items={[{ k: "On air", v: dur(row.txSecs) }]} />} />
        <Stat label="Last keyed up" value={row.lastTx ? ago(row.lastTx) : "never"} />
        <Stat
          label="Affiliated with"
          value={row.aff !== null ? affTag || row.aff : "—"}
          sub={row.affT ? `since ${clockAt(row.affT)}` : "none heard"}
          onClick={row.aff !== null ? () => setView("radio", sys.name, "tg", row.aff!) : undefined}
        />
        <Stat label="Talks with" value={partners.length} sub="radios" />
      </div>
      <div className="columns">
        <Card title="Talkgroups and radios">
          {tgs.length + partners.length === 0 ? (
            <p className="empty">Not heard transmitting yet.</p>
          ) : (
            <RadialEgo
              center={{ label: alias ? alias.slice(0, 12) : id, sub: alias ? id : undefined }}
              inner={tgs.map((t) => ({ id: `t${t.tg}`, label: t.alphaTag || String(t.tg), weight: t.n }))}
              outer={partners.map((p) => unitNode(s, sys.name, p, p.n))}
              onClick={(n) => (n.id.startsWith("t") ? setView("radio", sys.name, "tg", n.id.slice(1)) : setView("radio", sys.name, "unit", n.id.slice(1)))}
            />
          )}
        </Card>
        <div className="stack">
          <Card title="Latest transmissions">
            <ul className="timeline">
              {(r.recent ?? []).map((t, i) => (
                <li key={i}>
                  <span className="muted small">{clockAt(t.t, true)}</span>
                  <button className="linkish" onClick={() => setView("radio", sys.name, "tg", t.tg)}>
                    {t.alphaTag || t.tg}
                  </button>
                  <span className="mono small">{num(t.secs, 1)} s</span>
                </li>
              ))}
            </ul>
          </Card>
          <CallsCard sys={sys} unit={unit} />
          <Card title="Affiliations">
            {(r.affiliations ?? []).length === 0 ? (
              <p className="empty">None heard.</p>
            ) : (
              <ul className="timeline">
                {(r.affiliations ?? []).map((a, i) => (
                  <li key={i}>
                    <span className="muted small">{clockAt(a.t, true)}</span>
                    <button className="linkish" onClick={() => setView("radio", sys.name, "tg", a.tg)}>
                      {a.alphaTag || a.tg}
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </Card>
        </div>
      </div>
    </div>
  );
}

// ── the page ─────────────────────────────────────────────────────────────────

/** Which system a page is about: its colour, name, kind and site. */
function SystemHeader({ s, sys }: { s: AppState; sys: DashSystem }) {
  // Its sites as their control channels say: "SysID 1A2 · site 1-3", "SysID 1A2 · site 1-3, site 1-4", a DMR network's "net 12 · site 4".
  const ids = sys.sites.flatMap((x) => (x.status ? [x.status.identity] : []));
  const sysId = ids.find((i) => i.sysId != null)?.sysId;
  const sites = ids.flatMap((i) => siteLabel(i) ?? []);
  const site = [sysId != null ? `SysID ${hex(sysId)}` : "", sites.join(", ")].filter(Boolean).join(" · ");
  return (
    <div className="sys-header" style={{ borderLeftColor: systemColor(s.config, sys.name) }}>
      <div>
        <h2 className="big">{sys.name}</h2>
        <p className="muted small">
          {KIND_LABEL[sys.kind]}
          {site ? ` · ${site}` : ""}
        </p>
      </div>
      <label className="toggle" title="Radios' IDs beside their names, in this browser (off: on hover)">
        <input type="checkbox" checked={s.unitIds} onChange={(e) => setUnitIds(e.target.checked)} />
        <span>Radio IDs</span>
      </label>
    </div>
  );
}

/** Several systems: each one separately, side by side — never added together. */
function AllSystems({ s, systems }: { s: AppState; systems: DashSystem[] }) {
  const live = running(s);
  const names = systems.map((x) => x.name).join(",");
  const sum = usePolled(`sum-all:${names}`, () => radioQuery({ what: "summary" }), live ? 60_000 : 0);
  const tops = usePolled(`tops:${names}`, () => Promise.all(systems.map((x) => radioQuery({ what: "talkgroups", system: x.name, hours: 24, limit: 5 }))), live ? 60_000 : 0);
  return (
    <div className="card-grid wide">
      {systems.map((x, i) => {
        const sm = sum?.systems?.[x.name];
        const top = (tops?.[i]?.rows ?? []) as TgRow[];
        const onAir = s.calls.filter((c) => c.systemName === x.name);
        const h = systemRadioHealth(s, x);
        return (
          <Card
            key={x.name}
            className="sys-section"
            level={h.level}
            why={h.why}
            onWhy={goTo(h)}
            title={<SystemTag config={s.config} name={x.name} />}
            onTitle={() => setView("radio", x.name)}
            actions={<span className="badge-kind">{KIND_LABEL[x.kind]}</span>}
          >
            <div className="mini-stats">
              <div>
                <b>{sm ? compact(sm.tgs24h) : "—"}</b>
                <span>talkgroups, 24 h</span>
              </div>
              <div>
                <b>{sm ? compact(sm.units24h) : "—"}</b>
                <span>radios, 24 h</span>
              </div>
              <div>
                <b className={sm?.newTgs.length ? "accent" : ""}>{sm ? sm.newTgs.length : "—"}</b>
                <span>new talkgroups</span>
              </div>
              <div>
                <b>{sm ? sm.unknownTgs24h : "—"}</b>
                <span>not in file</span>
              </div>
            </div>
            {top.length > 0 ? (
              <ul className="barlist">
                {top.map((r) => (
                  <li key={r.tg} className="opens" onClick={() => setView("radio", x.name, "tg", r.tg)}>
                    <button className="linkish">
                      <TgName r={r} />
                    </button>
                    <span className="bar" style={{ width: `${(r.secs / Math.max(1, top[0].secs)) * 100}%`, background: systemColor(s.config, x.name) }} />
                    <b className="mono">{r.calls}</b>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="empty">Nothing heard in the last day.</p>
            )}
            {onAir.length > 0 && (
              <div className="row tg-chips">
                {[...new Map(onAir.map((c) => [c.talkgroup, c])).values()].slice(0, 6).map((c) => (
                  <button key={c.talkgroup} className="chip" onClick={() => setView("radio", x.name, "tg", c.talkgroup)}>
                    <span className={`dot dot-${c.state}`} />
                    {c.alphaTag || c.talkgroup}
                  </button>
                ))}
              </div>
            )}
            {sm && sm.newTgs.length > 0 && (
              <div className="row tg-chips" aria-label="New talkgroups">
                <span className="badge new">NEW</span>
                {sm.newTgs.slice(0, 6).map((t) => (
                  <button key={t.tg} className="chip" onClick={() => setView("radio", x.name, "tg", t.tg)}>
                    {t.alphaTag || t.tg}
                  </button>
                ))}
                {sm.newTgs.length > 6 ? <span className="muted small">+{sm.newTgs.length - 6}</span> : null}
              </div>
            )}
          </Card>
        );
      })}
    </div>
  );
}

export function RadioPage() {
  const s = useApp();
  const systems = dashSystems(s);
  const multi = systems.length > 1;
  if (!systems.length) return <p className="empty">No systems set up yet.</p>;
  // Several systems and none picked: each on its own.
  if (!s.path[0] && multi) {
    return (
      <div className="page">
        {!running(s) && (
          <p className="muted small">
            <Light level="idle" /> Not recording · past data
          </p>
        )}
        <AllSystems s={s} systems={systems} />
      </div>
    );
  }
  const name = s.path[0] ?? systems[0].name;
  const sys = systems.find((x) => x.name === name);
  if (!sys) return <p className="empty">No system called {name}.</p>;
  const [, what, key] = s.path;
  // The other systems, beside the way back to them all (as Decode's sites are).
  const picker = multi && (
    <div className="filter-row" role="tablist" aria-label="System">
      {systems.map((x) => (
        <button key={x.name} className={`btn ghost small${x.name === sys.name ? " on" : ""}`} onClick={() => setView("radio", x.name)}>
          <SystemTag config={s.config} name={x.name} health={systemRadioHealth(s, x)} />
        </button>
      ))}
    </div>
  );
  return (
    <div className="page">
      {/* (A talkgroup's or radio's page goes back to its system; a system's, with others, to them all.) */}
      {what && key ? (
        <BackBar to={sys.name} onBack={() => setView("radio", sys.name)} />
      ) : (
        multi && (
          <BackBar to="All systems" onBack={() => setView("radio")}>
            {picker}
          </BackBar>
        )
      )}
      <SystemHeader s={s} sys={sys} />
      {!running(s) && (
        <p className="muted small">
          <Light level="idle" /> Not recording · past data
        </p>
      )}
      {what === "tg" && key ? <TgView s={s} sys={sys} tg={Number(key)} /> : what === "unit" && key ? <UnitView s={s} sys={sys} unit={Number(key)} /> : <SystemView s={s} sys={sys} focus={what} />}
    </div>
  );
}
