// The running systems as their control channels describe them: sites and
// their decoding, neighbours not recorded yet, patches, DMR and NXDN carriers.

import { formatMhz, reaches, roaming, sameSignal, sameSite, siteAddress, systemColor } from "../config.ts";
import { ownerOf } from "../rules.ts";
import { Fig, Figs, Info, Light } from "../charts.tsx";
import { LookUpSites, NameSite, SiteNameText } from "../SiteNames.tsx";
import { siteNamed } from "../siteNames.ts";
import { addSite, mayEdit, setNotice, type AppState } from "../controller.ts";
import { num } from "../fmt.ts";
import type { AdjacentSite, Config, CarrierCall, Patch, SiteIdentity, TalkgroupName, WatchedDetail } from "../protocol.ts";
import type { SystemKind } from "../systemKinds.gen.ts";
import type { CcMark } from "../Waterfall.tsx";
import { K, recentAvg, runningSites, siteHealth, val, type DashSystem, type DetailedSite, type RunningSite } from "./data.ts";
import { TableWrap } from "../scrollRow.tsx";

export const hex = (v: number | null | undefined) => (v === null || v === undefined ? "—" : v.toString(16).toUpperCase());

/** A neighbouring site announced and not set up here, the site announcing it, and the kind of system both are. */
export interface Neighbour {
  a: AdjacentSite;
  from: RunningSite;
  type: SystemKind;
}

/**
 * The neighbouring sites `from` announce that aren't set up here: no
 * running site is one or is on its control channel, and no system has that
 * channel. Each once, by its address.
 */
export function neighbours(c: Config, from: RunningSite[], running: RunningSite[]): Neighbour[] {
  const out = new Map<string, Neighbour>();
  for (const x of from) {
    const type = c.systems.find((y) => y.id === x.systemId)?.type ?? "p25";
    for (const a of x.adjacent) {
      const k = `${type} ${siteAddress(a.identity, type)}`;
      const here = running.some((y) => sameSite(y.identity, a.identity) || (y.controlChannelHz != null && sameSignal(y.controlChannelHz, a.freqHz)));
      if (!out.has(k) && !here && !ownerOf(c, a.freqHz)?.control) out.set(k, { a, from: x, type });
    }
  }
  return [...out.values()];
}

/** The control channels of the neighbouring sites not set up here that a source reaches: faint markers named by address. */
export function adjacentCcMarks(s: AppState): CcMark[] {
  if (!s.config) return [];
  const running = runningSites(s.status?.systems ?? []);
  const at = new Map<number, CcMark>();
  for (const { a, from, type } of neighbours(s.config, running, running)) {
    if (at.has(a.freqHz) || !s.sources.some((x) => reaches({ rateHz: x.rateHz, guardHz: x.settings.guardHz }, x.centerHz, a.freqHz))) continue;
    const address = siteAddress(a.identity, type);
    const name = siteNamed(s.config, type, a.identity, from)?.name;
    at.set(a.freqHz, { hz: a.freqHz, label: name ?? address, color: systemColor(s.config, from.shortName), faint: true, title: `Adjacent site ${name ? `${name}, ` : ""}${address} (${roaming(from.identity, a.identity)}), announced by ${from.label}` });
  }
  return [...at.values()];
}

/** One marker per control channel frequency (sites sharing one share a marker), coloured by system. */
export function ccMarks(c: Config | null, sites: RunningSite[]): CcMark[] {
  const at = new Map<number, RunningSite[]>();
  for (const x of sites) if (x.controlChannelHz) at.set(x.controlChannelHz, [...(at.get(x.controlChannelHz) ?? []), x]);
  return [...at].map(([hz, xs]) => ({
    hz,
    label: sites.length > 1 ? xs.map((x) => x.label).join(" · ") : "CC",
    color: systemColor(c, xs[0].shortName),
    title: `${xs.map((x) => x.label).join(", ")} control channel`,
  }));
}

