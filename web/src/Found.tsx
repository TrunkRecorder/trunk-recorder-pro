// The signals found on the air: every scan's, and those heard while recording (Listen for signals), kept between runs (the recorder's crates/trunk-app/src/found.rs), each a
// suggestion to set up until it's set up or ignored. Whether it's set up is the config's to say (`foundPlace`).

import { useState } from "react";
import { Fig } from "./charts.tsx";
import { formatMhz, sameSignal, SYSTEM_KINDS } from "./config.ts";
import { addFoundChannel, addFoundSite, downloadText, foundChannel, foundHz, foundPlace, foundSites, heardHz, ignoreFound, licenseeName, newFound, setNotice, siteHome, siteHz, surveyListen, updateConfig, useApp, type Added, type FoundPlace, type FoundSite } from "./controller.ts";
import { ago, csvFile, hex, dateAt, isoAt } from "./fmt.ts";
import { IdentifyBar, LicenseCell, licensesOn } from "./Identify.tsx";
import { channelsToName, ChannelsToSelect } from "./ChannelsTo.tsx";
import { canListen, channelHome, channelsFit, maybeOf, ownerOf, signalSystem } from "./rules.ts";
import { idText, Sought, soughtOn } from "./Survey.tsx";
import type { Config, FoundSignal, HeardCode, SignalReading } from "./protocol.ts";
import { IconButton, SubTabs, Switch } from "./SetupLayout.tsx";
import { TableWrap } from "./scrollRow.tsx";
import { SortHead, useSortedRows, type SortColumns } from "./sortTable.tsx";

const PLACES: { v: FoundPlace; label: string }[] = [
  { v: "new", label: "New" },
  { v: "setUp", label: "Set up" },
  { v: "ignored", label: "Ignored" },
  { v: "other", label: "Not identified" },
];

/** What a control channel says of itself. */
function said(f: SignalReading): string {
  const n = f.nxdn;
  if (f.dmr) return [f.dmr.variant?.replace(/^DMR /, ""), f.dmr.colorCode !== null ? `CC ${f.dmr.colorCode}` : null].filter(Boolean).join(" · ");
  if (n) return [n.ran !== null ? `RAN ${n.ran}` : null, n.system !== null ? `SysID ${hex(n.system)}` : null, n.site !== null ? `site ${n.site}` : null].filter(Boolean).join(" · ");
  return idText(f.identity);
}

/** What a trunked site's row says of it: its best heard control channel, with all they say of the site between them. */
const siteBest = (x: FoundSite): FoundSignal => ({ ...x.signals[0], identity: x.identity });
const siteName = (x: FoundSite) => x.signals[0].dmr?.variant ?? SYSTEM_KINDS[x.type].label;
/** (Not its kind of DMR again: that's its name.) */
function siteSaid(x: FoundSite): string {
  const best = siteBest(x);
  return said(best.dmr ? { ...best, dmr: { ...best.dmr, variant: null } } : best);
}
const siteHeard = (x: FoundSite) => Math.max(...x.signals.map((f) => f.heard));
const siteLastMs = (x: FoundSite) => Math.max(...x.signals.map((f) => f.lastMs));
/** The row's own, whichever of its control channels is heard best. */
const siteId = (x: FoundSite) => Math.min(...x.signals.map((f) => f.freqHz));

/** The codes a conventional channel carried, most heard first; until any are counted, the one it was found with. */
const codesOf = (f: FoundSignal, heard: HeardCode[] | undefined) => (heard?.length ? heard.map((h) => ({ code: h.code, n: h.calls + h.skipped })) : [{ code: f.code ?? "", n: 0 }]);

/** The share of its messages decoded, %; none heard: undefined. */
const decodedPct = (f: FoundSignal) => (f.good + f.bad ? Math.round((100 * f.good) / (f.good + f.bad)) : undefined);

/** Who a signal is licensed to, as far as is known. */
interface Licensee {
  name: string | null;
  callSign: string | null;
}

/** Signals as CSV, a line each: what the tables say of them, with every code. `place`, `heard` and `licensee` are what's known of one. */
export function foundCsv(rows: FoundSignal[], place: (f: FoundSignal) => FoundPlace, heard: Record<string, HeardCode[]>, licensee: (f: FoundSignal) => Licensee | null): string {
  return csvFile(
    ["status", "mhz", "snr_db", "decoded_pct", "what", "modulation", "says", "codes", "heard", "first_heard", "last_heard", "licensee", "call_sign"],
    rows.map((f) => {
      const status = PLACES.find((x) => x.v === place(f))!.label;
      const l = licensee(f);
      const codes = f.code === null ? [] : codesOf(f, heard[String(f.freqHz)]).map((x) => x.code || "no code");
      return [status, formatMhz(f.freqHz), f.snrDb.toFixed(0), decodedPct(f) ?? "", f.label, f.modulation, f.code === null ? said(f) : "", codes.join("; "), f.heard, isoAt(f.firstMs / 1000), isoAt(f.lastMs / 1000), l?.name ?? "", l?.callSign ?? ""];
    }),
  );
}

