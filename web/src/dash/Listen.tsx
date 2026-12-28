// Listen: a scanner over the recorded calls. The display and its buttons
// (live feed, hold, avoid, pause, replay, skip), the recent calls to pick
// from, and which systems and talkgroups to hear. See listen.ts.

import { useEffect, useMemo, useState, type ReactNode } from "react";
import { formatMhz, siteNameOf, systemColor } from "../config.ts";
import { clockAt, formatter, num } from "../fmt.ts";
import { Info } from "../charts.tsx";
import { downloadCall, useSelect, web, type AppState } from "../controller.ts";
import {
  avoid,
  avoided,
  holdSystem,
  holdTalkgroup,
  clearFound,
  letGo,
  loadOlder,
  loadRadios,
  playable,
  playNow,
  replay,
  seek,
  setAll,
  setFeed,
  setSites,
  setSystemOn,
  setTalkgroupsOn,
  skip,
  subject,
  systemOf,
  tgKey,
  togglePause,
  useListen,
  selected,
  type Selection,
} from "../listen.ts";
import { merge } from "../callPages.ts";
import type { CallEntry, Config, RecordingOverride, System } from "../protocol.ts";
import { radioKey, radiosNamed, unitIdMatches, type RadioRef } from "../units.ts";
import { BrowserStorage } from "../web/BrowserStorage.tsx";
import { signalNames, SignalChips } from "../Signals.tsx";
import { aliasOf, AirTg, Unit, unitIdOf } from "./Calls.tsx";
import { CallQuality } from "./CallQuality.tsx";
import { Products } from "./Products.tsx";
import { productsText } from "../products.ts";

/** What the Listen page reads of the store (the page selects only this). */
type ListenState = Pick<AppState, "connected" | "config" | "units" | "mdcUnits" | "unitNames" | "talkgroups">;

/** A talkgroup as the scanner shows it. */
interface Tg {
  system: string;
  talkgroup: number;
  key: string;
  alphaTag: string;
  description: string;
  tag: string;
  group: string;
}

/**
 * The systems whose calls' audio isn't kept (Keep .wav and Keep .m4a off:
 * theirs or the Recording tab's): it's deleted once the plugins are done, so
 * there's nothing to play. (In the browser every call's is kept.)
 */
export function audioNotKept(config: Config | null): string[] {
  if (web || !config) return [];
  const kept = (o: RecordingOverride | undefined) => (o?.archiveWav ?? config.recording.archiveWav) || (o?.archiveM4a ?? config.recording.archiveM4a);
  return [...config.systems, ...config.conventional].filter((x) => x.enabled && !kept(x.recording)).map((x) => x.shortName);
}

/**
 * Every system and talkgroup there is to hear: each system's talkgroup file,
 * and what calls were heard on (conventional channels, talkgroups not in a
 * file). Not the systems whose audio isn't kept.
 */
function catalog(s: Pick<AppState, "config" | "talkgroups">, calls: CallEntry[]): Map<string, Tg[]> {
  const out = new Map<string, Map<number, Tg>>();
  const silent = new Set(audioNotKept(s.config));
  const sys = (name: string) => out.get(name) ?? out.set(name, new Map()).get(name)!;
  for (const x of s.config?.systems ?? []) {
    if (!x.enabled || silent.has(x.shortName)) continue;
    const name = x.shortName;
    const m = sys(name);
    for (const t of s.talkgroups[name] ?? []) {
      if (!t.ignore && !m.has(t.number)) m.set(t.number, { system: name, talkgroup: t.number, key: tgKey(name, t.number), alphaTag: t.alphaTag, description: t.description, tag: t.tag, group: t.category });
    }
  }
  for (const v of s.config?.conventional ?? []) if (v.enabled && !silent.has(v.shortName)) sys(v.shortName);
  for (const c of calls) {
    const name = systemOf(c);
    if (silent.has(name)) continue;
    const m = sys(name);
    const r = c.record;
    if (!m.has(r.talkgroup)) {
      m.set(r.talkgroup, {
        system: name,
        talkgroup: r.talkgroup,
        key: tgKey(name, r.talkgroup),
        alphaTag: r.talkgroup_tag ?? "",
        description: r.talkgroup_description ?? "",
        tag: r.talkgroup_group_tag ?? "",
        group: r.talkgroup_group ?? "",
      });
    }
  }
  return new Map([...out].map(([name, m]) => [name, [...m.values()].sort((a, b) => a.talkgroup - b.talkgroup)]));
}