/** A system of several sites: a row each — its control channel, how it decodes, its health. */
export function SiteRows(props: { s: AppState; x: DashSystem }) {
  const { s, x } = props;
  if (x.sites.length < 2) return null;
  return (
    <div className="site-rows">
      {x.sites.map((site) => {
        const h = siteHealth(s, site);
        const good = recentAvg(K.cc(site, "good"), 60) ?? 0;
        const bad = recentAvg(K.cc(site, "bad"), 60) ?? 0;
        const hz = site.status?.controlChannelHz;
        const decoded = good + bad > 0 ? (100 * good) / (good + bad) : null;
        return (
          <div key={site.name} className="site-row small" title={h.why}>
            <Light level={h.level} title={h.why} />
            <b>{site.name}</b>
            <span className="mono">{hz ? formatMhz(hz) : "hunting"}</span>
            <span className="site-figs">
              <Fig v={num(val(s, K.cc(site, "good")))} u="msg/s" />
              {decoded !== null && <Fig v={num(decoded, 0)} u="%" level={decoded < 70 ? "bad" : decoded < 90 ? "warn" : undefined} title="Decoded" />}
            </span>
          </div>
        );
      })}
    </div>
  );
}

/**
 * Neighbouring sites the control channels announce that aren't set up yet —
 * add one to record it too, as a site of its system (next Start). A
 * neighbouring system's (another System ID or WACN: one its radios roam
 * to) is added as a system of its own.
 */
export function Neighbours(props: { s: AppState; sites: RunningSite[] }) {
  const c = props.s.config;
  if (!c) return null;
  const kind = (n: Neighbour) => roaming(n.from.identity, n.a.identity);
  const rows = neighbours(c, props.sites, runningSites(props.s.status?.systems ?? [])).sort((x, y) => Number(kind(x) !== "intra-system") - Number(kind(y) !== "intra-system"));
  if (!rows.length) return null;
  const add = (n: Neighbour) => {
    const { a, from, type } = n;
    const name = addSite([a.freqHz], a.identity, type, { shortName: from.shortName, same: kind(n) === "intra-system" });
    setNotice(`Added ${name} · ${siteAddress(a.identity, type)} · ${formatMhz(a.freqHz)} MHz — records from the next Start, if a source reaches it`);
  };
  const named = (n: Neighbour) => siteNamed(c, n.type, n.a.identity, n.from);
  const others = rows.filter((n) => kind(n) !== "intra-system").length;
  return (
    <details className="panel log">
      <summary className="panel-head">
        <h2>Neighbouring sites</h2>
        <Figs inline items={[{ k: "Not recorded", v: rows.length, title: "Announced by the control channel, not set up here" }, others > 0 && { k: "Other systems", v: others, title: "Inter-system or inter-WACN: their radios roam here" }]} />
      </summary>
      <div className="row">
        {rows.map((n) => (
          <span key={siteAddress(n.a.identity, n.type)} className="chip">
            <SiteNameText row={named(n)} />
            <span className="mono">
              {siteAddress(n.a.identity, n.type)} · {formatMhz(n.a.freqHz)}
            </span>
            {kind(n) !== "intra-system" && <span className="badge" title="Another System ID of the WACN (inter-system), or another WACN (inter-WACN): its radios roam here">{kind(n)}</span>}
            <span className="muted">via {n.from.label}</span>
            {mayEdit() && (
              <>
                <NameSite shortName={n.from.shortName} id={n.a.identity} own={n.from.identity} name={named(n)?.name} />
                <button className="btn ghost small" onClick={() => add(n)}>
                  Add
                </button>
              </>
            )}
          </span>
        ))}
        {mayEdit() && [...new Set(rows.map((n) => n.from.shortName))].map((x) => <LookUpSites key={x} shortName={x} sites={rows.filter((n) => n.from.shortName === x).map((n) => n.a)} />)}
      </div>
    </details>
  );
}

export const tgText = (t: TalkgroupName) => (t.alphaTag ? `${t.alphaTag} (${t.talkgroup})` : String(t.talkgroup));

