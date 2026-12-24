// The recorder inside the browser: the Rust engine (WebAssembly) and the
// RTL-SDR driver (WebUSB), speaking the same protocol as the desktop app's
// server, so the interface is identical. Calls are stored in OPFS.

import { withEdit } from "../talkgroups.ts";
import { withUnitName } from "../units.ts";
import { editedNow, fromNow } from "../origins.ts";
import { talkgroupsReplace, unitNamesReplace } from "../rules.ts";
import init, { calls_page, configNeedsRestart, configUndoRestart, directory_recorder_id, follow_config, found_ignore, learn_call_sign, link_shared, lists, load_lists, survey_bands, unsaved_lists, WebProfiler, WebRtl, WebSession, WebSurvey } from "./pkg/trunk_web.js";
import type { CallEntry, Config, FoundRadio, FromRecorder, ListenFilter, Talkgroup, ToRecorder, UnitName } from "../protocol.ts";
import { listenWants } from "../../../docs/api/client.js";
import { activeSystems, desktopOnlyWhy, resolvedCenters, sourceTitle, trpBase } from "../config.ts";
import { listCalls, readText, saveCall, writeText } from "./opfs.ts";

/** Page → worker: the protocol's commands (those it can't do get an `error`), and its own setup. */
export type ToWorker = ToRecorder | { type: "init"; config: Config; names: KeptNames } | { type: "files"; files: (File | null)[] };

/** Worker → page: a protocol message, a live audio frame, or the names to keep (stored by the page). */
export type FromWorker = { msg: FromRecorder } | { audio: ArrayBuffer; tg: number } | { keep: KeptNames };

/** Each system's names, by list and short name, as the page stores them. */
export interface KeptNames {
  talkgroups: Record<string, Talkgroup[]>;
  unitNames: Record<string, UnitName[]>;
}

const post = (msg: FromRecorder) => postMessage({ msg } satisfies FromWorker);
/** Unix ms on a monotonic clock (the session's `now_ms`). */
const wallMs = () => performance.timeOrigin + performance.now();

let config: Config | null = null;
/** The config's version (one page edits it: every edit is taken). */
let configVersion = 1;
/** Each system's names, as the desktop recorder keeps them (the page stores them). */
let names: KeptNames = { talkgroups: {}, unitNames: {} };

/** System `system`'s list `list` is now `rows`: kept, the recording told, the page given them to store. */
function keepNames<L extends keyof KeptNames>(list: L, system: string, rows: KeptNames[L][string]): void {
  const next = { ...names[list] } as Record<string, unknown[]>;
  if (rows.length) next[system] = rows;
  else delete next[system];
  names = { ...names, [list]: next };
  if (list === "talkgroups") session?.set_talkgroups(system, JSON.stringify(rows));
  else session?.set_unit_names(system, JSON.stringify(rows));
  postMessage({ keep: names } satisfies FromWorker);
}

/** The names as the session takes them (trunk_app::config::NameLists): by system. */
function sessionNames(): Record<string, { talkgroups?: Talkgroup[]; unitNames?: UnitName[] }> {
  const out: Record<string, { talkgroups?: Talkgroup[]; unitNames?: UnitName[] }> = {};
  for (const [s, t] of Object.entries(names.talkgroups)) (out[s] ??= {}).talkgroups = t;
  for (const [s, u] of Object.entries(names.unitNames)) (out[s] ??= {}).unitNames = u;
  return out;
}
let files: (File | null)[] = [];
let session: WebSession | null = null;
let rtls: WebRtl[] = [];
let timer: ReturnType<typeof setInterval> | null = null;
let running = false;
/** What `listen` asked for: its filters (none: every call). */
let listen: { on: boolean; filters: ListenFilter[] } = { on: false, filters: [] };
let phase: FromRecorder & { type: "state" } = { type: "state", phase: "idle", error: null, ended: false, restartNeeded: false };
/** The config the recording started with: what an edit is held against (restartCheck). */
let runConfig: Config | null = null;
/** What the page watches (applied to each new session). */
let topics: string[] = [];
/** The radio registry, saved between runs: one file, `{shortName: registry}`. */
const REGISTRY_FILE = "radio-registry.json";
const ready = init();