const labelOf = (c: CallEntry) => c.record.talkgroup_tag || `TG ${c.record.talkgroup}`;
const timeOf = (ms: number) => clockAt(ms / 1000, true);
const mmss = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

/** The radio that spoke first, by name when known. */
function unitOf(s: ListenState, c: CallEntry): ReactNode {
  const u = c.record.srcList?.find((x) => x.src > 0);
  if (!u) return null;
  return <Unit id={unitIdOf(s, systemOf(c), u.src)} alias={aliasOf(s, systemOf(c), u.src, u.tag || u.tag_ota)} />;
}

/**
 * Whether the calls list's filter `f` (trimmed, lower case) finds call `c`: by its talkgroup (number or name),
 * what was decoded from it, a radio that talked on it, by ID as shown (units.ts unitIdMatches) or by name
 * (the name shown, or the talker alias heard), or a signal it carried (by name or id).
 */
export function callMatches(s: Pick<AppState, "config" | "units" | "mdcUnits" | "unitNames">, c: CallEntry, f: string): boolean {
  const r = c.record;
  const system = systemOf(c);
  const radio = (u: NonNullable<typeof r.srcList>[number]) =>
    unitIdMatches(s.mdcUnits[system], u.src, f) || [aliasOf(s, system, u.src, u.tag || u.tag_ota), u.tag, u.tag_ota].some((x) => !!x && x.toLowerCase().includes(f));
  return (
    String(r.talkgroup).includes(f) ||
    labelOf(c).toLowerCase().includes(f) ||
    (r.talkgroup_description ?? "").toLowerCase().includes(f) ||
    productsText(c).toLowerCase().includes(f) ||
    (r.srcList ?? []).some((u) => u.src > 0 && radio(u)) ||
    signalNames(s.config, system, r.signals ?? []).some((x) => x.name.toLowerCase().includes(f) || x.id.toLowerCase().includes(f))
  );
}

function Led({ color, blink }: { color: string; blink?: boolean }) {
  return <span className={`led${blink ? " blink" : ""}`} style={{ background: color, color }} aria-hidden="true" />;
}

function Display({ s }: { s: ListenState }) {
  const l = useListen((x) => x);
  const c = l.playing;
  if (!c) {
    return (
      <div className="scan-display idle">
        <div className="scan-label">{!s.connected ? "No link" : l.feed ? (l.paused ? "Paused" : "Scanning…") : "Feed off"}</div>
        <div className="muted">
          {!s.connected ? "Recorder not connected" : l.feed ? "New calls play here" : "Turn on Live feed, or pick a call"}
        </div>
      </div>
    );
  }
  const r = c.record;
  const system = systemOf(c);
  const sub = [r.talkgroup_description, r.talkgroup_group_tag, r.talkgroup_group].filter((x, i, a) => x && a.indexOf(x) === i);
  const pct = l.duration > 0 ? Math.min(100, (100 * l.position) / l.duration) : 0;
  return (
    <div className="scan-display">
      <div className="scan-top">
        <Led color={systemColor(s.config, system)} blink={l.paused} />
        <span className="scan-sys">{system}</span>
        {r.emergency ? <span className="badge bad">EMERG</span> : null}
        <SignalChips system={system} ids={r.signals ?? []} />
        <span className="spacer" />
        <span className="mono muted">{timeOf(r.start_time_ms)}</span>
        <button className="btn ghost small" onClick={() => void downloadCall(c.path, "wav")} title="Save this call's audio">
          Save
        </button>
      </div>
      <div className="scan-label" title={`Talkgroup ${r.talkgroup}`}>
        {labelOf(c)}
      </div>
      {sub.length > 0 && <div className="scan-sub">{sub.join(" · ")}</div>}
      <dl className="scan-fields">
        <div>
          <dt>TGID</dt>
          <dd className="mono">
            {r.talkgroup}
            <AirTg tg={r.talkgroup} ota={r.talkgroup_ota} />
          </dd>
        </div>
        <div>
          <dt>Freq</dt>
          <dd className="mono">{r.freq ? formatMhz(r.freq, 4) : "—"}</dd>
        </div>
        <div>
          <dt>Unit</dt>
          <dd className="mono">{unitOf(s, c) || "—"}</dd>
        </div>
        <div>
          <dt>Length</dt>
          <dd className="mono">
            {mmss(l.position)} / {mmss(l.duration)}
          </dd>
        </div>
      </dl>
      <div
        className="scan-progress"
        role="slider"
        aria-label="Position"
        aria-valuemin={0}
        aria-valuemax={Math.round(l.duration)}
        aria-valuenow={Math.round(l.position)}
        onClick={(e) => {
          const b = e.currentTarget.getBoundingClientRect();
          seek(((e.clientX - b.left) / b.width) * l.duration);
        }}
      >
        <span style={{ width: `${pct}%`, background: systemColor(s.config, system) }} />
      </div>
    </div>
  );
}

