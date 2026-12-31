// A system's calls on the air now (with live audio) and its control
// channel's log (made only while it's open), on its Radio system page; and
// what other pages show of calls. Recorded calls are on Listen.

import { useState } from "react";
import { Card, Figs } from "../charts.tsx";
import { formatter } from "../fmt.ts";
import { formatMhz, placeText, systemColor } from "../config.ts";
import { setListen, setView, systemNamed, systemWithId, useSelect, useTopic, type AppState } from "../controller.ts";
import type { CallView, TalkgroupName, UnitName } from "../protocol.ts";
import { fateLabel, unitNameOf } from "../rules.ts";
import { SitePick } from "../SitePick.tsx";
import { ToneName } from "../ToneName.tsx";
import { unitIdText } from "../units.ts";
import { runningName, type DashSystem } from "./data.ts";
import { tgText } from "./Systems.tsx";
import { LiveTable } from "../scrollRow.tsx";

/** A log line's time: 24-hour, with seconds. */
const LOG_TIME: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "numeric", second: "numeric", hour12: false };

/** An analog call on one of its conventional system's AM channels (calls say only analog). */
function isAm(s: AppState, c: CallView): boolean {
  const v = s.config?.conventional.find((x) => x.shortName === c.systemName);
  return !!v?.channels.some((ch) => ch.mode === "am" && Math.abs(ch.freqHz - c.freqHz) < 1);
}

export function clock(s: number): string {
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = Math.floor(s % 60);
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(ss).padStart(2, "0")}` : `${m}:${String(ss).padStart(2, "0")}`;
}

/**
 * A radio, wherever one is listed: its name when known (its ID on hover, and beside it with **Radio IDs** on, or
 * `both`), else its ID (as shown: unitIdOf).
 */
export function Unit({ id, alias, both }: { id: string; alias: string | undefined; both?: boolean }) {
  const ids = useSelect((x) => x.unitIds) || both;
  return alias ? (
    <>
      <span className="unit" title={`Unit ${id}`}>
        {alias}
      </span>
      {ids && <span className="mono muted"> {id}</span>}
    </>
  ) : (
    <span className="mono">{id}</span>
  );
}

/**
 * A unit's name, by its system's unit names mode: its own names', the
 * talker alias heard (live, or `saved` with the call), as the recorder picks
 * a call's `tag` (the recorder's own lookup: units.rs UnitTags).
 */
export const aliasOf = (s: Pick<AppState, "config" | "units" | "unitNames">, system: string, id: number, saved?: string) => {
  const c = s.config;
  const mode = systemNamed(c, system)?.sys.unitNames?.mode || "user";
  return unitNameOf(s.unitNames[system] ?? NONE, mode, id, s.units[system]?.[id] || saved || undefined);
};

/** No names of its own. */
const NONE: UnitName[] = [];

/** A radio's ID as shown on system `system`: an MDC1200 one in hex (units.ts unitIdText). */
export const unitIdOf = (s: Pick<AppState, "mdcUnits">, system: string, id: number) => unitIdText(s.mdcUnits[system], id);

/** Under a call's talkgroup: what's patched with it. */
/** A conventional call whose row files the air's talkgroup under another number: the air's. */
export function AirTg({ tg, ota }: { tg: number; ota?: number | null }) {
  if (ota == null || ota === tg) return null;
  return (
    <span className="air-tg small" title={`The air named talkgroup ${ota}; its channel row files it under ${tg} (talkgroup_ota in the call's JSON)`}>
      {" "}
      air {ota}
    </span>
  );
}

export function PatchedWith({ tgs }: { tgs: TalkgroupName[] }) {
  if (!tgs.length) return null;
  const text = tgs.map(tgText).join(", ");
  return (
    <div className="patched small" title={`Patched with ${text}`}>
      patched with {text}
    </div>
  );
}