/** A page of `calls` (newest first, by the recorder's own order and cursor: trunk-app's `calls`, through wasm). */
type CallsPage = { entries: CallEntry[]; next?: string };
function callsPage(calls: CallEntry[], q: Omit<Extract<ToRecorder, { type: "callsQuery" }>, "type" | "id">): CallsPage {
  return JSON.parse(calls_page(JSON.stringify(calls), JSON.stringify(q))) as CallsPage;
}

function setPhase(p: "idle" | "starting" | "running" | "stopping", error: string | null = null, ended = false): void {
  if (p === "idle") runConfig = null;
  // (Starting: the config is the run's.)
  phase = { type: "state", phase: p, error, ended, restartNeeded: phase.restartNeeded && p !== "idle" && p !== "starting" };
  post(phase);
}

/** The config changed: what's found while recording goes by it, and whether it waits for the next Start (the recorder's rule, Config::needs_restart), told with the phase when that changes. */
function restartCheck(): void {
  if (config) follow_config(JSON.stringify(config));
  const need = !!runConfig && !!config && configNeedsRestart(JSON.stringify(config), JSON.stringify(runConfig));
  if (need !== phase.restartNeeded) {
    phase = { ...phase, restartNeeded: need };
    post(phase);
  }
}

/** The dongles the browser was given, as the recorder's `radios` message says them (no drivers here: WebUSB only). */
async function radios(): Promise<FromRecorder> {
  let found: FoundRadio[] = [];
  try {
    await ready;
    found = JSON.parse(await WebRtl.devices()) as FoundRadio[];
  } catch {
    // none
  }
  return { type: "radios", radios: found, drivers: null };
}

/** Hand the session's outputs to the page / storage. */
function deliver(outs: { t: string; json?: string; system?: number; shortName?: string; tg?: number; frame?: Uint8Array; rel?: string; wav?: Uint8Array; entry?: string; freqHz?: number; callSign?: string; siteNames?: string }[]): void {
  for (const o of outs) {
    if (o.t === "text") post(JSON.parse(o.json!) as FromRecorder);
    else if (o.t === "callSign") {
      // A frequency's FCC call sign, heard on the air: into its system's licenses (the page stores the config).
      const learned = config && learn_call_sign(JSON.stringify(config), o.shortName!, o.freqHz!, o.callSign!);
      if (learned) {
        config = JSON.parse(learned) as Config;
        post({ type: "config", config, version: ++configVersion });
        restartCheck();
      }
    }
    else if (o.t === "share") void share(o.shortName!, o.json!, o.siteNames!);
    else if (o.t === "audio") {
      if (listen.on && listenWants(listen.filters, o.shortName!, o.tg!)) {
        const buf = o.frame!.slice().buffer;
        postMessage({ audio: buf, tg: o.tg! } satisfies FromWorker, { transfer: [buf] });
      }
    } else if (o.t === "file") {
      // Announced once it's stored, as the desktop app does.
      const entry = JSON.parse(o.entry!);
      void saveCall(o.rel!, o.wav!, o.json!, entry).then(
        () => post({ type: "concluded", entry }),
        (e) => post({ type: "log", lines: [{ timeS: 0, kind: "error", text: `couldn't store ${o.rel}: ${e instanceof Error ? e.message : String(e)}` }] }),
      );
    }
  }
}

// ── a source's roll-off (Setup): a moment with the radio alone ───────────────

