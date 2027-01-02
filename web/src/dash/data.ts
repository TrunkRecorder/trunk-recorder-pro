// What the dashboard pages share: the series' names, the systems and
// sources as one list, the history and "the usual" for a series, and the
// health rules — plain functions returning a level and why, the why worded as
// a hint (what it means, what to try).

import { activeSystems, siteActive, siteNameOf, SOURCE_KINDS, sourceIndex, sourceTitle, usableHalfWidth } from "../config.ts";
import { isRecording, can, pluginOn, setView, snapshot, statsQuery, systemWithId, useApp, useHistorySince, usePolled, type AppState, type View } from "../controller.ts";
import { dur, formatMhz, keyPart, num, pct, signed } from "../fmt.ts";
import { keepsSites, parseLabel, seriesKeys } from "../rules.ts";
import { SPANS } from "../spans.gen.ts";
import { seriesPoints } from "../series.ts";
import type { Level } from "../charts.tsx";
import { THRESHOLDS } from "../problems.gen.ts";
import { CODECS, SYSTEM_KINDS, type SystemKind } from "../systemKinds.gen.ts";
import { copyName, copyRuntime } from "../pluginSettings.ts";
import type { Config, FolderRow, PluginInfo, Problem, ProblemAbout, SeriesData, SiteDetail, SiteStatus, SourceStatus, StatsRange, StorageSettings, SystemStatus } from "../protocol.ts";

// ── series names (crates/trunk-app/src/stats) ────────────────────────────────

export const K = {
  /** A system's series, by the key the recorder gives it (DashSystem.key). */
  sys: (x: { key: string }, k: string) => `${x.key}/${k}`,
  /** A site's control channel series, by its key (the recorder's SiteKey::stats_key). */
  cc: (site: DashSite, k: string) => `${site.key}/cc/${k}`,
  /** A source's series, by the key the recorder gave it (SourceStatus.key; none until its radio opens: ""). */
  src: (src: SourceStatus, k: string) => (src.key ? `${src.key}/${k}` : ""),
  plg: (id: string, k: string) => `plg/${keyPart(id)}/${k}`,
};

/** Series `name` under each of `scopes` (a system's, a site's: `[site.key]`). */
export const scoped = (scopes: string[], name: string) => scopes.map((k) => `${k}/${name}`);

/** Voice series `name` (`frames`, `bad`, `errors`) of every codec under `scopes`. */
export const voiceKeys = (scopes: string[], name: string) => CODECS.flatMap((c) => scoped(scopes, `voice/${c}/${name}`));

/** [`recentAvg`] of `keys`, added up (null: none of them has any). */
export function recentSum(keys: string[], sinceS: number): number | null {
  const v = keys.map((k) => recentAvg(k, sinceS)).filter((x): x is number => x !== null);
  return v.length ? v.reduce((a, b) => a + b, 0) : null;
}

/** History series `keys` added up step by step (each step null where none of them has a value). */
export function sumSeries(hist: Record<string, SeriesData> | null | undefined, keys: string[]): SeriesData | undefined {
  const all = keys.map((k) => hist?.[k]).filter((x): x is SeriesData => !!x);
  if (!all.length) return undefined;
  const [a] = all;
  const same = all.filter((x) => x.t0 === a.t0 && x.stepS === a.stepS);
  const v = a.v.map((_, i) => {
    const xs = same.map((x) => x.v[i]).filter((x): x is number => x !== null);
    return xs.length ? xs.reduce((p, q) => p + q, 0) : null;
  });
  return { ...a, v, lo: v.map(() => null), hi: v.map(() => null) };
}

/** A value now, from the latest stats / host message. */
export function val(s: AppState, key: string): number | null {
  const v = s.stats?.values[key] ?? s.host?.values[key];
  return v === undefined ? null : v;
}

/** One counter's rate over another's, live, over the last `sinceS` (a total of ms over a count of calls: their average). Null when the count didn't move. */
export function perLive(sum: string, count: string, sinceS: number): number | null {
  const n = recentAvg(count, sinceS) ?? 0;
  return n > 0 ? (recentAvg(sum, sinceS) ?? 0) / n : null;
}

/** The same over a span of history (`useHistory`'s series). */
export function perIn(hist: Record<string, SeriesData> | null | undefined, sum: string, count: string): number | null {
  const n = total(hist?.[count]) ?? 0;
  return n > 0 ? (total(hist?.[sum]) ?? 0) / n : null;
}

/** The average of a live series over the last `sinceS` seconds. */
export function recentAvg(key: string, sinceS: number): number | null {
  const { v } = seriesPoints(key, sinceS);
  return v.length ? v.reduce((a, b) => a + b, 0) / v.length : null;
}

// ── systems and sources ──────────────────────────────────────────────────────