function Controls() {
  const l = useListen((x) => ({ playing: x.playing, played: x.played, sel: x.sel, feed: x.feed, paused: x.paused }));
  const c = subject(l as Parameters<typeof subject>[0]);
  const hold = l.sel.hold;
  const key = c ? tgKey(systemOf(c), c.record.talkgroup) : null;
  const isAvoided = key !== null && avoided(l.sel, key);
  const timed = key !== null && isAvoided && l.sel.avoid[key] !== 0;
  const b = (label: string, onClick: () => void, opts: { on?: boolean; disabled?: boolean; title?: string } = {}) => (
    <button className={`scan-btn${opts.on ? " on" : ""}`} onClick={onClick} disabled={opts.disabled} aria-pressed={opts.on} title={opts.title}>
      {label}
    </button>
  );
  return (
    <div className="scan-controls">
      <button className={`scan-feed${l.feed ? " on" : ""}`} onClick={() => setFeed(!l.feed)} aria-pressed={l.feed}>
        <span className="scan-feed-dot" />
        Live feed {l.feed ? "on" : "off"}
      </button>
      <div className="scan-grid">
        {b("Hold sys", holdSystem, { on: hold?.talkgroup === null, disabled: !c && !hold, title: "Only this system" })}
        {b("Hold TG", holdTalkgroup, { on: hold !== null && hold.talkgroup !== null, disabled: !c && !hold, title: "Only this talkgroup" })}
        {b(l.paused ? "Resume" : "Pause", togglePause, { on: l.paused, disabled: !l.playing && !l.feed })}
        {b("Replay", replay, { disabled: !c, title: "Play the current call from the start, or the last one again" })}
        {b("Skip", skip, { disabled: !l.playing })}
        {b(isAvoided && !timed ? "Avoided" : "Avoid", () => avoid(0), { on: isAvoided && !timed, disabled: !c, title: "Stop playing this talkgroup (again: play it again)" })}
      </div>
      <div className="scan-avoid-times">
        <span className="muted small">Avoid for</span>
        {[30, 60, 120].map((m) => (
          <button key={m} className="btn ghost small" onClick={() => avoid(m)} disabled={!c}>
            {m} min
          </button>
        ))}
      </div>
    </div>
  );
}

function Recent({ s }: { s: ListenState }) {
  const played = useListen((x) => x.played);
  if (!played.length) return null;
  return (
    <div className="scan-recent">
      <h2>Recent</h2>
      {played.map((c) => (
        <button key={c.path} className="scan-recent-row" onClick={() => playNow(c)} title="Play again">
          <span className="mono muted">{timeOf(c.record.start_time_ms)}</span>
          <Led color={systemColor(s.config, systemOf(c))} />
          <span className="scan-recent-tg">{labelOf(c)}</span>
          <span className="muted small">{systemOf(c)}</span>
        </button>
      ))}
    </div>
  );
}