async function profileSource(req: { source: number; centerHz: number }): Promise<void> {
  const fail = (error: string) => post({ type: "sourceProfile", source: req.source, error });
  if (running) return fail("Stop recording first — profiling needs the radio to itself.");
  await surveyStop();
  const src = config?.sources[req.source];
  if (!src) return fail("No such source.");
  let rtl: WebRtl | null = null;
  try {
    await ready;
    const why = desktopOnlyWhy(src);
    if (why) throw new Error(why);
    if (src.type === "rtlsdr") {
      if (!(req.centerHz > 0)) throw new Error("Choose a frequency to look at.");
      const p = new WebProfiler(req.source, req.centerHz, src.rateHz);
      rtl = await WebRtl.open(JSON.stringify(config), req.source, req.centerHz, src.rateHz, src.agc ? undefined : src.gainDb, src.ppm);
      while (!p.done()) {
        const b = (await rtl.next()) as { bytes: Uint8Array } | undefined;
        if (!b) break;
        p.push(b.bytes);
      }
      post(JSON.parse(p.result()) as FromRecorder);
      p.free();
    } else if (src.type === "file") {
      if (src.format && src.format !== "cu8") throw new Error("The browser version reads rtl_sdr (cu8) captures only.");
      const f = files[req.source];
      if (!f) throw new Error("Choose the capture file again (the browser forgets it on reload).");
      const p = new WebProfiler(req.source, resolvedCenters(config!)[req.source] ?? src.centerHz, src.rateHz);
      const chunk = 1 << 18;
      for (let off = 0; !p.done() && off < f.size; off += chunk) p.push(new Uint8Array(await f.slice(off, Math.min(f.size, off + chunk)).arrayBuffer()));
      post(JSON.parse(p.result()) as FromRecorder);
      p.free();
    }
  } catch (e) {
    fail(e instanceof Error ? e.message : String(e));
  } finally {
    if (rtl) await rtl.close().catch(() => {});
  }
}

// ── first-run survey: one source, retuned as the survey asks ─────────────────

let survey: WebSurvey | null = null;
let surveyRtl: WebRtl | null = null;
let surveyTimer: ReturnType<typeof setInterval> | null = null;
let surveying = false;
let surveySavedMs = 0;

function surveyPoll(): void {
  if (!survey) return;
  deliver(survey.poll(wallMs()));
  // (One kept going may run for days: what it found is saved each minute, and at the end.)
  if (wallMs() - surveySavedMs < 60_000) return;
  surveySavedMs = wallMs();
  void saveLists();
}

async function surveyStart(req: { source: number; bands: string[]; findGain: boolean }): Promise<void> {
  if (running) return post({ type: "error", message: "Stop recording first — the scan needs the radio to itself." });
  await surveyStop(false);
  if (!config) return;
  try {
    await ready;
    const src = config.sources[req.source];
    if (!src) throw new Error("No such source.");
    const why = desktopOnlyWhy(src);
    if (why) throw new Error(why);
    const s = new WebSurvey(JSON.stringify(config), JSON.stringify(req));
    survey = s;
    surveying = true;
    surveySavedMs = wallMs();
    surveyTimer = setInterval(surveyPoll, 100);
    if (src.type === "rtlsdr") {
      const first = s.command() as { tune?: number } | undefined;
      const rtl = await WebRtl.open(JSON.stringify(config), req.source, first?.tune ?? src.centerHz, src.rateHz, src.agc ? undefined : src.gainDb, src.ppm);
      surveyRtl = rtl;
      s.tuned(first?.tune ?? src.centerHz);
      void pumpSurveyRtl(s, rtl);
    } else if (src.type === "file") {
      if (src.format && src.format !== "cu8") throw new Error("The browser version reads rtl_sdr (cu8) captures only.");
      const f = files[req.source];
      if (!f) throw new Error("Choose the capture file again (the browser forgets it on reload).");
      void pumpSurveyFile(s, f, resolvedCenters(config)[req.source] ?? src.centerHz);
    }
  } catch (e) {
    await surveyStop();
    post({ type: "error", message: e instanceof Error ? e.message : String(e) });
  }
}

