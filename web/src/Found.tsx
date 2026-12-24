// The signals found on the air: every scan's, and those heard while recording (Listen for signals), kept between runs (the recorder's crates/trunk-app/src/found.rs), each a
// suggestion to set up until it's set up or ignored. Whether it's set up is the config's to say (`foundPlace`).

import { useState } from "react";
import { Fig } from "./charts.tsx";
import { formatMhz, sameSignal, SYSTEM_KINDS } from "./config.ts";
import { addFoundChannel, addFoundSite, foundHz, foundPlace, foundSites, heardHz, ignoreFound, newFound, setNotice, siteHome, siteHz, surveyListen, updateConfig, useApp, type Added, type FoundPlace, type FoundSite } from "./controller.ts";
import { ago, hex, dateAt } from "./fmt.ts";
import { IdentifyBar, LicenseCell, licensesOn } from "./Identify.tsx";
import { canListen, maybeOf, ownerOf, signalSystem } from "./rules.ts";
import { idText, Sought, soughtOn } from "./Survey.tsx";
import type { Config, FoundSignal, HeardCode, SignalReading } from "./protocol.ts";
import { SubTabs, Switch } from "./SetupLayout.tsx";
import { TableWrap } from "./scrollRow.tsx";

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

const SHOWN_CODES = 4;