function Scanner({ s }: { s: ListenState }) {
  const l = useListen((x) => ({ feed: x.feed, queue: x.queue.length, missed: x.missed, hold: x.sel.hold, sel: x.sel }));
  const status = !s.connected ? "No link" : l.feed ? "Live" : "Feed off";
  return (
    <section className="panel scanner">
      <header className="scan-head">
        <span className={`scan-status ${!s.connected ? "bad" : l.feed ? "live" : "off"}`}>{status}</span>
        {l.hold && (
          <span className="chip small">
            Holding {l.hold.system}
            {l.hold.talkgroup !== null ? ` TG ${l.hold.talkgroup}` : ""}
          </span>
        )}
        <span className="spacer" />
        {l.missed > 0 && <span className="small warn-text">{l.missed} missed</span>}
        <span className="small muted" title="Calls waiting to play">
          Queued <b className="mono">{l.queue}</b>
        </span>
      </header>
      <Display s={s} />
      <Controls />
      <Recent s={s} />
    </section>
  );
}

// ── the calls ────────────────────────────────────────────────────────────────

/** Why systems are missing from Listen: their calls' audio isn't kept. */
function NoAudio({ config }: { config: Config | null }) {
  const systems = audioNotKept(config);
  if (!systems.length) return null;
  const one = systems.length === 1;
  return (
    <div className="banner subtle">
      <span>
        <b>{systems.join(", ")}</b> · no audio kept
        <Info>
          {one ? "Its" : "Their"} calls' audio is deleted once the plugins are done with it (Keep .wav and Keep .m4a are off), so there's nothing to play. To hear {one ? "it" : "them"}, turn on Keep .wav or Keep .m4a in Setup, under Archive on {one ? "the system's" : "each system's"} card or on the Recording tab.
        </Info>
      </span>
    </div>
  );
}