/** Who is licensed on some frequencies near the location the user gave:
 *  asked of the trunkrecorder.pro API (as the desktop app does). */
async function licenseQuery(m: Extract<ToRecorder, { type: "licenseQuery" }>): Promise<void> {
  const base = trpBase(config);
  const answer = (results: unknown[], error: string | null) => post({ type: "licenseResult", id: m.id, results: results as never, error });
  const body = JSON.stringify({ lat: m.lat, lon: m.lon, radiusM: m.radiusM, signals: m.signals.slice(0, 64) });
  try {
    const r = await fetch(`${base}/api/v1/fcc/identify`, { method: "POST", headers: { "content-type": "application/json" }, body });
    const v = await r.json().catch(() => null);
    if (r.ok && Array.isArray(v?.results)) answer(v.results, null);
    else if (r.status === 429) answer([], "Too many license lookups for now: try again in a minute.");
    else answer([], `The license lookup failed: ${v?.error ?? `HTTP ${r.status}`}`);
  } catch (e) {
    answer([], `Couldn't reach ${base} to look up licenses (${e instanceof Error ? e.message : String(e)}).`);
  }
}

/** Who holds some call signs heard on the air (no location): asked of the trunkrecorder.pro API. */
const RECORDER_ID_FILE = "directory-recorder-id";

/** This browser's directory recorder ID, made the first time (crates/trunk-pro directory.rs). */
async function recorderId(): Promise<string> {
  const kept = (await readText(RECORDER_ID_FILE).catch(() => null))?.trim();
  if (kept?.startsWith("r_")) return kept;
  const id = directory_recorder_id(crypto.getRandomValues(new Uint8Array(16)));
  await writeText(RECORDER_ID_FILE, id).catch(() => {});
  return id;
}

/** A system's share, to the directory: its answer links the system in the config (the page stores it). */
async function share(shortName: string, observation: string, siteNames: string): Promise<void> {
  const base = trpBase(config);
  let error: string | null = null;
  let id: string | undefined;
  let rev = 0;
  try {
    const r = await fetch(`${base}/directory/api/v1/observations`, { method: "POST", headers: { "content-type": "application/json" }, body: observation });
    const v = (await r.json().catch(() => null)) as { system?: string; rev?: number; sites?: string[]; error?: string } | null;
    if (r.status === 429) error = "Too many shares from this address for now: it tries again later.";
    else if (r.status !== 201 && r.status !== 202) error = `The directory didn't take it: ${v?.error ?? `HTTP ${r.status}`}`;
    else if (v?.system && config) {
      // The config gets the link only when it's new (a first share, a new site); the version and time are kept apart.
      const linked = link_shared(JSON.stringify(config), shortName, v.system, siteNames, JSON.stringify(v.sites ?? []));
      if (linked) {
        config = JSON.parse(linked) as Config;
        post({ type: "config", config, version: ++configVersion });
        restartCheck();
      }
      id = v.system;
      rev = v.rev ?? 0;
    }
  } catch (e) {
    error = `Couldn't reach ${base} (${e instanceof Error ? e.message : String(e)}).`;
  }
  // (Kept with the rest of what's due: saveDue.)
  session?.share_done(shortName, wallMs(), id, rev, error ?? undefined);
}

async function callSignQuery(m: Extract<ToRecorder, { type: "callSignQuery" }>): Promise<void> {
  const base = trpBase(config);
  const answer = (results: unknown[], error: string | null) => post({ type: "callSignResult", id: m.id, results: results as never, error });
  try {
    const r = await fetch(`${base}/api/v1/fcc/callsigns`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ callSigns: m.callSigns.slice(0, 64) }) });
    const v = await r.json().catch(() => null);
    if (r.ok && Array.isArray(v?.results)) answer(v.results, null);
    else answer([], r.status === 429 ? "Too many license lookups for now: try again in a minute." : `The license lookup failed: ${v?.error ?? `HTTP ${r.status}`}`);
  } catch (e) {
    answer([], `Couldn't reach ${base} to look up licenses (${e instanceof Error ? e.message : String(e)}).`);
  }
}