export interface DashSystem {
  /** Its id (the config's): what the recorder's problems and status name it by. */
  id?: number;
  name: string;
  /** Where its series are (`sys/<short name>`, the recorder's): see [`K.sys`]. */
  key: string;
  kind: SystemKind | "conventional";
  /** The running system's status (trunked, once a control channel is open). */
  status: SystemStatus | null;
  /** Its sites being recorded (a conventional system: none). */
  sites: DashSite[];
  /** Where its copies of calls are counted (`<key>/calls/…`, `<key>/voice/…`): each site's key,
   * or (conventional) each channel's. A system's figures are their sum ([`scoped`]). */
  scopes: string[];
  /** Its switch: off while recording goes on without it, nothing of it runs (its radios stay open). */
  enabled: boolean;
  /** Where its talkgroups and radios are heard is kept, by site: several sites, and the storage settings keep it (the recorder's `StorageSettings::keeps_sites`). */
  bySite?: boolean;
}

/** One site of a dashboard system. */
export interface DashSite {
  /** Its id (the config's): what the recorder's problems name it by. */
  id?: number;
  name: string;
  /** Where its control channel's series are: see [`K.cc`]. */
  key: string;
  /** Its status, once its control channel is open. */
  status: SiteStatus | null;
}

/** Every system set up (trunked, then conventional with channels), with its sites and its status while running: each
 *  matched to its status by id, and its series by the keys the recorder gives them (the running site's own, else the
 *  config's, Config::series_keys). */
export function dashSystems(s: AppState): DashSystem[] {
  if (!s.config) return [];
  const keys = new Map(seriesKeys(s.config).map((k) => [k.id, k]));
  const statusOf = (id: number | undefined) => s.status?.systems.find((y) => y.id === id) ?? null;
  // Switched off, but part of this recording: its card stays, not recording (the switch just turned, or the status says so).
  const offNow = (id: number | undefined) => running(s) && !!statusOf(id);
  const active = new Set(activeSystems(s.config));
  const out: DashSystem[] = s.config.systems
    .filter((x) => active.has(x) || offNow(x.id))
    .map((x) => {
      const status = statusOf(x.id);
      const own = keys.get(x.id ?? 0);
      const sites = x.sites.filter(siteActive).map((site) => {
        const st = status?.sites.find((y) => y.siteId === site.id) ?? null;
        return { id: site.id, name: siteNameOf(x, site), key: st?.key ?? own?.sites.find(([id]) => id === site.id)?.[1] ?? "", status: st };
      });
      const enabled = active.has(x) && status?.enabled !== false;
      const bySite = sites.length > 1 && keepsSites(s.config!);
      return { id: x.id, name: x.shortName, key: status?.key ?? own?.key ?? "", kind: (x.type ?? "p25") as DashSystem["kind"], status, sites, scopes: sites.map((y) => y.key), enabled, bySite };
    });
  for (const c of s.config.conventional) {
    if (!c.channels.some((ch) => ch.enabled)) continue;
    if (c.enabled === false && !offNow(c.id)) continue;
    const status = statusOf(c.id);
    const own = keys.get(c.id ?? 0);
    out.push({ id: c.id, name: c.shortName, key: status?.key ?? own?.key ?? "", kind: "conventional", status, sites: [], scopes: own?.channels ?? [], enabled: c.enabled !== false && status?.enabled !== false });
  }
  return out;
}

/** The name the recorder says a site by (its calls', channels' and log lines'): the one it runs with, a name given in
 *  Setup since being used only from the next Start. */
export const runningName = (x: DashSite) => x.status?.name ?? x.name;

/** A site as the dashboard names it beside others': "dcfd" (the one named as its system), "dcfd/south". */
export const siteTitle = (system: string, site: string) => (site === system ? system : `${system}/${site}`);

/** A running site, with its system's short name and its title ([`siteTitle`]). */
export type RunningSite = SiteStatus & { shortName: string; systemId: number; label: string };

/** A running site with its detail (decodeDetail: what its control channel announces). */
export type DetailedSite = RunningSite & SiteDetail;

/** Every running site, its system's in order. */
export function runningSites(systems: SystemStatus[]): RunningSite[] {
  return systems.flatMap((y) => y.sites.map((x) => ({ ...x, shortName: y.shortName, systemId: y.id, label: siteTitle(y.shortName, x.name) })));
}

/** A system's kind as people write it: the recorder's table's, and conventional. */
export const KIND_LABEL: Record<DashSystem["kind"], string> = { ...(Object.fromEntries(Object.entries(SYSTEM_KINDS).map(([k, v]) => [k, v.label])) as Record<SystemKind, string>), conventional: "Conventional" };

export const running = (s: AppState) => isRecording(s.phase);

// ── history ──────────────────────────────────────────────────────────────────

/** `series` over `range`, asked again while shown (every minute for an hour's span, else every 5). */
export function useHistory(series: string[], range: StatsRange, points?: number): Record<string, SeriesData> | null {
  const key = `${series.join("|")}@${range}@${points ?? ""}`;
  const r = usePolled(key, () => statsQuery(series, range, points), range === "10m" ? 20_000 : range === "1h" ? 60_000 : 300_000);
  return r?.series ?? null;
}

/** The spans a chart's picker offers, and the days of history each needs (the recorder's SPANS). */
const RANGE_DAYS = (["1h", "24h", "7d", "30d", "90d", "1y"] as const).map((v) => ({ v, label: SPANS[v].label, days: SPANS[v].s / 86400 }));