export function reasonText(c: CallView): string {
  if (c.state === "recording") return c.decrypted ? "recording · decrypted" : c.encrypted ? "recording · encrypted" : "recording";
  // (Not recorded: the dot's colour says so; the words say why, as the recorder names it.)
  return c.reason ? fateLabel("notRecorded", c.reason).toLowerCase() : "monitoring";
}

/** The systems calls can come from, by short name: each running system, then the conventional ones set up. */
export function systemChoices(s: AppState): string[] {
  const out = (s.status?.systems ?? []).map((x) => x.shortName);
  for (const v of s.config?.conventional ?? []) if (v.enabled && v.channels.some((ch) => ch.enabled) && !out.includes(v.shortName)) out.push(v.shortName);
  return out;
}

/** The talkgroups `system` has on the air now, on a card about it: one line, there while nothing's on too,
 *  so calls coming and going don't move what's under it. */
export function OnAirChips({ s, system }: { s: AppState; system: string }) {
  const calls = [...new Map(s.calls.filter((c) => c.systemName === system).map((c) => [c.talkgroup, c])).values()];
  return (
    <div className="row tg-chips on-air" aria-label="Talkgroups on the air">
      {calls.length === 0 && <span className="muted small">Nothing on the air</span>}
      {/* (No card is wide enough for more.) */}
      {calls.slice(0, 12).map((c) => (
        <button key={c.talkgroup} className="chip" onClick={() => setView("radio", system, "tg", c.talkgroup)} title={`TG ${c.talkgroup}`}>
          <span className={`dot dot-${c.state}`} /> {c.alphaTag || c.talkgroup}
        </button>
      ))}
    </div>
  );
}

/** The sites of a system its Radio system page shows calls, lost calls and control messages of (none picked: all). */
export interface PickedSites {
  picked: number[];
  pick: (ids: number[]) => void;
  /** Whether what's of the site of this name shows. */
  has: (site: string | undefined) => boolean;
}

/** The sites picked (by id, of every system), each system's asked for with what this gives. One pick for a system's whole
 *  page: Active calls, Lost calls and the control channel log show the same sites. Kept by RadioPage, which stays while a
 *  talkgroup's, a radio's or another system's page is shown, so coming back finds it as it was. */
export function usePickedSites(): (sys: DashSystem) => PickedSites {
  const [ids, setIds] = useState<number[]>([]);
  return (sys) => pickedSites(sys, ids, setIds);
}

function pickedSites(sys: DashSystem, ids: number[], setIds: (ids: number[]) => void): PickedSites {
  // (A site gone from Setup, or another system's, isn't picked: with none left, all show.)
  const sites = sys.sites.length > 1 ? sys.sites.filter((x) => x.id !== undefined && ids.includes(x.id)) : [];
  const names = new Set<string | undefined>(sites.map(runningName));
  const pick = (own: number[]) => setIds([...ids.filter((id) => !sys.sites.some((x) => x.id === id)), ...own]);
  return { picked: sites.flatMap((x) => x.id ?? []), pick, has: (site) => !names.size || names.has(site) };
}

/** The page's site pick, on each card it filters: for a system of several sites. */
export function SitesShown({ sys, sites }: { sys: DashSystem; sites: PickedSites }) {
  if (sys.sites.length < 2) return null;
  return (
    <SitePick sites={sys.sites} picked={sites.picked} onPick={sites.pick} label={`Sites of ${sys.name} to show`}>
      Pick one or more to see only their calls and control messages: Active calls, Lost calls and the Control channel log follow the same pick. Lines about the whole system, such as a radio's alias, say no site: they show with All.
    </SitePick>
  );
}

/** A system's calls on the air now (with live audio): on its Radio system page. Newest first, each
 *  keeping its place while it's on the air; `Recording only` leaves out those not recorded, `sites` those of sites not picked. */