async function pumpSurveyRtl(s: WebSurvey, rtl: WebRtl): Promise<void> {
  while (surveying && survey === s) {
    try {
      // Retunes happen between blocks (the dongle's promises go one at a time).
      for (let c = s.command() as { tune?: number; gain?: number } | undefined; c; c = s.command() as typeof c) {
        const hz = c.tune !== undefined ? ((await rtl.retune(c.tune)) as number) : ((await rtl.set_gain(c.gain!)) as number);
        s.tuned(hz);
      }
      const b = (await rtl.next()) as { bytes: Uint8Array; dropped: number } | undefined;
      if (!b || survey !== s) break;
      s.push(b.bytes);
    } catch (e) {
      if (!surveying || survey !== s) break;
      s.source_error(e instanceof Error ? e.message : String(e));
      break;
    }
  }
}

async function pumpSurveyFile(s: WebSurvey, f: File, centerHz: number): Promise<void> {
  const chunk = 1 << 17;
  for (let off = 0; surveying && survey === s && off < f.size; off += chunk) {
    for (let c = s.command(); c; c = s.command()) s.tuned(centerHz);
    s.push(new Uint8Array(await f.slice(off, Math.min(f.size, off + chunk)).arrayBuffer()));
    await new Promise((r) => setTimeout(r, 0));
  }
  if (survey === s) {
    s.finish();
    surveyPoll();
  }
}

async function surveyStop(tell = true): Promise<void> {
  const was = survey !== null;
  surveying = false;
  if (surveyTimer) clearInterval(surveyTimer);
  surveyTimer = null;
  const rtl = surveyRtl;
  surveyRtl = null;
  if (rtl) await rtl.close().catch(() => {});
  if (survey) {
    deliver(survey.end(wallMs()));
    survey.free();
  }
  survey = null;
  if (was) await saveLists();
  if (was && tell) post({ type: "survey", stage: "idle" });
}

/** Each system's radios' talker aliases (Trunk Recorder's unitTagsOTA CSV), as saved. */
async function savedUnits(cfg: Config): Promise<Record<string, string>> {
  const units: Record<string, string> = {};
  for (const name of new Set([...cfg.systems.map((x) => x.shortName), ...cfg.conventional.map((x) => x.shortName)])) {
    const csv = await readText(`units-${name}.csv`);
    if (csv) units[name] = csv;
  }
  return units;
}

/** The codes conventional frequencies carried (trunk-app heard.rs), and the signals found (found.rs). */
const HEARD_FILE = "heard-conventional.json";
const FOUND_FILE = "found.json";

/** Keep those of the two that changed: a scan ended, or a signal was ignored. */
const saveLists = () => writeKept(JSON.parse(unsaved_lists()));

/** What sharing with the directory did (each record's version, the last share): kept apart from the config. */
const SHARING_FILE = "sharing.json";

/** AutoTune's scores, for the next run. */
const TUNE_FILE = "tune.json";

/**
 * Write what the session says is due to be kept between runs (trunk-app's
 * saving.rs says when each is); `all`: everything that changed (the end).
 */
async function saveDue(s: WebSession, all: boolean): Promise<void> {
  await writeKept(JSON.parse(s.due(wallMs(), all)));
}