function CallList({ s }: { s: ListenState }) {
  const l = useListen((x) => ({ calls: x.calls, found: x.found, radioCursors: x.radioCursors, loadingRadios: x.loadingRadios, radioError: x.radioError, sel: x.sel, queue: x.queue, playing: x.playing, loadingOlder: x.loadingOlder, moreOlder: x.moreOlder }));
  const [onlySelected, setOnlySelected] = useState(true);
  const [onlySignals, setOnlySignals] = useState(false);
  const [filter, setFilter] = useState("");
  const f = filter.trim().toLowerCase();
  // The radios the filter names: their calls are looked up in the call store too, not only among those loaded.
  const named = useMemo(() => radiosNamed(f, s.unitNames, s.units, s.mdcUnits), [f, s.unitNames, s.units, s.mdcUnits]);
  const searching = named.radios.length > 0;
  useEffect(() => {
    if (!searching) return void clearFound();
    const t = setTimeout(() => loadRadios(named.radios), 400);
    return () => clearTimeout(t);
  }, [named, searching, l.loadingRadios]);
  const all = useMemo(() => (l.found.length ? merge(l.calls, l.found, Infinity) : l.calls), [l.calls, l.found]);
  const multi = new Set(all.map(systemOf)).size > 1;
  const queued = useMemo(() => new Set(l.queue.map((c) => c.path)), [l.queue]);
  // (Signals only is there once a system has signals, and counts only then.)
  const signals = [...(s.config?.systems ?? []), ...(s.config?.conventional ?? [])].some((x) => !!x.signals?.length);
  const rows = useMemo(() => {
    return all.filter(
      (c) =>
        // (A data call has no audio: listed for what was decoded from it.)
        (playable(c) || !!c.products?.length) &&
        (!onlySelected || selected(l.sel, c)) &&
        (!onlySignals || !signals || !!c.record.signals?.length) &&
        (!f || callMatches(s, c, f)),
    );
  }, [all, l.sel, onlySelected, onlySignals, signals, f, s.config, s.units, s.mdcUnits, s.unitNames]);
  const oldest = (searching ? rows : l.calls).at(-1)?.record.start_time_ms;
  const moreFound = named.radios.some((r) => l.radioCursors[radioKey(r)] !== null);
  const radioLabel = (r: RadioRef) => (r.system ? `${aliasOf(s, r.system, r.unit) ?? unitIdOf(s, r.system, r.unit)} (${r.system})` : `radio ${r.unit}`);
  return (
    <>
      <div className="row listen-tools">
        <input className="search" placeholder="Filter talkgroup, radio or text…" value={filter} onChange={(e) => setFilter(e.target.value)} />
        <label className="toggle" title="Only the calls Live feed would play: of the systems, sites and talkgroups picked">
          <input type="checkbox" checked={onlySelected} onChange={(e) => setOnlySelected(e.target.checked)} />
          <span>Selected only</span>
        </label>
        {signals && (
          <label className="toggle" title="Only the calls that carried one of a system's signals (a page, an alert tone)">
            <input type="checkbox" checked={onlySignals} onChange={(e) => setOnlySignals(e.target.checked)} />
            <span>Signals only</span>
          </label>
        )}
      </div>
      {(searching || named.over > 0) && (
        <p className="muted small listen-found">
          {!searching
            ? `${named.over} radios match: type more of a name to look in the stored calls`
            : l.radioError
              ? `${named.radios.map(radioLabel).join(", ")}: ${l.radioError}`
              : `Stored calls of ${named.radios.map(radioLabel).join(", ")}${l.loadingRadios ? " · looking…" : ""}`}
        </p>
      )}
      {rows.length === 0 ? (
        <p className="empty">{l.calls.length ? "No calls match." : "No recorded calls yet."}</p>
      ) : (
        <ul className="listen-calls">
          {rows.slice(0, 500).map((c) => {
            const playing = l.playing?.path === c.path;
            return (
              <li key={c.path}>
                <button className={playing ? "playing" : ""} onClick={() => playable(c) && playNow(c)} aria-current={playing || undefined}>
                  <span className="mono muted">{timeOf(c.record.start_time_ms)}</span>
                  <Led color={systemColor(s.config, systemOf(c))} />
                  <span className="lc-tg">
                    <span className="lc-name">{labelOf(c)}</span>
                    {c.record.emergency ? <span className="badge bad">EMERG</span> : null}
                    <SignalChips system={systemOf(c)} ids={c.record.signals ?? []} />
                    <span className="muted small lc-sub">
                      {multi ? `${systemOf(c)} · ` : ""}
                      {unitOf(s, c) || `TG ${c.record.talkgroup}`}
                    </span>
                  </span>
                  <span className="mono small muted">{num(c.record.call_length_ms / 1000, 0)} s</span>
                  <span className="lc-state small">{playing ? "▶ playing" : queued.has(c.path) ? "queued" : ""}</span>
                </button>
                <Products call={c} />
                <CallQuality call={c} />
              </li>
            );
          })}
        </ul>
      )}
      <footer className="listen-more">
        {rows.length > 500 && <span className="muted small">Newest 500 </span>}
        {searching ? (
          moreFound ? (
            <button className="btn ghost" onClick={() => loadRadios(named.radios, true)} disabled={l.loadingRadios || !s.connected}>
              {l.loadingRadios ? "Loading…" : "Load older"}
            </button>
          ) : (
            <span className="muted small">No older calls</span>
          )
        ) : l.moreOlder === false ? (
          <span className="muted small">No older calls</span>
        ) : (
          <button className="btn ghost" onClick={loadOlder} disabled={l.loadingOlder || !s.connected}>
            {l.loadingOlder ? "Loading…" : "Load older"}
          </button>
        )}
        {oldest !== undefined && <span className="muted small">Back to <b>{formatter({ weekday: "short", hour: "2-digit", minute: "2-digit" }).format(oldest)}</b></span>}
      </footer>
    </>
  );
}

// ── what to hear ─────────────────────────────────────────────────────────────

/** On, off or some, for a set of talkgroups. */
function share(sel: Selection, tgs: Tg[]): "on" | "off" | "some" {
  const on = tgs.filter((t) => !sel.offSystems.includes(t.system) && !sel.offTalkgroups.includes(t.key)).length;
  return on === tgs.length ? "on" : on === 0 ? "off" : "some";
}