export function ActiveCalls({ s, sys, sites }: { s: AppState; sys: DashSystem; sites: PickedSites }) {
  const system = sys.name;
  const id = sys.id ?? null;
  const now = s.status?.nowS ?? 0;
  const [recordingOnly, setRecordingOnly] = useState(false);
  const all = s.calls.filter((c) => c.systemName === system);
  const here = all.filter((c) => sites.has(c.site));
  const calls = here.filter((c) => !recordingOnly || c.state === "recording").sort((a, b) => b.startS - a.startS || a.id - b.id);
  // (Live audio is one system's at a time: this one's, or another's.)
  const mine = s.listen && id !== null && s.listenSystem === id;
  const playingCall = mine && s.nowPlaying ? s.calls.find((c) => c.id === s.nowPlaying?.callId) : undefined;
  const talkerId = playingCall?.sources.at(-1);
  const talker = playingCall && talkerId !== undefined ? { id: unitIdOf(s, system, talkerId), alias: aliasOf(s, system, talkerId) } : null;
  return (
    <section className="panel">
      <header className="panel-head">
        <h2 className="active-title">
          Active calls
          <span className="count">{calls.length === all.length ? all.length : `${calls.length} of ${all.length}`}</span>
        </h2>
        <div className="row">
          <label className="toggle" title="Leave out calls not recorded (encrypted, not in the talkgroup file, ignored…)">
            <input type="checkbox" checked={recordingOnly} onChange={(e) => setRecordingOnly(e.target.checked)} />
            <span>Recording only</span>
          </label>
          {s.listen && !mine && <span className="muted small">Listening: <b>{s.listenSystem === null ? "all systems" : (systemWithId(s.config, s.listenSystem)?.shortName ?? "a removed system")}</b></span>}
          <label className="toggle">
            <input type="checkbox" checked={mine} disabled={id === null} onChange={(e) => setListen(e.target.checked, e.target.checked ? id : null, null)} />
            <span>Listen live</span>
          </label>
          {mine && s.listenTalkgroup !== null && (
            <button className="btn ghost" onClick={() => setListen(true, id, null)}>
              TG {s.listenTalkgroup} only ✕
            </button>
          )}
        </div>
      </header>
      {mine && (
        <div className="now-playing">
          {s.nowPlaying ? <>▶ TG {s.nowPlaying.talkgroup}</> : "Waiting for a call…"}
          {talker && (
            <>
              {" · "}
              <Unit id={talker.id} alias={talker.alias} />
            </>
          )}
        </div>
      )}
      <SitesShown sys={sys} sites={sites} />
      <LiveTable tall empty={calls.length ? undefined : here.length ? "None recording right now." : all.length ? "No calls on the picked sites right now." : "No calls right now."}>
        <table className="calls">
          <thead>
            <tr>
              <th>Talkgroup</th>
              <th>Freq, MHz</th>
              <th>Source</th>
              <th>Time</th>
              <th>State</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {calls.map((c) => {
              const unit = c.sources.at(-1);
              return (
                <tr key={c.id} className={`st-${c.state}${c.emergency ? " emergency" : ""}`}>
                  <td>
                    <button className="linkish" onClick={() => setView("radio", system, "tg", c.talkgroup)} title="This talkgroup's page">
                      <span className="tg">{c.talkgroup}</span>
                      {c.alphaTag && <span className="tag">{c.alphaTag}</span>}
                    </button>
                    <AirTg tg={c.talkgroup} ota={c.talkgroupOta} />
                    {c.emergency && <span className="badge bad">EMERG</span>}
                    {c.site && c.site !== system && <span className="muted small"> · {c.site}</span>}
                    <PatchedWith tgs={c.patched ?? []} />
                    {c.alsoOn?.length ? (
                      <div className="patched small" title="The same call on other sites of its system; the best copy is saved">
                        also on {c.alsoOn.join(", ")}
                      </div>
                    ) : null}
                  </td>
                  <td className="mono">
                    {placeText(c.freqHz, 4)}
                    {c.slot !== null && <span className="muted"> · s{c.slot}</span>}
                    {c.analog && <span className="muted"> · {isAm(s, c) ? "AM" : "FM"}{c.tone ? <> <ToneName code={c.tone} freqHz={c.freqHz} /></> : ""}</span>}
                    {c.nxdn && <span className="muted"> · {c.nxdn.toUpperCase()}{c.ran != null ? ` RAN ${c.ran}` : ""}</span>}
                  </td>
                  <td className="unit-cell">
                    {unit !== undefined ? (
                      <button className="linkish" onClick={() => setView("radio", system, "unit", unit)} title="This radio's page">
                        <Unit id={unitIdOf(s, system, unit)} alias={aliasOf(s, system, unit)} />
                      </button>
                    ) : (
                      "—"
                    )}
                  </td>
                  <td className="mono">{clock(Math.max(0, now - c.startS))}</td>
                  <td>
                    <span className={`dot dot-${c.state}${c.encrypted ? " dot-enc" : ""}`} title={c.state === "recording" ? undefined : "Not recorded"} /> <span className={c.state === "recording" ? "" : "muted"} title={c.state === "recording" ? undefined : "Not recorded"}>{reasonText(c)}</span>
                  </td>
                  <td>
                    {c.state === "recording" && (
                      // (Heard on several sites: one copy plays, from whichever site has it.)
                      <button className="btn ghost small" disabled={id === null} onClick={() => setListen(true, id, c.talkgroup)} title="This talkgroup only">
                        Listen
                      </button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </LiveTable>
    </section>
  );
}

/**
 * A system's control channel log, on its Radio system page: always shown, and filled only
 * while Play is on (every control message as a line costs the recorder). Stop keeps the lines.
 * Of a system of several sites, all their lines or only those of the sites picked (`sites`).
 */
export function Log({ s, sys, sites }: { s: AppState; sys: DashSystem; sites: PickedSites }) {
  const system = sys.name;
  const [show, setShow] = useState<"calls" | "all">("calls");
  const [playing, setPlaying] = useState(false);
  useTopic(playing ? `log:${system}` : null);
  const all = s.log[system] ?? [];
  const mine = all.filter((l) => sites.has(l.site));
  const lines = show === "all" ? mine : mine.filter((l) => /grant|update|release|control|patch|status|sysid|adjacent|error|note|alias|plugin|duplicate/.test(l.kind));
  return (
    <Card
      title="Control channel log"
      className="log"
      actions={
        <>
          {mine.length > 0 && <Figs inline items={[{ k: "Lines", v: mine.length }]} />}
          <label className="toggle" title="Registrations, affiliations and the like, as well as calls">
            <input type="checkbox" checked={show === "all"} onChange={(e) => setShow(e.target.checked ? "all" : "calls")} />
            <span>Unit activity</span>
          </label>
          <button className={`btn log-play${playing ? " on" : " primary"}`} aria-pressed={playing} onClick={() => setPlaying(!playing)}>
            {playing ? "■ Stop" : "▶ Play"}
          </button>
        </>
      }
    >
      <SitesShown sys={sys} sites={sites} />
      {lines.length ? (
        <pre className="log-lines">
          {lines
            .slice(-150)
            .reverse()
            .map((l, i) => (
              <div key={i} className={`k-${l.kind}`}>
                <span className="muted">{l.time ? formatter(LOG_TIME).format(l.time * 1000).padStart(8) : `${l.timeS.toFixed(1).padStart(7)}s`}</span> {l.site && l.site !== system ? <span className="muted">[{l.site}] </span> : null}
                {l.text}
              </div>
            ))}
        </pre>
      ) : (
        <p className="log-empty">{playing ? "Waiting for control messages…" : mine.length ? "Only unit activity so far: tick Unit activity to see it" : all.length ? "No control messages from the picked sites" : "▶ Play shows each control message as it's decoded"}</p>
      )}
    </Card>
  );
}