/**
 * The spans a chart can show: a week from memory; with a store (`history`), as far as it keeps
 * (`storage.statsDays`; 0: all). Past a week, only those the history reaches into (`since`, Unix s;
 * null: not known yet): a span offered shows more than the one before it, not the same days again (#389).
 */
export function rangesFor(storage: StorageSettings | undefined, history: boolean, since: number | null = null, now = Date.now() / 1000): { v: StatsRange; label: string }[] {
  const kept = !history ? 7 : (storage?.statsDays ?? 365) || Infinity;
  const reach = since === null ? Infinity : (now - since) / 86400;
  return RANGE_DAYS.filter((r, i) => r.days <= Math.max(7, kept) && (r.days <= 7 || reach > RANGE_DAYS[i - 1].days)).map(({ v, label }) => ({ v, label }));
}

/** `rangesFor` the recorder's settings and how far back its history goes. */
export function useRanges(): { v: StatsRange; label: string }[] {
  return rangesFor(useApp().config?.storage, can("history"), useHistorySince());
}

/** The usual of each series: its average (and lowest and highest step) over the last day. */
export interface Usual {
  avg: number;
  lo: number;
  hi: number;
}

export function usualOf(d: SeriesData | undefined): Usual | null {
  if (!d) return null;
  const v = d.v.filter((x): x is number => x !== null);
  if (v.length < 6) return null;
  const sorted = [...v].sort((a, b) => a - b);
  return { avg: v.reduce((a, b) => a + b, 0) / v.length, lo: sorted[Math.floor(sorted.length * 0.1)], hi: sorted[Math.floor(sorted.length * 0.9)] };
}

/** "The usual" for these series (last 24 h, refreshed every 10 minutes). */
export function useUsual(series: string[]): Record<string, Usual | null> {
  const key = series.join("|");
  const r = usePolled(`usual:${key}`, () => statsQuery(series, "24h", 96), 600_000);
  const out: Record<string, Usual | null> = {};
  for (const k of series) out[k] = usualOf(r?.series[k]);
  return out;
}

/** The sum over the span of a per-second rate series: an amount (calls, bytes). */
export function total(d: SeriesData | undefined): number | null {
  if (!d) return null;
  let sum = 0;
  let any = false;
  d.v.forEach((v, i) => {
    if (v !== null) {
      sum += v * (d.n?.[i] ?? d.stepS / 60) * 60;
      any = true;
    }
  });
  return any ? sum : null;
}

/** A series' rate per second over a span of history (the minutes measured only); null with under 3 minutes. */
/** The highest a series reached (a gauge's per-step highs). */
export function highest(d: SeriesData | undefined): number | null {
  const v = (d?.hi ?? d?.v ?? []).filter((x): x is number => x !== null);
  return v.length ? Math.max(...v) : null;
}

export function rateOver(d: SeriesData | undefined): number | null {
  const mins = d?.n?.reduce((a, b) => a + b, 0) ?? 0;
  const t = total(d);
  return t === null || mins < 3 ? null : t / (mins * 60);
}

/** Change of `now` against `usual`, as a fraction (+0.2: 20% up). */
export function change(now: number | null, usual: Usual | null | undefined): number | null {
  if (now === null || !usual || !(Math.abs(usual.avg) > 1e-9)) return null;
  return (now - usual.avg) / Math.abs(usual.avg);
}

// ── health ───────────────────────────────────────────────────────────────────

/** A page, and what in it: what `setView` takes. */
export type Place = [View, ...(string | number)[]];

export interface Health {
  level: Level;
  why: string;
  /** Where what it's about is listed (its warning links there). */
  at?: Place;
}

/** Going to where a health's warning is about, if it says. */
export function goTo(h: Health): (() => void) | undefined {
  const at = h.at;
  return at && (() => setView(...at));
}

const OK = (why: string): Health => ({ level: "ok", why });

/**
 * The problems the recorder judges there are now (crates/trunk-app/src/problems.rs): its sources',
 * sites' and systems' while recording (`stats`), the computer's and the plugins' (`host`). The page
 * shows them and judges nothing.
 */
export function problems(s: AppState): Problem[] {
  return [...(running(s) ? (s.stats?.problems ?? []) : []), ...(s.host?.problems ?? [])];
}

/** The problems about one thing (a source by its `id`, a site or a system by the config's `id`, a plugin, folder or disk by its name; the computer, the clock), worst first. */
export function problemsOf(s: AppState, of: ProblemAbout["of"], id?: number | string): Problem[] {
  const rank = { error: 0, warning: 1, info: 2 } as const;
  return problems(s).filter((p) => p.about.of === of && ("id" in p.about ? p.about.id === id : id === undefined)).sort((a, b) => rank[a.level] - rank[b.level]);
}