function Chips({ title, by, sel, tgs, known }: { title: string; by: (t: Tg) => string; sel: Selection; tgs: Tg[]; known: string[] }) {
  const groups = useMemo(() => {
    const m = new Map<string, Tg[]>();
    for (const t of tgs) {
      const g = by(t);
      if (g) m.set(g, [...(m.get(g) ?? []), t]);
    }
    return [...m].sort((a, b) => a[0].localeCompare(b[0]));
  }, [tgs]);
  if (groups.length < 2) return null;
  return (
    <div className="tg-chips">
      <h2>{title}</h2>
      <div className="filter-row">
        {groups.map(([name, list]) => {
          const st = share(sel, list);
          return (
            <button key={name} className={`btn ghost small chip3 ${st}`} onClick={() => setTalkgroupsOn(list.map((t) => t.key), st !== "on", known)} aria-pressed={st === "some" ? "mixed" : st === "on"}>
              {name}
            </button>
          );
        })}
      </div>
    </div>
  );
}

/** Which of a system's sites to hear: all, or the calls those picked heard. */
function SitePick({ sys, picked }: { sys: System; picked: number[] }) {
  const ids = sys.sites.flatMap((x) => x.id ?? []);
  const toggle = (id: number) => {
    const next = picked.includes(id) ? picked.filter((x) => x !== id) : [...picked, id];
    setSites(sys.shortName, next.length === ids.length ? [] : next);
  };
  return (
    <div className="tg-sites" role="group" aria-label={`Sites of ${sys.shortName} to hear`}>
      <span className="muted small">Sites</span>
      <button type="button" className={`chip tick${picked.length ? "" : " on"}`} aria-pressed={!picked.length} onClick={() => setSites(sys.shortName, [])}>
        All
      </button>
      {sys.sites.map((x, i) => {
        const on = x.id !== undefined && picked.includes(x.id);
        return (
          <button type="button" key={x.id ?? `new${i}`} className={`chip tick${on ? " on" : ""}`} aria-pressed={on} disabled={x.id === undefined} onClick={() => toggle(x.id!)}>
            {siteNameOf(sys, x)}
          </button>
        );
      })}
      <Info label="Sites">Pick one or more to hear only the calls they heard. A call several sites heard plays its best copy, whichever site that came from.</Info>
    </div>
  );
}