const SHOWN_CODES = 4;

/** The first few of them, each with how often it was heard, and how many more there are. */
function Codes(props: { f: FoundSignal; heard: HeardCode[] | undefined }) {
  const codes = codesOf(props.f, props.heard);
  return (
    <>
      {codes.slice(0, SHOWN_CODES).map((x) => (
        <span key={x.code} className="heard-code">
          {x.code || <span className="muted">no code</span>} {x.n > 1 && <Fig v={`×${x.n}`} />}
        </span>
      ))}
      {codes.length > SHOWN_CODES && <span className="muted">+{codes.length - SHOWN_CODES}</span>}
    </>
  );
}

/** `onSetUp`: a trunked site was added from the list (`at`), to a system of its own (`own`) or one set up: show its card. */
export function FoundPanel(props: { c: Config; onSetUp: (at: NonNullable<Added["at"]>, own: boolean) => void }) {
  const s = useApp();
  const { c } = props;
  const [picked, setPicked] = useState<FoundPlace>("new");
  // The conventional system channels are added to: a new one, one there is, or (undefined) the one each belongs in.
  const [addTo, setAddTo] = useState<"new" | { system: string } | undefined>();
  const sv = s.survey;
  const sought = s.surveyFor?.fcc ?? null;
  const isSought = (f: FoundSignal) => !!soughtOn(sought, f.freqHz);
  const at = s.found.map((f) => ({ f, place: foundPlace(c, f) }));
  const fresh = newFound(c, s.found);
  // (New ones by their rows: a site is one, whatever its control channels.)
  const count = (v: FoundPlace) => (v === "new" ? fresh.sites.length + fresh.channels : at.filter((x) => x.place === v).length);
  const shown = count(picked) ? picked : (PLACES.find((x) => count(x.v))?.v ?? "new");
  // The system looked for: its signals first, whatever became of them.
  const rows = [...s.found.filter(isSought), ...at.filter((x) => x.place === shown && !isSought(x.f)).map((x) => x.f)];
  // Trunked systems not set up yet, a site a row, before everything else.
  const systems = foundSites(rows.filter((f) => foundPlace(c, f) === "new"));
  const inSystems = new Set(systems.flatMap((x) => x.signals));
  const rest = rows.filter((f) => !inSystems.has(f));
  // On the licenses of the system looked for, or the nearest: who the "Licensed to" cell names.
  const licensee = (signals: FoundSignal[]): Licensee | null => {
    const mine = signals.map((f) => soughtOn(sought, f.freqHz)).find(Boolean);
    if (mine) return { name: mine.name ? licenseeName(mine.name) : null, callSign: mine.callSign };
    const top = licensesOn(s.surveyLicenses, signals[0].freqHz)?.licenses[0];
    return top ? { name: top.licensee, callSign: top.callSign } : null;
  };
  const licenseeWords = (signals: FoundSignal[]) => licensee(signals)?.name ?? licensee(signals)?.callSign;
  const siteColumns: SortColumns<FoundSite, "system" | "says" | "mhz" | "signal" | "heard" | "last" | "licensed"> = {
    system: { by: siteName },
    says: { by: siteSaid },
    mhz: { by: (x) => Math.min(...siteHz(x)) },
    signal: { by: (x) => x.signals[0].snrDb, first: "down" },
    heard: { by: siteHeard, first: "down" },
    last: { by: siteLastMs, first: "down" },
    licensed: { by: (x) => licenseeWords(x.signals) },
  };
  const columns: SortColumns<FoundSignal, "mhz" | "signal" | "what" | "says" | "heard" | "last" | "licensed"> = {
    mhz: { by: (f) => f.freqHz },
    signal: { by: (f) => f.snrDb, first: "down" },
    what: { by: (f) => `${f.label} ${f.modulation}`.trim() },
    says: { by: (f) => (f.code === null ? said(f) : codesOf(f, s.heard[String(f.freqHz)]).map((x) => x.code).filter(Boolean).join(" ")) },
    heard: { by: (f) => f.heard, first: "down" },
    last: { by: (f) => f.lastMs, first: "down" },
    licensed: { by: (f) => licenseeWords([f]) },
  };
  const isChannel = (f: FoundSignal) => signalSystem(f.kind)?.control === false;
  const addable = rest.some((f) => isChannel(f) && !ownerOf(c, foundHz(f)));
  const siteTable = useSortedRows(systems, siteColumns, { start: { column: "mhz", way: "up" }, id: siteId, top: (x) => x.signals.some(isSought), list: shown });
  const table = useSortedRows(rest, columns, { start: { column: "mhz", way: "up" }, id: (f) => f.freqHz, top: isSought, list: shown });
  /** The tables as a file, as they're shown: the trunked sites' control channels, a line each, then the rest. */
  const save = () => {
    const signals = [...siteTable.rows.flatMap((x) => x.signals), ...table.rows];
    downloadText(`discovered-${PLACES.find((x) => x.v === shown)!.label.toLowerCase().replaceAll(" ", "-")}.csv`, foundCsv(signals, (f) => foundPlace(c, f), s.heard, (f) => licensee([f])));
  };
  const licensed = s.surveyLicenses?.stage === "done" || !!sought;
  // A control channel can be listened to while the scan has the radio: as the scan heard it.
  const heardAt = (f: FoundSignal) => (sv.stage !== "idle" && canListen(f) ? sv.candidates.find((x) => sameSignal(heardHz(x), f.freqHz))?.freqHz : undefined);
  const listening = sv.stage === "idle" ? null : (sv.monitor?.freqHz ?? null);
  const setUp = (x: FoundSite, own: boolean) => {
    const { name, at } = addFoundSite(x);
    setNotice(`Added ${siteHz(x).map((hz) => formatMhz(hz)).join(", ")} MHz to ${name}.`);
    if (at) props.onSetUp(at, own);
  };
  // (By short name: a new one has no id until it's saved. One gone since: where each belongs.)
  const place = addTo === undefined || addTo === "new" ? -1 : c.conventional.findIndex((v) => v.shortName === addTo.system && !v.channelFile);
  const chosen = addTo === "new" ? "new" : place < 0 ? undefined : place;
  /** What adding it does, by where it goes. */
  const addLabel = (f: FoundSignal) => {
    const rows = [foundChannel(f)];
    // (Where it belongs, it fits.)
    return `Add to ${channelsToName(c, chosen ?? channelHome(c, rows))}${chosen !== undefined && !channelsFit(c, chosen, rows) ? " (too far apart for the radios)" : ""}`;
  };
  const add = (f: FoundSignal) => {
    const system = addFoundChannel(f, chosen);
    // The new system asked for is made: the next goes in it too.
    if (addTo === "new") setAddTo({ system });
  };
  const listenButton = (hz: number | undefined) => {
    const on = hz !== undefined && listening !== null && sameSignal(listening, hz);
    return (
      hz !== undefined && (
        <IconButton icon="listen" label={on ? "Listening" : "Listen"} disabled={on} onClick={() => surveyListen(hz)} />
      )
    );
  };
  /** One site of a trunked system, by its control channels found. */
  const systemRow = (x: FoundSite) => {
    const site = x.signals;
    const best = siteBest(x);
    const home = siteHome(c, x.type, x.identity, siteHz(x));
    const of = home && c.systems[home.system].shortName;
    const mine = site.map((f) => soughtOn(sought, f.freqHz)).find(Boolean);
    return (
      <tr key={siteId(x)} className={mine ? "sought" : undefined}>
        <td className="row-icons">
          <IconButton icon="add" label={!home ? "Set up" : home.site === null ? `Add site to ${of}` : `Add to ${of}'s site`} onClick={() => setUp(x, !home)} />
          <IconButton icon="ignore" label="Ignore" onClick={() => site.forEach((f) => ignoreFound(f, true))} />
          {listenButton(site.map(heardAt).find((hz) => hz !== undefined))}
        </td>
        <td>
          <b>{siteName(x)}</b>
          {of && <span className="tag">{home.site === null ? `site of ${of}` : of}</span>}
        </td>
        <td className="mono small">{siteSaid(x)}</td>
        <td className="mono">{siteHz(x).map((hz) => formatMhz(hz)).join(", ")}</td>
        <td className="mono">{best.snrDb.toFixed(0)} dB</td>
        <td className="small">
          <Fig v={`×${siteHeard(x)}`} />
        </td>
        <td className="small muted" title={`First ${dateAt(Math.min(...site.map((f) => f.firstMs)) / 1000, true, true)}`}>
          {ago(siteLastMs(x) / 1000)}
        </td>
        {licensed && <td>{mine ? <Sought l={mine} /> : <LicenseCell found={licensesOn(s.surveyLicenses, best.freqHz)} />}</td>}
      </tr>
    );
  };
  return (
    <section className="panel found" id="found">
      <header className="panel-head">
        <h2>Discovered</h2>
        {s.found.length > 0 && <SubTabs label="Signals found" value={shown} options={PLACES.filter((x) => count(x.v)).map((x) => ({ ...x, count: count(x.v) }))} onChange={setPicked} />}
        <div className="row">
          {s.found.length > 0 && (
            <button className="btn ghost small" onClick={save} title="These signals, as a CSV file">
              Download CSV
            </button>
          )}
          <Switch
            label="Find while recording"
            checked={!!c.findSignals}
            title="Lists transmissions on frequencies that aren't set up. Uses some CPU; listens only while the computer keeps up"
            onChange={(v) => updateConfig((x) => void (x.findSignals = v))}
          />
        </div>
      </header>
      {s.found.length === 0 ? (
        <p className="set-empty">{c.findSignals ? "Nothing found yet." : "Scan, or find while recording."}</p>
      ) : (
        <div className="stack">
          {systems.length > 0 && (
            <>
              <h3>Systems</h3>
              <TableWrap key={shown} className="tall">
                <table className="calls">
                  <thead>
                    <tr>
                      <th aria-label="Actions" />
                      <SortHead column="system" {...siteTable.heads}>System</SortHead>
                      <SortHead column="says" {...siteTable.heads}>Says</SortHead>
                      <SortHead column="mhz" {...siteTable.heads}>Control channels, MHz</SortHead>
                      <SortHead column="signal" {...siteTable.heads}>Signal</SortHead>
                      <SortHead column="heard" {...siteTable.heads}>Heard</SortHead>
                      <SortHead column="last" {...siteTable.heads}>Last heard</SortHead>
                      {licensed && <SortHead column="licensed" {...siteTable.heads}>Licensed to</SortHead>}
                    </tr>
                  </thead>
                  <tbody {...siteTable.body}>{siteTable.rows.map(systemRow)}</tbody>
                </table>
              </TableWrap>
            </>
          )}
          {rest.length > 0 && (systems.length > 0 || addable) && (
            <div className="row">
              <h3>Channels</h3>
              <span className="spacer" />
              {addable && (
                <ChannelsToSelect
                  label="Add to"
                  c={c}
                  value={chosen}
                  auto="Automatic: by frequency"
                  onChange={(to) => setAddTo(to === undefined || to === "new" ? to : { system: c.conventional[to].shortName })}
                />
              )}
            </div>
          )}
          {rest.length > 0 && (
          <TableWrap key={shown} className="tall">
            <table className="calls">
              <thead>
                <tr>
                  <th aria-label="Actions" />
                  <SortHead column="mhz" {...table.heads}>MHz</SortHead>
                  <SortHead column="signal" {...table.heads}>Signal</SortHead>
                  <SortHead column="what" {...table.heads}>What</SortHead>
                  <SortHead column="says" {...table.heads}>Says</SortHead>
                  <SortHead column="heard" {...table.heads}>Heard</SortHead>
                  <SortHead column="last" {...table.heads}>Last heard</SortHead>
                  {licensed && <SortHead column="licensed" {...table.heads}>Licensed to</SortHead>}
                </tr>
              </thead>
              <tbody {...table.body}>
                {table.rows.map((f) => {
                  const own = ownerOf(c, foundHz(f));
                  const trunk = own ? undefined : maybeOf(c, s.status?.systems ?? [], f);
                  const mine = soughtOn(sought, f.freqHz);
                  return (
                    <tr key={f.freqHz} className={mine ? "sought" : undefined}>
                      <td className="row-icons">
                        {!own && (isChannel(f) ? <IconButton icon="add" label={addLabel(f)} onClick={() => add(f)} /> : <i />)}
                        {!own && <IconButton icon={f.ignored ? "restore" : "ignore"} label={f.ignored ? "Restore" : "Ignore"} onClick={() => ignoreFound(f, !f.ignored)} />}
                        {listenButton(heardAt(f))}
                      </td>
                      <td className="mono">{formatMhz(f.freqHz)}</td>
                      <td className="mono" title={decodedPct(f) !== undefined ? `${decodedPct(f)} % decoded` : undefined}>
                        {f.snrDb.toFixed(0)} dB
                      </td>
                      <td>
                        {f.label}
                        {f.modulation && <span className="tag">{f.modulation}</span>}
                        {own && <span className="tag">in {own.shortName}</span>}
                        {trunk && (
                          <span className="tag" title="Its code and band are this system's: likely one of its voice channels">
                            maybe {trunk}
                          </span>
                        )}
                      </td>
                      <td className="mono small">{f.code === null ? said(f) : <Codes f={f} heard={s.heard[String(f.freqHz)]} />}</td>
                      <td className="small">
                        <Fig v={`×${f.heard}`} />
                      </td>
                      <td className="small muted" title={`First ${dateAt(f.firstMs / 1000, true, true)}`}>
                        {ago(f.lastMs / 1000)}
                      </td>
                      {licensed && <td>{mine ? <Sought l={mine} /> : <LicenseCell found={licensesOn(s.surveyLicenses, f.freqHz)} />}</td>}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </TableWrap>
          )}
          <IdentifyBar licenses={s.surveyLicenses} canIdentify={s.connected} />
        </div>
      )}
    </section>
  );
}