/** Whether two problems are the same one: about the same thing, of the same kind, the same service's (their figures may differ). */
export function sameProblem(a: Problem, b: Problem): boolean {
  if (a.what.kind === "updateFailing" && b.what.kind === "updateFailing" && a.what.service !== b.what.service) return false;
  return a.what.kind === b.what.kind && a.about.of === b.about.of && ("id" in a.about ? "id" in b.about && a.about.id === b.about.id : true);
}

/** The system (its short name, as the config has it now) a problem's thing is of: a system by its `id`, a site by its `id`; none for the rest, or one since removed. */
export function systemOfAbout(c: Config | null | undefined, a: ProblemAbout): string | undefined {
  if (a.of === "system") return systemWithId(c, a.id)?.shortName;
  if (a.of === "site") return c?.systems.find((x) => x.sites.some((y) => y.id === a.id))?.shortName;
  return undefined;
}

/** A meter's zones (used, %) at the recorder's lines for the computer's figures (problems.gen.ts). */
export const METER_ZONES = {
  cpu: [THRESHOLDS.cpuPct, 100],
  memory: [THRESHOLDS.memLowPct, THRESHOLDS.memShortPct],
  disk: [100 - THRESHOLDS.diskLowPct, 100 - THRESHOLDS.diskFullPct],
  spool: [100 - THRESHOLDS.spoolLowPct, 100 - THRESHOLDS.spoolFullPct],
} satisfies Record<string, [number, number]>;

/** A figure's zones, [warn, bad], at the recorder's lines (problems.gen.ts), for `levelOf`: the one table of what's good and what isn't. */
export const ZONES = {
  /** Control messages decoded, %: where the recorder's `controlPoor` warns and errs. */
  decoded: [100 - THRESHOLDS.controlPoorPct, 100 - THRESHOLDS.controlBadPct],
  /** dB over the noise. */
  snr: [THRESHOLDS.snrFairDb, THRESHOLDS.snrPoorDb],
  /** Voice frames that couldn't be decoded, %. */
  voiceLost: [THRESHOLDS.voiceLostPct, THRESHOLDS.voiceBadPct],
  /** A source's decoding thread busy, and its queue filled, %. */
  decoding: [THRESHOLDS.decodingNearPct, THRESHOLDS.decodingFullPct],
  queue: [THRESHOLDS.queueNearPct, THRESHOLDS.queueFullPct],
  /** Days a disk has room for: a warning at most (`diskFull` is the problem). */
  diskDays: [THRESHOLDS.diskSoonDays, 0],
} satisfies Record<string, [number, number]>;

/** The light a problem turns: a suggestion (`info`) turns none. */
export const PROBLEM_LIGHT: Record<Problem["level"], Level> = { error: "bad", warning: "warn", info: "ok" };

/** A system's Radio system page, at its frequencies out of band: `radio/<system>/outOfBand`. */
export const OUT_OF_BAND = "outOfBand";