export function Talkgroups({ s }: { s: ListenState }) {
  const l = useListen((x) => ({ calls: x.calls, sel: x.sel }));
  const cat = useMemo(() => catalog(s, l.calls), [s.config, s.talkgroups, l.calls]);
  const [filter, setFilter] = useState("");
  const all = useMemo(() => [...cat.values()].flat(), [cat]);
  const known = useMemo(() => all.map((t) => t.key), [all]);
  const f = filter.trim().toLowerCase();
  const match = (t: Tg) => !f || String(t.talkgroup).includes(f) || `${t.alphaTag} ${t.description} ${t.tag} ${t.group}`.toLowerCase().includes(f);
  const sel = l.sel;
  const now = Date.now();
  const avoids = Object.entries(sel.avoid).filter(([k]) => avoided(sel, k, now));
  const name = (k: string) => {
    const t = all.find((x) => x.key === k);
    return t ? `${t.alphaTag || `TG ${t.talkgroup}`}${cat.size > 1 ? ` (${t.system})` : ""}` : k;
  };
  return (
    <>
      <div className="row listen-tools">
        <input className="search" placeholder="Find talkgroup…" value={filter} onChange={(e) => setFilter(e.target.value)} />
        <span className="spacer" />
        <button className="btn ghost small" onClick={() => setAll(true, [], [])}>
          All on
        </button>
        <button className="btn ghost small" onClick={() => setAll(false, [...cat.keys()], all.map((t) => t.key))}>
          All off
        </button>
      </div>
      {sel.hold && (
        <div className="banner subtle">
          <span title="Only it plays">
            Holding <b>{sel.hold.system}</b>
            {sel.hold.talkgroup !== null ? <> · TG <b>{sel.hold.talkgroup}</b></> : null}
          </span>
          <button className="btn ghost small" onClick={sel.hold.talkgroup === null ? holdSystem : holdTalkgroup}>
            Release
          </button>
        </div>
      )}
      {avoids.length > 0 && (
        <div className="tg-chips">
          <h2>Avoided</h2>
          <div className="filter-row">
            {avoids.map(([k, until]) => (
              <button key={k} className="btn ghost small" onClick={() => letGo(k)} title="Play it again">
                {name(k)}
                <span className="muted"> {until ? `until ${clockAt(until / 1000)}` : ""} ✕</span>
              </button>
            ))}
          </div>
        </div>
      )}
      <Chips title="Groups" by={(t) => t.group} sel={sel} tgs={all} known={known} />
      <Chips title="Tags" by={(t) => t.tag} sel={sel} tgs={all} known={known} />
      {[...cat].map(([system, tgs]) => {
        const sysOn = !sel.offSystems.includes(system);
        const shown = tgs.filter(match);
        const sys = s.config?.systems.find((x) => x.shortName === system);
        const sites = sys?.sites.length ?? 0;
        if (f && !shown.length) return null;
        return (
          <div key={system} className="tg-system">
            <label className="tg-system-head">
              <input type="checkbox" checked={sysOn} onChange={(e) => setSystemOn(system, e.target.checked)} />
              <Led color={systemColor(s.config, system)} />
              <b>{system}</b>
              {sites > 1 && <span className="chip small" title="A call plays whichever site it was kept from">{sites} sites</span>}
              <span className="muted small">
                <b>{sysOn ? tgs.filter((t) => !sel.offTalkgroups.includes(t.key)).length : 0}</b> of {tgs.length} talkgroups
              </span>
            </label>
            {sys && sites > 1 && <SitePick sys={sys} picked={sel.onlySites[system] ?? []} />}
            <div className="tg-grid">
              {shown.map((t) => {
                // (Ticked: heard. A system that's off has none; ticking one brings it back.)
                const on = sysOn && !sel.offTalkgroups.includes(t.key);
                return (
                  <label key={t.key} className={`tg-cell${avoided(sel, t.key, now) ? " avoided" : ""}`} title={[t.description, t.tag, t.group].filter(Boolean).join(" · ")}>
                    <input type="checkbox" checked={on} onChange={(e) => setTalkgroupsOn([t.key], e.target.checked, known)} />
                    <span className="tg-cell-name">{t.alphaTag || `TG ${t.talkgroup}`}</span>
                    <span className="mono muted small">{t.talkgroup}</span>
                  </label>
                );
              })}
            </div>
          </div>
        );
      })}
    </>
  );
}

/** `tab`: the side panel's tab to open on (the calls). */
export function ListenPage({ tab: first = "calls" }: { tab?: "calls" | "talkgroups" } = {}) {
  const s: ListenState = useSelect((x) => ({ connected: x.connected, config: x.config, units: x.units, mdcUnits: x.mdcUnits, unitNames: x.unitNames, talkgroups: x.talkgroups }));
  const [tab, setTab] = useState<"calls" | "talkgroups">(first);
  const off = useListen((x) => x.sel.offSystems.length + x.sel.offTalkgroups.length + Object.keys(x.sel.onlySites).length);
  return (
    <div className="listen">
      <Scanner s={s} />
      <section className="panel listen-side">
        <div className="tabs listen-tabs" role="tablist">
          <button role="tab" aria-selected={tab === "calls"} className={tab === "calls" ? "on" : ""} onClick={() => setTab("calls")}>
            Calls
          </button>
          <button role="tab" aria-selected={tab === "talkgroups"} className={tab === "talkgroups" ? "on" : ""} onClick={() => setTab("talkgroups")}>
            Talkgroups{off ? <span className="muted small"> · some off</span> : null}
          </button>
        </div>
        <NoAudio config={s.config} />
        {tab === "calls" ? <CallList s={s} /> : <Talkgroups s={s} />}
        {web && (
          <footer className="panel-foot muted small">
            <BrowserStorage />
          </footer>
        )}
      </section>
    </div>
  );
}