/** The patches a system's control channels say stand now. A patched call is on its supergroup, usually not in the talkgroup file. */
export function Patches(props: { patches: Patch[] }) {
  const all = props.patches;
  if (!all.length) return null;
  return (
    <section className="panel">
      <header className="panel-head">
        <h2>Patches</h2>
        <Figs inline items={[{ k: "Active", v: all.length }]} />
      </header>
      <div className="row">
        {all.map((p) => (
          <span key={p.supergroup.talkgroup} className="chip">
            <span className="mono">SG {tgText(p.supergroup)}</span>
            <span>= {p.members.map(tgText).join(" + ")}</span>
          </span>
        ))}
      </div>
    </section>
  );
}

/** "CC 14 · Rest LSN 2 (463.3750) · Keyed": what a watched site says of itself. */
export function factsText(w: WatchedDetail): string {
  return w.facts.map((f) => [f.label, f.value, f.freqHz ? `(${formatMhz(f.freqHz)})` : undefined].filter((x) => x !== undefined).join(" ")).join(" · ");
}

/** Each watched site of a system (DMR, NXDN, LTR): its frequencies (what each is now, its number, each slot's
 *  call), the rest of its channel table, and numbers named whose frequency isn't known. */
export function WatchedSites(props: { title: string; sites: DetailedSite[] }) {
  const sites = props.sites.filter((x) => x.watched);
  const call = (c: CarrierCall | null | undefined) =>
    c ? (
      <span>
        {tgText(c)}
        {c.source ? <span className="muted"> · {c.source}</span> : null}
      </span>
    ) : (
      <span className="muted">—</span>
    );
  return (
    <section className="panel">
      <header className="panel-head">
        <h2>{props.title}</h2>
      </header>
      {sites.map((x) => {
        const w = x.watched!;
        const offTable = w.channels.filter((e) => !w.carriers.some((c) => c.freqHz === e.freqHz));
        return (
          <div key={x.label} className="stack">
            <div className="row small">
              {props.sites.length > 1 && <b>{x.label}</b>}
              <span>{w.kind ?? "Not heard yet"}</span>
              <span className="mono">{factsText(w)}</span>
            </div>
            <TableWrap>
              <table className="calls">
                <thead>
                  <tr>
                    <th>MHz</th>
                    <th>{w.number}</th>
                    {w.slots > 1 ? Array.from({ length: w.slots }, (_, i) => <th key={i}>Slot {i + 1}</th>) : <th>Call</th>}
                  </tr>
                </thead>
                <tbody>
                  {w.carriers.map((c) => (
                    <tr key={c.freqHz}>
                      <td className="mono">
                        {formatMhz(c.freqHz)}
                        {c.role && <span className="chip ok small">{c.role}</span>}
                        {c.other && <span className="chip warn small">{c.other}</span>}
                      </td>
                      <td className="mono small">{c.number === null ? "—" : `${c.number}${c.learned ? " (learned)" : ""}`}</td>
                      {Array.from({ length: w.slots }, (_, i) => (
                        <td key={i} className="small">
                          {call(c.calls[i])}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </TableWrap>
            {offTable.length > 0 && (
              <div className="row small">
                <span className="muted">Also in the table:</span>
                {offTable.map((e) => (
                  <span key={e.number} className="chip mono">
                    {e.number} → {formatMhz(e.freqHz)}
                    {e.configured ? "" : " (learned)"}
                  </span>
                ))}
              </div>
            )}
            {w.unknown.length > 0 && (
              <p className="why why-warn small">
                Not known:{" "}
                {w.unknown.map((c) => (
                  <b key={c} className="mono">
                    {c}{" "}
                  </b>
                ))}
                <Info label="Unknown numbers">A call was named on these, and no frequency is known to be them yet. Each is learned from the air; or add it to the site's table in Setup.</Info>
              </p>
            )}
          </div>
        );
      })}
    </section>
  );
}