async function writeKept(due: { kind: string; name: string; text: string }[]): Promise<void> {
  const registry: Record<string, string> = {};
  for (const d of due) {
    const file = { units: `units-${d.name}.csv`, sharing: SHARING_FILE, bandplan: `bandplan-${d.name}.txt`, heard: HEARD_FILE, found: FOUND_FILE, tune: TUNE_FILE }[d.kind];
    if (file) await writeText(file, d.text).catch(() => {});
    else if (d.kind === "registry") registry[d.name] = d.text;
  }
  if (!Object.keys(registry).length) return;
  let kept: Record<string, string> = {};
  try {
    kept = JSON.parse((await readText(REGISTRY_FILE)) ?? "{}");
  } catch {
    // Start afresh.
  }
  await writeText(REGISTRY_FILE, JSON.stringify({ ...kept, ...registry })).catch(() => {});
}

/** Start and stop requests run one at a time: a Restart (or a double click) waits for the whole of the one before it. */
let lifecycle: Promise<void> = Promise.resolve();
function serialized(f: () => Promise<void>): Promise<void> {
  lifecycle = lifecycle.then(f, f);
  return lifecycle;
}

async function start(): Promise<void> {
  // A Restart while running: end the session first, so the new one reads the current config.
  if (running) await stop();
  if (!config) return;
  await surveyStop();
  setPhase("starting");
  try {
    await ready;
    const cfg = config;
    runConfig = cfg;
    // Each system's band plan from the last run.
    const plans: Record<string, string> = {};
    for (const x of activeSystems(cfg)) {
      const p = await readText(`bandplan-${x.shortName}.txt`);
      if (p) plans[x.shortName] = p;
    }
    // The session's clock: Unix ms that never jump (performance.now() from the page's start).
    session = new WebSession(JSON.stringify(cfg), JSON.stringify(sessionNames()), wallMs(), JSON.stringify(plans));
    session.load_units(JSON.stringify(await savedUnits(cfg)));
    session.load_sharing((await readText(SHARING_FILE)) ?? "");
    session.load_tune((await readText(TUNE_FILE)) ?? "");
    session.load_registry((await readText(REGISTRY_FILE)) ?? "{}");
    // (A tab can be closed without the recording's end: the registry more often than the desktop's.)
    session.save_registry_every(60_000);
    session.set_topics(JSON.stringify(topics));
    if (cfg.systems.some((x) => x.share)) session.set_recorder(await recorderId());
    session.set_want_audio(listen.on);
    const centers = resolvedCenters(cfg);
    running = true;
    rtls = [];
    for (let i = 0; i < cfg.sources.length; i++) {
      const s = cfg.sources[i];
      const why = desktopOnlyWhy(s);
      if (why) {
        throw new Error(`${sourceTitle(cfg, i)}: ${why}`);
      } else if (s.type === "rtlsdr") {
        const rtl = await WebRtl.open(JSON.stringify(cfg), i, centers[i] ?? s.centerHz, s.rateHz, s.agc ? undefined : s.gainDb, s.ppm);
        rtls.push(rtl);
        void pumpRtl(i, rtl);
      } else if (s.type === "file") {
        if (s.format && s.format !== "cu8") throw new Error(`${sourceTitle(cfg, i)}: the browser version reads rtl_sdr (cu8) captures only.`);
        const f = files[i];
        if (!f) throw new Error(`${sourceTitle(cfg, i)}: choose the capture file again (the browser forgets it on reload).`);
        void pumpFile(i, f, s.rateHz, s.realtime);
      }
    }
    timer = setInterval(() => {
      if (!session) return;
      deliver(session.poll(wallMs()));
      void saveDue(session, false);
    }, 50);
    setPhase("running");
  } catch (e) {
    await teardown();
    setPhase("idle", e instanceof Error ? e.message : String(e));
  }
}

async function pumpRtl(source: number, rtl: WebRtl): Promise<void> {
  while (running) {
    try {
      const b = (await rtl.next()) as { bytes: Uint8Array; dropped: number } | undefined;
      if (!b || !session) break;
      const t = performance.now();
      session.push(source, b.bytes, b.dropped, wallMs());
      session.add_busy_ms(performance.now() - t);
    } catch (e) {
      if (!running) break;
      session?.source_error(source, e instanceof Error ? e.message : String(e));
      break;
    }
  }
}