/** A problem in words, pointing at the fix (`s`: what this browser may do about it). */
export function problemText(s: AppState, p: Problem): string {
  const w = p.what;
  switch (w.kind) {
    case "dropping":
      return "Dropping samples — CPU or USB can't keep up; calls lose audio";
    case "radioError":
      return w.error;
    case "clipping":
      return `Gain too high · ${num(w.pct, 1)}% clipping${gainFix(s, "high", "")}`;
    case "fullScale":
      return `Gain too high · peaks at full scale${gainFix(s, "high", "")}`;
    case "gainLow":
      return `Gain may be low · peaks ${num(w.peakDb, 0)} dBFS${gainFix(s, "low", "")}`;
    case "ppmOff":
      return `${signed(w.ppm, 1)} ppm off — set ppm${w.apply != null ? ` to ${w.apply}` : ""} or turn on AutoTune`;
    case "rateOff":
      return `Delivering ${deliveredRate(w.measuredHz, w.rateHz).text}`;
    case "noControlChannel":
      return "No control channel — is one in a source's band?";
    case "otherSystem":
      return `Another system's control channel: ${w.why}`;
    case "controlElsewhere":
      return `Its control channel, ${formatMhz(w.hz, 4)} MHz, isn't received: no calls on this carrier — is it in a source's band?`;
    case "controlLost":
      return `Control channel lost, hunting${w.hz ? ` · ${formatMhz(w.hz)} MHz` : ""} — check antenna, gain, frequency`;
    case "controlPoor":
      return `${num(w.lostPct, 0)}% control lost — ${p.level === "error" ? "weak or distorted signal" : "multipath or marginal signal"}`;
    case "underUsual":
      return `${num(w.rate)} msg/s, ${Math.round((1 - w.rate / w.usual) * 100)}% under usual (${num(w.usual)}) — reception, if more are lost`;
    case "noRecorder":
      return "Missing calls: no free recorder — add recorders";
    case "outOfBand":
      return "Missing calls: outside every source's band";
    case "noCodec":
      return "Speech codec not set up: calls are followed, not recorded — see Setup";
    case "decoderStopped":
      return `${w.hz.length ? `${w.hz.map((f) => formatMhz(f)).join(", ")} MHz: decoding` : "Control channel decoding"} panicked 3 times: left off until recording starts again`;
    case "unwritable": {
      const name = "id" in p.about ? String(p.about.id) : "";
      return `Can't write to ${FOLDER_LABEL[name] ?? name}: ${w.why}${w.lost ? ` · ${num(w.lost, 0)} files not saved` : ""}`;
    }
    case "diskFull":
      return `The ${"id" in p.about ? p.about.id : ""} disk is ${pct(w.usedPct)} full`;
    case "spoolGone":
      return `The RAM spool is gone, calls go to the recordings folder. ${spoolRemovedFix(spoolKind(s))}`;
    case "spoolRemoved":
      return `The RAM spool was deleted ${w.times === 1 ? "once" : `${w.times} times`} while running (made again). ${spoolRemovedFix(spoolKind(s))}`;
    case "spoolFilling":
      return `The RAM spool is ${pct(w.usedPct)} full: ${p.level === "error" ? "calls will soon go to the disk" : "uploads aren't keeping up"}`;
    case "memoryShort":
      return p.level === "error" ? "Memory is critically short" : "Memory is under pressure";
    case "cpuBusy":
      return `CPU at ${pct(w.pct)}: decoding may fall behind`;
    case "throttled":
      return "The Pi is throttled (under-voltage or heat)";
    case "hot":
      return `Running hot: ${num(w.celsius, 0)} °C`;
    case "hostsDown":
      return `${w.upPct === 0 ? "No host checked answers" : "Some hosts checked don't answer"}${w.down.length ? `: ${w.down.join(", ")}` : " (monitor.checkHosts)"}`;
    case "clockOff":
      return w.why;
    case "noEncoder":
      return w.off ? "M4A encoding is off: calls are kept as WAV only" : "No M4A encoder found (install ffmpeg): calls are kept as WAV only";
    case "storeOff":
      return `The call store couldn't be opened (${w.error}): nothing is kept until it opens`;
    case "writerStopped":
      return "The call store's writer stopped: nothing more is kept";
    case "writeFailed":
      return `The call store couldn't write: ${w.error}`;
    case "backupFailed":
      return `The call store's backup failed: ${w.error}`;
    case "retentionFailed":
      return `Removing calls past their days failed: ${w.error}`;
    case "pluginProblem":
      return w.why;
    case "serviceDown":
      return `${w.name} isn't answering${w.error ? `: ${w.error}` : ""}`;
    case "pluginState":
      return w.message || (p.level === "error" ? "Stopped with an error" : "Needs attention");
    case "callsFailing":
      return `${pct((100 * w.failed) / w.tries)} of calls failed`;
    case "callsUnreported":
      return `${w.calls.toLocaleString()} ${w.calls === 1 ? "call" : "calls"} not reported on: an update may fix it`;
    case "updateFailing":
      return `${w.service === "directory" ? "Sharing with the directory" : "Updates from RadioReference"} keep${w.service === "directory" ? "s" : ""} failing: ${w.error}`;
  }
}

/** The RAM spool's kind, as its disk row says. */
const spoolKind = (s: AppState) => s.host?.platform.disks.find((d) => d.name === "spool")?.kind;

/** The worst of a thing's problems as its health (none: `fine`); a suggestion is only its words. */
function healthOf(s: AppState, ps: Problem[], fine: Health, at?: (p: Problem) => Place | undefined): Health {
  const p = ps.find((x) => x.level !== "info");
  if (!p) return fine;
  const place = at?.(p);
  return { level: PROBLEM_LIGHT[p.level], why: problemText(s, p), ...(place && { at: place }) };
}
const worst = (hs: Health[]): Health => {
  const order: Level[] = ["bad", "warn", "ok", "idle"];
  for (const l of order) {
    const h = hs.find((x) => x.level === l);
    if (h) return h;
  }
  return { level: "idle", why: "" };
};

/**
 * The worst of several things' health (sites, systems, sources, plugins), the
 * one in trouble named when there are several: a light then says which.
 */
export function worstOf<T>(items: T[], name: (x: T) => string, health: (x: T) => Health): Health {
  return worst(items.map((x) => {
    const h = health(x);
    return items.length > 1 && (h.level === "warn" || h.level === "bad") ? { ...h, why: `${name(x)}: ${h.why}` } : h;
  }));
}

/** A trunked system's control channels: the worst site's, named when it has several. */
export function systemHealth(s: AppState, x: DashSystem): Health {
  if (!running(s)) return { level: "idle", why: "Not recording" };
  if (!x.enabled) return { level: "idle", why: NOT_RECORDING_ALONE };
  if (x.kind === "conventional") return OK("Listening on its channels");
  if (!x.sites.length) return { level: "bad", why: "No site set up" };
  return worstOf(x.sites, (site) => site.name, (site) => siteHealth(s, site));
}