/** The codes a conventional channel carried, most heard first; until any are counted, the one it was found with. */
function Codes(props: { f: FoundSignal; heard: HeardCode[] | undefined }) {
  const codes = props.heard?.length ? props.heard.map((h) => ({ code: h.code, n: h.calls + h.skipped })) : [{ code: props.f.code ?? "", n: 0 }];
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
  const licensed = s.surveyLicenses?.stage === "done" || !!sought;
  // A control channel can be listened to while the scan has the radio: as the scan heard it.
  const heardAt = (f: FoundSignal) => (sv.stage !== "idle" && canListen(f) ? sv.candidates.find((x) => sameSignal(heardHz(x), f.freqHz))?.freqHz : undefined);
  const listening = sv.stage === "idle" ? null : (sv.monitor?.freqHz ?? null);
  const setUp = (x: FoundSite, own: boolean) => {
    const { name, at } = addFoundSite(x);
    setNotice(`Added ${siteHz(x).map((hz) => formatMhz(hz)).join(", ")} MHz to ${name}.`);
    if (at) props.onSetUp(at, own);
  };
  const add = (f: FoundSignal) => setNotice(`Added ${formatMhz(foundHz(f))} MHz to ${addFoundChannel(f).name}.`);
  const listenButton = (hz: number | undefined) => {
    const on = hz !== undefined && listening !== null && sameSignal(listening, hz);
    return (
      hz !== undefined && (
        <button className="btn ghost small" disabled={on} onClick={() => surveyListen(hz)}>
          {on ? "Listening" : "Listen"}
        </button>
      )
    );
  };
  /** One site of a trunked system, by its control channels found. */
  const systemRow = (x: FoundSite) => {
    const site = x.signals;
    const best = { ...site[0], identity: x.identity };
    const last = site.reduce((a, b) => (b.lastMs > a.lastMs ? b : a));
    const home = siteHome(c, x.type, x.identity, siteHz(x));
    const of = home && c.systems[home.system].shortName;
    const mine = site.map((f) => soughtOn(sought, f.freqHz)).find(Boolean);
    return (
      <tr key={site[0].freqHz} className={mine ? "sought" : undefined}>
        <td>
          <b>{best.dmr?.variant ?? SYSTEM_KINDS[x.type].label}</b>
          {of && <span className="tag">{home.site === null ? `site of ${of}` : of}</span>}
        </td>
        <td className="mono small">{best.dmr?.variant ? said({ ...best, dmr: { ...best.dmr, variant: null } }) : said(best)}</td>
        <td className="mono">{siteHz(x).map((hz) => formatMhz(hz)).join(", ")}</td>
        <td className="mono">{best.snrDb.toFixed(0)} dB</td>
        <td className="small" title={`First ${dateAt(Math.min(...site.map((f) => f.firstMs)) / 1000, true, true)}`}>
          <Fig v={`×${Math.max(...site.map((f) => f.heard))}`} /> <span className="muted">{ago(last.lastMs / 1000)}</span>
        </td>
        {licensed && <td>{mine ? <Sought l={mine} /> : <LicenseCell found={licensesOn(s.surveyLicenses, best.freqHz)} />}</td>}
        <td className="actions">
          <button className="btn primary small" onClick={() => setUp(x, !home)}>
            {!home ? "Set up" : home.site === null ? "Add site" : "Add to site"}
          </button>
          {listenButton(site.map(heardAt).find((hz) => hz !== undefined))}
          <button className="btn ghost small" onClick={() => site.forEach((f) => ignoreFound(f, true))}>
            Ignore
          </button>
        </td>
      </tr>
    );
  };
  return (
    <section className="panel found" id="found">
      <header className="panel-head">
        <h2>Discovered</h2>
        {s.found.length > 0 && <SubTabs label="Signals found" value={shown} options={PLACES.filter((x) => count(x.v)).map((x) => ({ ...x, count: count(x.v) }))} onChange={setPicked} />}
        <Switch
          label="Find while recording"
          checked={!!c.findSignals}
          title="Lists transmissions on frequencies that aren't set up. Uses some CPU; listens only while the computer keeps up"
          onChange={(v) => updateConfig((x) => void (x.findSignals = v))}
        />
      </header>
      {s.found.length === 0 ? (
        <p className="set-empty">{c.findSignals ? "Nothing found yet." : "Scan, or find while recording."}</p>
      ) : (
        <div className="stack">
          {systems.length > 0 && (
            <>
              <h3>Systems</h3>
              <TableWrap>
                <table className="calls">
                  <thead>
                    <tr>
                      <th>System</th>
                      <th>Says</th>
                      <th>Control channels, MHz</th>
                      <th>Signal</th>
                      <th>Heard</th>
                      {licensed && <th>Licensed to</th>}
                      <th />
                    </tr>
                  </thead>
                  <tbody>{systems.map(systemRow)}</tbody>
                </table>
              </TableWrap>
            </>
          )}
          {systems.length > 0 && rest.length > 0 && <h3>Channels</h3>}
          {rest.length > 0 && (
          <TableWrap>
            <table className="calls">
              <thead>
                <tr>
                  <th>MHz</th>
                  <th>Signal</th>
                  <th>What</th>
                  <th>Says</th>
                  <th>Heard</th>
                  {licensed && <th>Licensed to</th>}
                  <th />
                </tr>
              </thead>
              <tbody>
                {rest.map((f) => {
                  const own = ownerOf(c, foundHz(f));
                  const trunk = own ? undefined : maybeOf(c, s.status?.systems ?? [], f);
                  const mine = soughtOn(sought, f.freqHz);
                  return (
                    <tr key={f.freqHz} className={mine ? "sought" : undefined}>
                      <td className="mono">{formatMhz(f.freqHz)}</td>
                      <td className="mono" title={f.good + f.bad ? `${Math.round((100 * f.good) / (f.good + f.bad))} % decoded` : undefined}>
                        {f.snrDb.toFixed(0)} dB
                      </td>
                      <td>
                        {f.label}
                        {f.modulation && <span className="tag">{f.modulation}</span>}
                        {trunk && (
                          <span className="tag" title="Its code and band are this system's: likely one of its voice channels">
                            maybe {trunk}
                          </span>
                        )}
                      </td>
                      <td className="mono small">{f.code === null ? said(f) : <Codes f={f} heard={s.heard[String(f.freqHz)]} />}</td>
                      <td className="small" title={`First ${dateAt(f.firstMs / 1000, true, true)}`}>
                        <Fig v={`×${f.heard}`} /> <span className="muted">{ago(f.lastMs / 1000)}</span>
                      </td>
                      {licensed && <td>{mine ? <Sought l={mine} /> : <LicenseCell found={licensesOn(s.surveyLicenses, f.freqHz)} />}</td>}
                      <td className="actions">
                        {own ? (
                          <span className="muted small">in {own.shortName}</span>
                        ) : signalSystem(f.kind)?.control === false && (
                          <button
                            className="btn ghost small"
                            onClick={() => add(f)}
                            title="As a conventional channel, every code (it may be a trunked system's voice channel)"
                          >
                            Add
                          </button>
                        )}
                        {listenButton(heardAt(f))}
                        {!own && (
                          <button className="btn ghost small" onClick={() => ignoreFound(f, !f.ignored)}>
                            {f.ignored ? "Restore" : "Ignore"}
                          </button>
                        )}
                      </td>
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