async function pumpFile(source: number, f: File, rateHz: number, realtime: boolean): Promise<void> {
  const chunk = 1 << 17; // 64 k samples
  const t0 = performance.now();
  const mine = session;
  for (let off = 0; running && session === mine && off < f.size; off += chunk) {
    const bytes = new Uint8Array(await f.slice(off, Math.min(f.size, off + chunk)).arrayBuffer());
    // (A restart during the read: these bytes are the old run's.)
    if (!running || !session || session !== mine) return;
    const t = performance.now();
    session.push(source, bytes, 0, wallMs());
    session.add_busy_ms(performance.now() - t);
    const due = ((off + bytes.length) / 2 / rateHz) * 1000;
    const wait = realtime ? due - (performance.now() - t0) : 0;
    await new Promise((r) => setTimeout(r, Math.max(0, wait)));
  }
  // In line with Stop and Restart; and only this run's: a restart may have begun a new one meanwhile.
  await serialized(async () => {
    if (running && session === mine && session?.source_ended(source)) await stop(true);
  });
}

async function teardown(): Promise<void> {
  running = false;
  if (timer) clearInterval(timer);
  timer = null;
  for (const r of rtls) await r.close().catch(() => {});
  rtls = [];
}

async function stop(ended = false): Promise<void> {
  if (!session) return;
  setPhase("stopping");
  await teardown();
  const s = session;
  session = null;
  deliver(s.finish());
  if (config) await saveDue(s, true);
  s.free();
  setPhase("idle", null, ended);
}