/** A site's control channel: the recorder's problem with it, else how it's decoding. */
export function siteHealth(s: AppState, site: DashSite): Health {
  const st = site.status;
  if (st && st.source != null && s.sources.find((x) => x.index === st.source)?.released) return { level: "idle", why: RELEASED };
  const rate = recentAvg(K.cc(site, "good"), 30);
  const bad = recentAvg(K.cc(site, "bad"), 60) ?? 0;
  const good = recentAvg(K.cc(site, "good"), 60) ?? 0;
  const decoded = good + bad > 0 ? (100 * good) / (good + bad) : 100;
  return healthOf(s, problemsOf(s, "site", site.id), rate === null ? OK("Starting…") : OK(`${num(rate)} msg/s, ${Math.round(decoded)}% decoded`));
}

/**
 * Where `hz` falls among the sources: the one it's deepest in, `depth` how
 * far inside the usable part of its band (half the band less the source's
 * guard) — 1 at the centre, 0 at the usable edge or past it — and `beyondHz`
 * how far past that edge (0: inside). Outside every source: the nearest.
 * Null: no sources.
 */
export function coverage(s: AppState, hz: number): { src: SourceStatus; depth: number; beyondHz: number } | null {
  let best: { src: SourceStatus; d: number; beyondHz: number } | null = null;
  for (const src of s.sources) {
    const half = usableHalfWidth(src.rateHz, src.settings.guardHz);
    const off = Math.abs(hz - src.centerHz);
    const d = 1 - off / half;
    if (!best || d > best.d) best = { src, d, beyondHz: Math.max(0, off - half) };
  }
  return best && { src: best.src, depth: Math.max(0, best.d), beyondHz: best.beyondHz };
}

/** What a source nothing needs says (SourceStatus.unused): its light's word, and the why behind it. */
export const UNUSED_SOURCE = "Unused — probably removable";
export const UNUSED_SOURCE_WHY = "The other sources reach every channel the config lists, and no call has used this one. You can probably remove it.";

/**
 * A source's gain as the recorder judges it by its samples: too high (clipping, or peaks at full
 * scale: a warning, clipped samples lose calls) or maybe low (a suggestion: a band can be that
 * quiet at a working gain, and none when the gain tuner found no better gain), and the why,
 * pointing at the fix; null: fine.
 */
export function gainOff(s: AppState, src: SourceStatus): { dir: "low" | "high"; why: string } | null {
  const p = problemsOf(s, "source", src.id).find((x) => ["clipping", "fullScale", "gainLow"].includes(x.what.kind));
  return p ? { dir: p.what.kind === "gainLow" ? "low" : "high", why: problemText(s, p) } : null;
}

/** What to do about a gain that's too `dir`, after " — ": nothing for who can't change it (a View user). `where`: where the tuner is, said from elsewhere. */
export function gainFix(s: AppState, dir: "low" | "high", where: string): string {
  if (s.access !== "control") return "";
  return ` — ${s.capabilities.includes("tuneGain") ? `Tune gain${where}` : `${dir === "low" ? "raise" : "lower"} it in Setup`}`;
}

/** A radio released while recording (`releaseRadio`), and the sites whose control channel it had. */
export const RELEASED = "Radio released";
/** A system switched off while recording goes on. */
export const NOT_RECORDING_ALONE = "Not recording — the others record on";

/** What's on radio `src` this run, for its card (what releasing it cuts): each site whose control channel it has, and the calls it carried. */
export function onRadio(s: AppState, src: SourceStatus): string[] {
  const sites = (s.status?.systems ?? []).flatMap((x) => x.sites.filter((y) => y.source === src.index).map((y) => (y.name && y.name !== x.shortName ? `${x.shortName} ${y.name}` : x.shortName)));
  const voice = src.voiceChannels ?? 0;
  return [...sites.map((n) => `${n} control channel`), ...(voice > 0 ? [`${voice} call${voice === 1 ? "" : "s"} carried this run`] : [])];
}

/** A source: the recorder's problems with it (drops, an error, its gain too high, its frequency error, its rate; its gain maybe low is only the card's suggestion); nothing wrong but nothing for it to do. */
export function sourceHealth(s: AppState, src: SourceStatus): Health {
  if (!running(s)) return { level: "idle", why: "Not recording" };
  if (src.ended) return { level: "idle", why: "Ended" };
  if (src.released) return { level: "idle", why: `${RELEASED} — Resume opens it again` };
  return healthOf(s, problemsOf(s, "source", src.id), OK(src.unused ? UNUSED_SOURCE : "Clean"));
}

/** A plugin, or copy `copy` of it: off, the recorder's worst problem with it (a plugin's, said to be its copy's with
 * several), waiting for recording, or what it says. */
export function pluginHealth(s: AppState, p: PluginInfo, on: boolean, copy?: number): Health {
  if (!on) return { level: "idle", why: "Off" };
  const r = copy === undefined ? p.runtime : (copyRuntime(p, copy) ?? { state: "off", message: "" });
  const rank = { error: 0, warning: 1, info: 2 } as const;
  const its = (label: string) => {
    const of = parseLabel(label);
    return of.id === p.id && (copy === undefined || of.copy === copy);
  };
  const ps = problems(s).filter((x) => x.about.of === "plugin" && its(x.about.id)).sort((a, b) => rank[a.level] - rank[b.level]);
  const h = healthOf(s, ps, r.state === "off" ? { level: "idle", why: "Starts with recording" } : OK(r.message || "Working"));
  const worst = ps.find((x) => x.level !== "info");
  const own = copy === undefined && worst?.about.of === "plugin" ? copyName(s.config, p.id, parseLabel(worst.about.id).copy) : "";
  return own ? { ...h, why: `${own}: ${h.why}` } : h;
}

/** What to do about a RAM spool that went while the app ran, by its kind. */
export function spoolRemovedFix(kind?: string): string {
  if (kind === "tmpfs")
    return "systemd deletes a user's files in /dev/shm when they log out (RemoveIPC). Run `sudo loginctl enable-linger $USER` (and start trunk-pro as the user service), or set RemoveIPC=no in /etc/systemd/logind.conf; a system service of your own can give it RuntimeDirectory=trunk-pro (see Running it headless)";
  if (kind === "service") return "Something deleted the service's runtime folder: systemd does when the service stops, unless it has RuntimeDirectoryPreserve=yes";
  if (kind === "RAM disk") return "Something ejected the RAM disk (the Finder, or hdiutil detach)";
  return "Something deleted the folder set in ramSpool.dir";
}

/** What a folder is called in a sentence. */
export const FOLDER_LABEL: Record<string, string> = { recordings: "the recordings folder", spool: "the RAM spool" };

/** The folder named `name` when it can't be written to (at `path`, if given: the one the settings have now). */
export function folderFailing(s: AppState, name: string, path?: string): FolderRow | undefined {
  const f = s.host?.platform.folders?.find((x) => x.name === name);
  return f && f.ok === false && (path === undefined || f.path === path) ? f : undefined;
}

/** A failing folder's reason and what to do, as one line (a tooltip, a field's note). */
export function folderWhy(f: FolderRow): string {
  return [f.detail, f.fix].filter(Boolean).join(". ");
}

/** The computer: the recorder's problems with its folders, disks, memory, CPU, heat, the hosts it checks, its clock and the call store. */
export function platformHealth(s: AppState): Health {
  if (!s.host) return { level: "idle", why: "Waiting for the first sample" };
  const ps = problems(s).filter((p) => ["folder", "disk", "computer", "clock", "store"].includes(p.about.of) && p.level !== "info");
  return ps.length ? worst(ps.map((p) => ({ level: PROBLEM_LIGHT[p.level], why: problemText(s, p) }))) : OK("All normal");
}

export function rfHealth(s: AppState): Health {
  if (!running(s)) return { level: "idle", why: "Not recording" };
  return worstOf(s.sources, (x) => sourceName(s, x), (x) => sourceHealth(s, x));
}

/**
 * The serial of the radio running source `src` opened, and whether the source names none (`first`: it took
 * the first one found, so this is the only place that says which); null before it opens, or when its radio
 * gives no serial (a network one, named by its address).
 */
export function openedSerial(src: SourceStatus): { serial: string; first: boolean } | null {
  const sn = src.opened?.serial;
  if (!sn) return null;
  const st = src.settings;
  const named = "serial" in st ? st.serial : "args" in st ? st.args : null;
  return { serial: sn, first: named !== null && !named.trim() };
}

/**
 * A source's delivered sample rate against its own, Hz, as the page says it: under 1 MS/s (a
 * stream's audio) in kS/s, else MS/s. `v` the measured figure, `u` "of" its rate and the unit,
 * `text` the two. Whether it is off is the recorder's `rateOff` problem ([`problemsOf`]).
 */
export function deliveredRate(measuredHz: number, rateHz: number): { v: string; u: string; text: string } {
  const [scale, d, d0, unit] = rateHz < 1e6 ? [1e3, 2, 0, "kS/s"] : [1e6, 3, 3, "MS/s"];
  const v = num(measuredHz / scale, d);
  const u = `of ${num(rateHz / scale, d0)} ${unit}`;
  return { v, u, text: `${v} ${u}` };
}

/** Running source `src`'s hover: its label, and the radio it opened ("RTL-SDR (first) — opened Blog V4 · SN 00000201"). */
export function sourceHover(src: SourceStatus): string {
  const o = src.opened;
  const what = o ? [o.model, o.serial && `SN ${o.serial}`].filter(Boolean).join(" · ") : "";
  return what ? `${src.label} — opened ${what}` : src.label;
}

/**
 * Running source `src` as the dashboard calls it: its title, as Setup and every message call it ("Source 2 (roof)",
 * Source::title, by the name Setup has now), and its kind ("Source 2 (roof) · RTL-SDR"). Not its label: a
 * SoapySDR's is its whole device arguments, which goes on hover. A source the config no longer has: its label.
 */
export function sourceName(s: Pick<AppState, "sources" | "config">, src: SourceStatus): string {
  const k = s.config ? sourceIndex(s.config, src.id) : -1;
  if (k < 0) return src.label;
  const kind = src.settings && SOURCE_KINDS[src.settings.type]?.label;
  return kind ? `${sourceTitle(s.config!, k)} · ${kind}` : sourceTitle(s.config!, k);
}