onmessage = async (ev: MessageEvent<ToWorker>) => {
  const m = ev.data;
  switch (m.type) {
    case "init":
      config = m.config;
      names = m.names;
      // The greeting, as the desktop app's (crates/trunk-pro server.rs): how things are, then hello.
      post(phase);
      post({ type: "config", config: m.config, version: configVersion });
      for (const [system, rows] of Object.entries(m.names.talkgroups)) post({ type: "talkgroups", system, talkgroups: rows });
      for (const [system, rows] of Object.entries(m.names.unitNames)) post({ type: "unitNames", system, unitNames: rows });
      for (const [system, csv] of Object.entries(await savedUnits(m.config))) post({ type: "units", system, csv });
      await ready
        .then(async () => {
          load_lists((await readText(HEARD_FILE)) ?? "", (await readText(FOUND_FILE)) ?? "");
          for (const x of JSON.parse(lists(false))) post(x);
        })
        .catch(() => {});
      post({ type: "history", ...callsPage(await listCalls(Number.MAX_SAFE_INTEGER), { limit: 300 }), dropped: [] });
      post({ type: "survey", stage: "idle" });
      post(await radios());
      post({
        type: "hello",
        version: __APP_VERSION__,
        platform: "web",
        api: 1,
        configPath: "this browser",
        surveyBands: await ready.then(() => JSON.parse(survey_bands())).catch(() => []),
        // The page is the recorder: no program of its own, no drivers but WebUSB's RTL-SDR, no plugins.
        capabilities: [],
        access: "control",
      });
      break;
    case "undoRestart": {
      // What waits for the next Start, as the run started with it (the desktop recorder's rule, Config::undo_restart).
      const undone = config && runConfig && configUndoRestart(JSON.stringify(config), JSON.stringify(runConfig));
      if (undone) {
        config = JSON.parse(undone) as Config;
        post({ type: "config", config, version: ++configVersion });
        restartCheck();
      }
      break;
    }
    case "setConfig": {
      const before = config;
      config = m.config;
      post({ type: "configSaved", version: ++configVersion });
      restartCheck();
      // Sharing switched on or off (or what it uses changed, like licenses): at once, as on the desktop.
      for (const x of m.config.systems) {
        const was = before?.systems.find((y) => y.shortName === x.shortName);
        if (session && JSON.stringify(was) !== JSON.stringify(x)) {
          if (x.share) session.set_recorder(await recorderId());
          session?.set_share(JSON.stringify(x));
        }
      }
      break;
    }
    // Names, set and edited as the desktop recorder sets and edits them (crates/trunk-pro runtime.rs set_names), by the same code.
    // (A recording takes them at once: an Ignore flag set, a tag fixed.)
    case "setTalkgroups": {
      await ready;
      const rows = talkgroupsReplace(names.talkgroups[m.system] ?? [], m.talkgroups, fromNow(m.from));
      keepNames("talkgroups", m.system, rows);
      post({ type: "talkgroups", system: m.system, talkgroups: rows });
      break;
    }
    case "setTalkgroup": {
      await ready;
      const origin = editedNow();
      keepNames("talkgroups", m.system, withEdit(names.talkgroups[m.system] ?? [], m.talkgroup, m.edit, origin));
      post({ type: "talkgroupEdited", system: m.system, talkgroup: m.talkgroup, edit: m.edit, origin });
      break;
    }
    case "setUnitNames": {
      await ready;
      const rows = unitNamesReplace(names.unitNames[m.system] ?? [], m.unitNames, fromNow(m.from));
      keepNames("unitNames", m.system, rows);
      post({ type: "unitNames", system: m.system, unitNames: rows });
      break;
    }
    case "setUnitName": {
      await ready;
      const origin = editedNow();
      keepNames("unitNames", m.system, withUnitName(names.unitNames[m.system] ?? [], m.unit, m.name, origin));
      post({ type: "unitNameEdited", system: m.system, unit: m.unit, name: m.name, origin });
      break;
    }
    case "subscribe":
      topics = m.topics;
      session?.set_topics(JSON.stringify(topics));
      post({ type: "subscribed", topics });
      break;
    case "statsQuery": {
      const now = Math.floor(Date.now() / 1000);
      post(session ? (JSON.parse(session.stats_query(JSON.stringify(m))) as FromRecorder) : { type: "statsResult", id: m.id, from: now - 3600, to: now, loading: false, series: {} });
      break;
    }
    case "radioQuery":
      post(session ? (JSON.parse(session.radio_query(JSON.stringify(m))) as FromRecorder) : ({ type: "radioResult", id: m.id, what: m.what as "summary", error: "Start recording to see the radio system." } as FromRecorder));
      break;
    // The whole index is small (one line a call): read it, and page it as the recorder's call store does.
    case "callsQuery": {
      const { type: _, id, ...q } = m;
      post({ type: "callsResult", id, ...callsPage(await listCalls(Number.MAX_SAFE_INTEGER), q) });
      break;
    }
    case "files":
      files = m.files;
      break;
    case "start":
      await serialized(start);
      break;
    case "stop":
      await serialized(() => stop());
      break;
    case "listRadios":
    case "findRadios":
      post(await radios());
      break;
    case "listen":
      listen = { on: m.on, filters: m.filters ?? [] };
      session?.set_want_audio(m.on);
      break;
    case "surveyStart":
      await surveyStart(m);
      break;
    case "surveyListen":
      survey?.listen(m.freqHz);
      break;
    case "surveyRescan":
      survey?.rescan();
      await saveLists();
      break;
    case "licenseQuery":
      void licenseQuery(m);
      break;
    case "callSignQuery":
      void callSignQuery(m);
      break;
    case "foundIgnore":
      if (!found_ignore(m.freqHz, m.ignore)) post({ type: "error", message: "That signal is no longer on the list." });
      for (const x of JSON.parse(lists(true))) post(x);
      await saveLists();
      break;
    case "surveyStop":
      await surveyStop();
      break;
    case "profileSource":
      await profileSource(m);
      break;
    default:
      // What hello's capabilities said this recorder can't do (the desktop app's commands).
      post({ type: "error", message: `The browser version can't do "${m.type}": that needs the desktop app.` });
  }
};