export function decodeHealth(s: AppState): Health {
  if (!running(s)) return { level: "idle", why: "Not recording" };
  return worstOf(dashSystems(s), (x) => x.name, (x) => systemHealth(s, x));
}

export function pluginsHealth(s: AppState): Health {
  const ps = s.plugins?.plugins ?? [];
  const on = (id: string) => pluginOn(s.config, id);
  const ons = ps.filter((p) => on(p.id));
  return ons.length ? worstOf(ons, (p) => p.manifest?.name ?? p.id, (p) => pluginHealth(s, p, true)) : { level: "idle", why: "No plugins on" };
}

/** A plugin's endpoint state, as a light. */
export const ENDPOINT_LEVEL = { up: "ok", degraded: "warn", down: "bad", unknown: "idle" } as const;

/** Something the recorder reaches: a host it checks (monitor.checkHosts), or a service a plugin that's on talks to. */
export interface Connection {
  name: string;
  /** The plugin that says how it answers; none: a host checked. */
  plugin?: string;
  level: Level;
  /** How it answers now, in words. */
  state: string;
  /** A check's connect time, or how long a plugin's send takes, ms. */
  ms: number | null;
  lastOk: number | null;
  /** A check's tries that failed, "2 of 40". */
  failed?: string;
}

/**
 * What the recorder reaches, as one list: the hosts it checks, then the
 * services the plugins report. The plugins' are what's really used, and cost
 * no traffic of their own; their warnings are the plugins' (Plugins), so they
 * don't turn the computer's light.
 */
export function connections(s: AppState): Connection[] {
  const now = Date.now() / 1000;
  const rows: Connection[] = (s.host?.platform.probes ?? []).map((x) => ({
    name: x.target,
    level: x.ok === null ? "idle" : x.ok ? "ok" : "bad",
    state: x.ok === null ? "not tried yet" : x.ok ? "answers" : `down${x.downSince ? ` for ${dur(now - x.downSince)}` : ""}`,
    ms: x.rttMs,
    lastOk: x.lastOk,
    failed: `${x.fails} of ${x.tries}`,
  }));
  for (const p of s.plugins?.plugins ?? []) {
    if (!pluginOn(s.config, p.id) || p.runtime.state === "off") continue;
    for (const e of p.runtime.metrics?.endpoints ?? []) {
      const state = e.state === "unknown" ? "nothing sent yet" : e.state === "up" ? "answers" : `${e.state}${e.lastError ? `: ${e.lastError}` : ""}`;
      rows.push({ name: e.name, plugin: p.manifest?.name ?? p.id, level: ENDPOINT_LEVEL[e.state], state, ms: e.latencyMs ?? null, lastOk: e.lastOk ?? null });
    }
  }
  return rows;
}

/** The connections together: all answer, some, none; null while none has been tried. */
export function connectionsSummary(rows: Connection[]): { value: "Up" | "Partly" | "Down"; level: Level; why: string } | null {
  const known = rows.filter((r) => r.level !== "idle");
  if (!known.length) return null;
  const trouble = known.filter((r) => r.level !== "ok");
  const failing = (r: Connection) => `${r.name} ${r.level === "bad" ? "isn't answering" : "is having trouble"}`;
  if (known.every((r) => r.level === "bad")) return { value: "Down", level: "bad", why: known.length === 1 ? failing(known[0]) : "Nothing answers" };
  if (trouble.length) return { value: "Partly", level: "warn", why: `${failing(trouble[0])}${trouble.length > 1 ? `, and ${trouble.length - 1} more` : ""}` };
  return { value: "Up", level: "ok", why: known.length === 1 ? `${known[0].name} answers` : `all ${known.length} answer` };
}

/** A system's calls lost lately for want of a recorder or a source (the recorder's problems): which. */
export function systemRadioHealth(s: AppState, x: DashSystem): Health {
  if (!running(s)) return { level: "idle", why: "Not recording" };
  if (!x.enabled) return { level: "idle", why: NOT_RECORDING_ALONE };
  const at = (p: Problem): Place | undefined => (p.what.kind === "outOfBand" ? ["radio", x.name, OUT_OF_BAND] : undefined);
  return healthOf(s, problemsOf(s, "system", x.id), OK("Recording what it hears"), at);
}

/** Calls lost, any system: the system that loses them named. */
export function radioHealth(s: AppState): Health {
  if (!running(s)) return { level: "idle", why: "Not recording" };
  return worstOf(dashSystems(s), (x) => x.name, (x) => systemRadioHealth(s, x));
}

/** A system all told, as the Overview shows it: its control channels, and whether it's missing calls. */
export function systemOverallHealth(s: AppState, x: DashSystem): Health {
  return worst([systemHealth(s, x), systemRadioHealth(s, x)]);
}

/** The health of a page, for the navigation's lights. */
export function pageHealth(s: AppState): Record<string, Health> {
  return { rf: rfHealth(s), decode: decodeHealth(s), radio: radioHealth(s), plugins: pluginsHealth(s), platform: platformHealth(s) };
}

/** The latest state outside React (for non-hook helpers). */
export const now = () => snapshot();
