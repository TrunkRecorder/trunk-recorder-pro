// The interface's state and actions. The recorder (desktop app, or later the
// web build's engine worker) owns the truth; this mirrors what it reports and
// sends what the user does. Components read state with useApp().

import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { feedSeries } from "./series.ts";
import { received, tell } from "./frame.ts";
import { listenWants, LivePlayer, parseUnitAliases, systemId } from "../../docs/api/client.js";
import { blank, copyOf, copyOverride, copyOwn, copyPerSite } from "./protocol.ts";
import { copiesOf, mayHaveSecret, renameSystemRefs, systemCopies, systemPluginValues } from "./pluginSettings.ts";
import { CARD, conventionalHeld, convKey, heldIn, placeOf, sysKey } from "./cards.ts";
import { addCopy, channelHome, configReplaced, dropGoneCopies, fccKey, freeSiteName, licenseSignals, homeOf, newPluginSetup, ownerOf, recordsBeside, sameChannel, signalSystem, smartnetFixedPlan, startProblem, systemLacks, type ChannelsTo } from "./rules.ts";
import { countTotals, runCounted } from "./dash/counts.ts";
import { EVENTS_KEPT, HEARD_KINDS } from "./events.gen.ts";
import type {
  ApiAccess,
  OwnPasskey,
  SignedInApp,
  Session,
  MonitorEvent,
  ProblemEvent,
  PlatformInfo,
  Problem,
  Reach,
  RadioResult,
  ToRecorder,
  HeardCode,
  AudioChunk,
  CallEntry,
  CallView,
  DroppedCall,
  CaptureRule,
  CaptureWhat,
  Config,
  Conventional,
  DirListing,
  EngineStatus,
  DataKind,
  DataTable,
  FromRecorder,
  LogLine,
  M4aEncoder,
  Phase,
  InstallProgress,
  PluginsList,
  PluginCopy,
  PluginSetup,
  SystemPluginValues,
  InterfaceSetup,
  InterfacesList,
  Store,
  StoreKind,
  Origin,
  OriginFrom,
  Talkgroup,
  TalkgroupEdit,
  UnitName,
  PluginValues,
  LockableKeys,
  RadioReferenceFoundSystem,
  RadioReferencePreview,
  RadioReferenceSystem,
  RadioReferenceStatus,
  Drivers,
  FoundRadio,
  SourceStatus,
  StatsRange,
  SiteIdentity,
  SourceProfile,
  StoreSetting,
  TuneReport,
  Spectrum,
  SurveyBand,
  SurveyScan,
  Capability,
  SurveyState,
  LicenseResultRow,
  CallSignHolder,
  FccLicenses,
  SurveySuggestion,
  Site,
  Source,
  System,
  Channel,
  FoundSignal,
  SignalReading,
  SurveyCandidate,
  SurveyKind,
  ListenFilter,
  UpdateState,
} from "./protocol.ts";
import {
  type ImportTodo,
  type SystemInput,
  activeSites,
  detectRadios,
  pickable,
  fccPrimary,
  formatMhz,
  newConventional,
  networkFields,
  newSiteName,
  desktopOnly,
  newSystem,
  normalizeSite,
  resolvedCenters,
  reaches,
  sameSignal,
  sameSite,
  shortNameFor,
  siteNameOf,
  receiverOf,
  trpBase,
} from "./config.ts";
import { askDirectory, forgetSiteName, siteNamed, takeDirectoryNames } from "./siteNames.ts";
import { bare, keepCards } from "./cards.ts";
import type { SystemKind } from "./systemKinds.gen.ts";
import { forgetAll, forgetGone } from "./setAside.ts";
import { WsTransport, type CallExt, type Transport } from "./transport.ts";
import { mdcHeard, withUnitName, type MdcUnits, type UnitAliases } from "./units.ts";
import { ignoreEdit, sameEdit, withEdit } from "./talkgroups.ts";
import { editedNow, fromNow, nameSite } from "./origins.ts";
import { talkgroupsReplace, unitNamesReplace } from "./rules.ts";
import type { WorkerTransport } from "./web/workerTransport.ts";
import { lookedFreqs, lookForMessage, type LookingFor } from "./lookFor.ts";
import { confirmed } from "./asking.ts";
import { withProduct } from "./products.ts";
import { going, greeted, lateAfter, leaving, wordKey, type Updating } from "./update.ts";
import { keep, loadAgain } from "./reload.ts";

export interface AppState {
  connected: boolean;
  /** The recorder was told to quit (desktop app). */
  quit: boolean;
  /** The recorder's update of itself, as it last said on this connection (control access); null: nothing. */
  update: UpdateState | null;
  /** The recorder is starting again on another version: waited for (null: it isn't). */
  updating: Updating | null;
  /** The word of an update (wordKey) put away in this browser: its banner doesn't come back. */
  updateSeen: string | null;
  version: string;
  platform: string;
  /** This computer's name (hello): see [`recorderName`]. */
  computer: string;
  /** When the recorder's process started, Unix s (hello); null: not said (the browser build). */
  startedAt: number | null;
  configPath: string;
  phase: Phase;
  error: string | null;
  /** The recording's own error (a Start refused, a run that failed), as the recorder last said with its phase: replaced, not kept, by each. */
  runError: string | null;
  notice: string | null;
  ended: boolean;
  config: Config | null;
  /** Each system's talkgroups, by short name (none: absent): kept beside the config, not in it. */
  talkgroups: Record<string, Talkgroup[]>;
  /** Each system's own names for its radios, by short name (none: absent), in their order: kept beside the config, as its talkgroups. */
  unitNames: Record<string, UnitName[]>;
  /** Every radio found, of every kind (the `radios` message's; the browser build's: the dongles granted to it). */
  radios: FoundRadio[];
  /** Each driver's state (desktop app); null in the browser build. */
  drivers: Drivers | null;
  /** Key containers waiting for a password, and which are unlocked. */
  lockable: LockableKeys[];
  /** RadioReference as the recorder has it (whose login, each linked system's last update); null: not told (the browser build, a View user). */
  radioReference: RadioReferenceStatus | null;
  /** A USRP search is running. */
  findingRadios: boolean;
  status: EngineStatus | null;
  sources: SourceStatus[];
  load: number;
  calls: CallView[];
  spectra: Spectrum[];
  /** Each system's control channel log, by short name: the lines that came while its page showed it. */
  log: Record<string, LogLine[]>;
  history: CallEntry[];
  /** Calls lost lately, newest first (`history.dropped`, then each `callDropped`): recorded and not kept, or never recorded for want of a radio. */
  dropped: DroppedCall[];
  /** Each system's radios' talker aliases, by short name. */
  units: Record<string, UnitAliases>;
  /** Each system's radios whose IDs came in MDC1200, by short name: shown in hex (unitIdOf). */
  mdcUnits: MdcUnits;
  /** The codes each conventional frequency (Hz, as a string) carried. */
  heard: Record<string, HeardCode[]>;
  listen: boolean;
  /** Only play this system's calls live (its id; null = any). */
  listenSystem: number | null;
  /** Only play this talkgroup live (null = any). */
  listenTalkgroup: number | null;
  /** The call playing live; `system` is its system's short name. */
  nowPlaying: { system: string; talkgroup: number; callId: number } | null;
  /** The first-run survey, as the recorder last reported it. */
  survey: SurveyState;
  /** Every signal found on the air, by frequency. */
  found: FoundSignal[];
  surveyBands: SurveyBand[];
  /** What the recorder can do beyond recording (hello): see [`can`]. */
  capabilities: Capability[];
  /** What this connection may do (hello): see [`mayEdit`]; null before the first hello. */
  access: ApiAccess | null;
  /** The user this browser signed in as, by name (hello); null: none (signing in off, or not signed in). */
  user: string | null;
  /** Whether signing in is on (GET /api/session, asked after each hello: a listen-only connection's config doesn't say). */
  signingIn: boolean;
  /** Whether passkeys work where this page is (GET /api/session: the built-in interface's port, localhost or server.hostname, and this page at their one origin). */
  passkeys: boolean;
  /** Whether the proxy in front signed this browser in (GET /api/session): signing out is the proxy's. */
  proxied: boolean;
  /** The signed-in user's own passkeys (GET /api/session), any role; null: the session couldn't say. */
  ownPasskeys: OwnPasskey[] | null;
  /** The apps signed in by way of the browser (GET /api/session): the user's own, every user's for an Admin. */
  apps: SignedInApp[];
  surveySpectrum: Spectrum | null;
  /** The licenses looked up for the survey's signals ("Identify surveyed sites"); null: none asked for since it started. */
  surveyLicenses: LicenseLookup | null;
  /** What the survey looks for (lookFor.ts): a system from the directory or a sites file, or one set up already, to tell which of its sites can be heard here; null: nothing. */
  surveyFor: LookingFor | null;
  /** A source's roll-off as last measured (Setup), and the source being measured now (null: none). */
  profile: SourceProfile | null;
  profiling: number | null;
  /** A radio's gain being tuned (tuneGain), or the last tuning, as the recorder last reported it; `source` is its place in Setup. */
  tune: TuneReport | null;
  /** Settings changed since this run started that only apply after a restart: the recorder's verdict (Config::needs_restart), with its phase. */
  restartNeeded: boolean;
  /** Storage settings saved since the app started that wait for its next start: the recorder's verdict (`state.appRestart`). */
  appRestart: StoreSetting[];
  /** Plugin settings changes held until Apply, in the order made ([`holdChange`]). */
  held: HeldChange[];
  /** This browser's changes: being saved, all saved, or the last one wasn't (`saveError`: why); idle before any. */
  saveStatus: "idle" | "saving" | "saved" | "failed";
  saveError: string | null;
  /** The plugins (desktop app); null until the recorder says. */
  plugins: PluginsList | null;
  /** A plugin this browser just installed: its settings open. */
  pluginJustInstalled: string | null;
  /** The interfaces besides this one (desktop app); null until the recorder says. */
  interfaces: InterfacesList | null;
  /** Each store's list (the plugins' registry, the interfaces'), once asked for. */
  stores: { [K in StoreKind]: Extract<Store, { kind: K }> | null };
  /** Installs under way from each store, by what was asked for (an id, or a repository). */
  installs: Record<StoreKind, Record<string, InstallProgress>>;
  /** Which page is showing, and what in it (`#/rf/0` → page "rf", path ["0"]). */
  view: View;
  path: string[];
  /** The dashboard: each series' value now (the recorder's `stats`, every second while recording), and the problems the recorder judges its sources, sites and systems to have. */
  stats: { t: number; values: Record<string, number>; problems: Problem[] } | null;
  /** The computer's and the plugins' series, the computer's own figures, and the problems the recorder judges the computer and the plugins to have (desktop app, every 2 s). */
  host: { t: number; values: Record<string, number>; platform: PlatformInfo; problems: Problem[] } | null;
  /** Where the built-in interface can be reached (desktop app; control access only, every 2 s). */
  reach: Reach | null;
  /** Notable events, oldest first (as many as the recorder keeps: withEvent). */
  events: MonitorEvent[];
  /** The latest `rfDetail` per source and `decodeDetail` per system (only while watched). */
  rfDetail: Record<number, Extract<FromRecorder, { type: "rfDetail" }>>;
  decodeDetail: Record<string, Extract<FromRecorder, { type: "decodeDetail" }>>;
  /** The folder the folder picker last listed (desktop app). */
  dir: DirListing | null;
  /** The Trunk Recorder config last read from the recorder's computer. */
  trConfig: Extract<FromRecorder, { type: "trConfig" }> | null;
  /** The setup guide, when open: a first setup, or bringing over a Trunk Recorder config. */
  guide: "start" | "import" | null;
  /** What an import left to finish (highlighted in setup until done or dismissed). */
  todo: ImportTodo[];
  /** The setup page's tab. */
  setupTab: SetupTab;
  /** Which half of Setup's Plugins and Interfaces tabs shows (not remembered: Settings first). */
  storeTab: Record<"plugins" | "interfaces", StoreTab>;
  /** This browser's Reset counts: the since-start totals as they stood then, counted from (dash/counts.ts); null: since start. */
  countsReset: CountsReset | null;
  /** Radios' IDs shown beside their names, not only on hover (remembered in this browser). */
  unitIds: boolean;
  /** The kinds of event this browser doesn't list (EventType: dash/Events.tsx), and when its Clear was pressed (Unix s, the recorder's; null: nothing cleared). */
  eventsOff: string[];
  eventsClearedS: number | null;
}

/** The since-start totals when Reset counts was pressed, by counts.ts's keys, and when (Unix s). */
export interface CountsReset {
  at: number;
  base: Record<string, number>;
}

export type SetupTab = "systems" | "radios" | "recording" | "access" | "data" | "plugins" | "interfaces";
/** The two halves of Setup's Plugins and Interfaces tabs: what's installed (its settings), and the store. */
export type StoreTab = "settings" | "install";

export type View = "overview" | "listen" | "rf" | "decode" | "radio" | "events" | "plugin" | "plugins" | "interfaces" | "platform" | "setup";
const VIEWS: View[] = ["overview", "listen", "rf", "decode", "radio", "events", "plugin", "plugins", "interfaces", "platform", "setup"];

/** Each page's name, as the navigation has it. */
export const VIEW_LABEL: Record<View, string> = {
  overview: "Overview",
  rf: "RF",
  decode: "Decode",
  radio: "Radio system",
  events: "Events",
  listen: "Listen",
  plugin: "Plugin",
  plugins: "Plugins",
  interfaces: "Interfaces",
  platform: "Platform",
  setup: "Setup",
};

/** `#/radio/dcfd/tg/101` → ["radio", ["dcfd", "tg", "101"]]; the old `#plugins` too. */
function routeFromHash(): { view: View; path: string[] } {
  const parts = location.hash.replace(/^#\/?/, "").split("/").filter(Boolean).map(decodeURIComponent);
  // (Live, once Calls, is each system's Radio system page now.)
  const v = (parts[0] === "calls" || parts[0] === "live" ? "radio" : parts[0]) as View;
  return VIEWS.includes(v) ? { view: v, path: parts.slice(1) } : { view: "overview", path: [] };
}

// Remembered in this browser (read while the state below is built, so declared first).
const TAB_KEY = "trp.setupTab";
const TODO_KEY = "trp.importTodo";
const COUNTS_KEY = "trp.countsReset";
const UNIT_IDS_KEY = "trp.unitIds";
const EVENTS_OFF_KEY = "trp.eventsOff";
const EVENTS_CLEARED_KEY = "trp.eventsCleared";
const UPDATE_SEEN_KEY = "trp.updateSeen";
/** Events not listed until asked for: a gain maybe low is a suggestion for the source's card, often a quiet band's (#509). */
const EVENTS_OFF = ["gainLow"];

let state: AppState = {
  connected: false,
  quit: false,
  update: null,
  updating: null,
  updateSeen: loadUpdateSeen(),
  version: "",
  platform: "",
  computer: "",
  startedAt: null,
  configPath: "",
  phase: "idle",
  error: null,
  runError: null,
  notice: null,
  ended: false,
  config: null,
  talkgroups: {},
  unitNames: {},
  radios: [],
  drivers: null,
  lockable: [],
  radioReference: null,
  findingRadios: false,
  status: null,
  sources: [],
  load: 0,
  calls: [],
  spectra: [],
  log: {},
  history: [],
  dropped: [],
  units: {},
  mdcUnits: {},
  heard: {},
  listen: false,
  listenSystem: null,
  listenTalkgroup: null,
  nowPlaying: null,
  survey: { stage: "idle" },
  found: [],
  surveyBands: [],
  capabilities: [],
  access: null,
  user: null,
  signingIn: false,
  passkeys: false,
  proxied: false,
  ownPasskeys: null,
  apps: [],
  surveySpectrum: null,
  surveyLicenses: null,
  surveyFor: null,
  profile: null,
  profiling: null,
  tune: null,
  restartNeeded: false,
  appRestart: [],
  held: [],
  saveStatus: "idle",
  saveError: null,
  plugins: null,
  pluginJustInstalled: null,
  interfaces: null,
  stores: { plugin: null, interface: null },
  installs: { plugin: {}, interface: {} },
  ...routeFromHash(),
  stats: null,
  host: null,
  reach: null,
  events: [],
  rfDetail: {},
  decodeDetail: {},
  dir: null,
  trConfig: null,
  guide: null,
  todo: loadTodo(),
  setupTab: loadSetupTab(),
  storeTab: { plugins: "settings", interfaces: "settings" },
  countsReset: loadCountsReset(),
  unitIds: loadUnitIds(),
  eventsOff: loadEventsOff(),
  eventsClearedS: loadEventsCleared(),
};

/** Recording, or about to be: calls are coming (Starting or Running; not while Stopping). */
export const isRecording = (p: Phase): boolean => p === "running" || p === "starting";
/** The radios are in use: from Start until the run has let them go (any phase but Idle). */
export const holdsRadios = (p: Phase): boolean => p !== "idle";

const listeners = new Set<() => void>();

function set(patch: Partial<AppState>): void {
  state = { ...state, ...patch };
  // (Its rules' answers last as long as the config does: rules.ts.)
  if ("config" in patch) configReplaced(state.config);
  tell(notifyApp);
}

function notifyApp(): void {
  for (const l of listeners) l();
}

/** Be told of every change to the state (outside React). */
export function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

export function useApp(): AppState {
  const get = () => state;
  return useSyncExternalStore(subscribe, get, get);
}

/** Shallow equality of two values (arrays and plain objects by their items). */
export function shallowEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b) return false;
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => Object.is((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k]));
}

/**
 * One slice of the state: the component re-renders only when the slice
 * changes (shallowly), not on every message as with useApp().
 */
export function useSelect<T>(pick: (s: AppState) => T, eq: (a: T, b: T) => boolean = shallowEqual): T {
  const last = useRef<{ s: AppState; v: T } | null>(null);
  const get = () => {
    const l = last.current;
    if (l && l.s === state) return l.v;
    const v = pick(state);
    if (l && eq(l.v, v)) {
      last.current = { s: state, v: l.v };
      return l.v;
    }
    last.current = { s: state, v };
    return v;
  };
  return useSyncExternalStore(subscribe, get, get);
}

/** The state now (outside React). */
export function snapshot(): AppState {
  return state;
}

// Live audio, as client.js plays it for every interface: a scanner, staying
// on a call until it has been quiet 2 s; nowPlaying while one plays.
const player = new LivePlayer({
  quietS: 2,
  onNowPlaying: (c) => set({ nowPlaying: c && { system: systemNameOf(state, c.system), talkgroup: c.talkgroup, callId: c.callId } }),
});
// The web build (`vite build --mode web`) runs the recorder in this page; the
// desktop build leaves the worker and WebAssembly out entirely.
/**
 * Whether the recorder can do `c` (hello.capabilities): what to show. (Not
 * whether this page hosts the engine, the browser build: that's `web`.)
 */
export function can(c: Capability): boolean {
  return state.capabilities.includes(c);
}

/**
 * What this recorder is called: `server.name` (Interfaces → Direct connections), else this
 * computer's name; "" when neither is known (the browser build). The tab title and the rail
 * show it, so several recorders' tabs tell apart; apps on the network list it by the same.
 */
export function recorderName(s: Pick<AppState, "config" | "computer">): string {
  return s.config?.server.name?.trim() || s.computer;
}

/**
 * Whether this connection may change the recorder (hello.access is control):
 * what to show. A view-only one sees no setup, no Start and no editors.
 */
export function mayEdit(): boolean {
  return state.access === "control";
}

export const web: WorkerTransport | null = import.meta.env.MODE === "web" ? new (await import("./web/workerTransport.ts")).WorkerTransport() : null;
export const transport: Transport = web ?? new WsTransport();

/** Save a recorded file (a download from the recorder, or out of browser storage). */
export async function downloadCall(path: string, ext: CallExt): Promise<void> {
  const a = document.createElement("a");
  a.href = await transport.callUrl(path, ext);
  a.download = `${path.split("/").pop()}.${ext}`;
  a.click();
}

const messageHooks = new Set<(m: FromRecorder) => void>();
/** Every message from the recorder, after the state has taken it (the Listen page's calls and older ones). */
export function onRecorderMessage(f: (m: FromRecorder) => void): void {
  messageHooks.add(f);
}

transport.onConnection = (connected, why) => {
  set({ connected, ...(connected ? {} : { phase: "idle" as Phase }) });
  if (!connected) dropArrival();
  // The recorder quit: the close said so, after its last messages. Nothing to reconnect to.
  if (why === "quit") {
    player.stop();
    transport.close?.();
    return void set({ quit: true, updating: null });
  }
  // It's starting again on another version of itself (so may one on its way out say again to a page that's back too soon).
  if (why === "update") return waitForUpdate(null);
  if (!connected) return void signedOut();
  // A new connection's greeting says how things are, from nothing: what
  // collects (events, files by system) starts over, an edit awaiting an
  // answer won't get one (a talkgroup edit's is sent again: "hello").
  saving = queued = false;
  wholeSent.clear();
  set({ events: [], talkgroups: {}, unitNames: {}, units: {}, mdcUnits: {}, update: null });
};
transport.onAudio = onAudio;
transport.onMessage = (m: FromRecorder) =>
  received(() => {
    take(m);
    for (const f of messageHooks) f(m);
  });

/** Lines kept of each system's control channel log. */
export const LOG_KEPT = 2000;

/** A problem's event (its start or end, `problem` / `problemGone`): none for a one-off. */
export function problemEvent(e: MonitorEvent): ProblemEvent | undefined {
  return e.kind === "problem" || e.kind === "problemGone" ? e : undefined;
}

/** What's heard (a talkgroup or radio new, a signal): kept apart, as the recorder keeps it (events.gen.ts). */
const heardEvent = (e: MonitorEvent) => HEARD_KINDS.includes(e.kind);

/**
 * `events` with `e` added: a start of an episode replaces its events, an end its end; then each of the recorder's two rings
 * its newest, what's heard apart from the rest (stats/events.rs Monitor::emit), so a burst of new radios can't push out a
 * trouble the recorder still keeps.
 */
export function withEvent(events: MonitorEvent[], e: MonitorEvent, kept: { heard: number; rest: number } = EVENTS_KEPT): MonitorEvent[] {
  const p = problemEvent(e);
  const ep = p?.episode;
  const others = ep === undefined ? events : events.filter((x) => problemEvent(x)?.episode !== ep || (p?.ends ? !problemEvent(x)?.ends : false));
  const all = [...others, e];
  // (How many over each ring holds: the oldest that many go.)
  const n = all.filter(heardEvent).length;
  let [heard, rest] = [n - kept.heard, all.length - n - kept.rest];
  if (heard <= 0 && rest <= 0) return all;
  return all.filter((x) => (heardEvent(x) ? heard-- <= 0 : rest-- <= 0));
}

/** `log` with `lines` added: each system's own, the newest LOG_KEPT, so one system's never push out another's.
 *  (The recorder's own lines, no system's, aren't shown on any page.) */
export function withLog(log: Record<string, LogLine[]>, lines: LogLine[], kept = LOG_KEPT): Record<string, LogLine[]> {
  const add: Record<string, LogLine[]> = {};
  for (const l of lines) if (l.system) (add[l.system] ??= []).push(l);
  const out = { ...log };
  for (const [sys, more] of Object.entries(add)) out[sys] = [...(log[sys] ?? []), ...more].slice(-kept);
  return out;
}

function take(m: FromRecorder): void {
  switch (m.type) {
    // The greeting's end: everything before it said how things are now.
    case "hello":
      set({ version: m.version, platform: m.platform, computer: m.computer ?? "", startedAt: m.startedAt ?? null, configPath: m.configPath, surveyBands: m.surveyBands, capabilities: m.capabilities, access: m.access, user: m.user ?? null });
      void refreshSession();
      if (state.listen) transport.send(listenMessage(true, state.listenSystem, state.listenTalkgroup));
      // (A new connection: it watches nothing until told.)
      sendTopics(true);
      // Edits not answered before the connection dropped: sent again (shown meanwhile).
      for (const u of unanswered) sendNameEdit(u);
      // Lists that waited for an edit of the config the drop left unanswered: after the one still to send, else now (the greeting's config says which systems it has).
      if (!pendingConfig) sendListsAfterSave(server.config);
      greetedBy(m.version);
      break;
    case "update": {
      const { type: _, ...update } = m;
      // (A field being typed in is saved as it's left. Saved while there's a recorder to save it, and in time for the version that comes.)
      if (leaving(update) && !leaving(state.update)) leaveField();
      set({ update });
      if (going(update.stage)) seen(null);
      if (update.stage === "finding" || update.stage === "copying") storeChanges = update.stage === "copying";
      if (update.stage === "failed") askedUpdate = false;
      if (leaving(update)) flushConfig();
      break;
    }
    case "state":
      set({ phase: m.phase, runError: m.error, ended: m.ended, restartNeeded: m.restartNeeded, appRestart: m.appRestart ?? [], ...(m.phase === "starting" ? { calls: [], dropped: [], log: {}, status: null, sources: [], spectra: [], rfDetail: {}, decodeDetail: {} } : {}) });
      // A new run counts from nothing: what it counts is all since the reset.
      if (m.phase === "starting") keepCountsReset((k) => !runCounted(k));
      if (m.phase === "idle") set({ nowPlaying: null, stats: null });
      break;
    case "config":
      server = { config: m.config, version: m.version };
      // (Not over an edit of this browser's not saved yet: its answer says.)
      if (!pendingConfig && !saving) {
        // Not this browser's edit coming back: its entries may not be the ones they were.
        if (m.version !== basedOn) forgetAll();
        set({ config: keepCards(m.config, state.config) });
        basedOn = m.version;
      }
      break;
    case "configSaved":
      configSaved(m.version, m.error);
      break;
    case "talkgroups":
      namesTold("talkgroups", m.system, m.talkgroups);
      break;
    case "talkgroupEdited":
      nameEdited({ list: "talkgroups", system: m.system, key: m.talkgroup, edit: m.edit }, m.origin);
      break;
    case "unitNames":
      namesTold("unitNames", m.system, m.unitNames);
      break;
    case "unitNameEdited":
      nameEdited({ list: "unitNames", system: m.system, key: m.unit, name: m.name }, m.origin);
      break;
    case "units":
      set({ units: { ...state.units, [m.system]: parseUnitAliases(m.csv) } });
      break;
    case "mdcUnits":
      set({ mdcUnits: { ...state.mdcUnits, [m.system]: { ...state.mdcUnits[m.system], ...Object.fromEntries(m.units.map((u) => [u, true])) } } });
      break;
    case "history":
      set({ history: m.entries, dropped: m.dropped, mdcUnits: mdcHeard(state.mdcUnits, m.entries) });
      break;
    case "callDropped":
      set({ dropped: [m, ...state.dropped].slice(0, DROPPED_KEPT) });
      break;
    case "status":
      set({ status: m.status, sources: m.sources, load: m.load, calls: m.calls });
      break;
    case "spectrum": {
      const spectra = state.spectra.slice();
      spectra[m.source] = m;
      set({ spectra });
      break;
    }
    case "log":
      // (Each system's page shows its own, from its own topic: log:<shortName>.)
      set({ log: withLog(state.log, m.lines) });
      break;
    case "concluded":
      set({ history: [m.entry, ...state.history].slice(0, 500), mdcUnits: mdcHeard(state.mdcUnits, [m.entry]) });
      break;
    case "callFiles":
      set({ history: state.history.map((e) => (e.path === m.path ? { ...e, audio: m.audio, json: m.json } : e)) });
      break;
    case "product":
      set({ history: withProduct(state.history, m) });
      break;
    case "heard":
      set({ heard: m.heard });
      break;
    case "found":
      set({ found: m.signals });
      break;
    case "unitAlias":
      set({ units: { ...state.units, [m.system]: { ...state.units[m.system], [m.unit]: m.alias } } });
      break;
    case "survey":
      set({ survey: m, ...(m.stage === "idle" ? { surveySpectrum: null } : {}) });
      break;
    case "surveySpectrum":
      set({ surveySpectrum: m });
      break;
    case "sourceProfile": {
      const { type: _, ...profile } = m;
      set({ profile, profiling: null });
      break;
    }
    case "radios":
      set({ radios: m.radios, drivers: m.drivers, findingRadios: false });
      break;
    case "keys":
      set({ lockable: m.sources });
      break;
    case "radioReference": {
      const { type: _, ...status } = m;
      set({ radioReference: status });
      break;
    }
    case "trConfig":
      set({ trConfig: m });
      break;
    case "dir": {
      const { type: _, ...dir } = m;
      set({ dir });
      break;
    }
    case "error":
      set({ error: m.message, ...(m.save ? { saveStatus: "failed" as const, saveError: m.message } : {}) });
      break;
    case "notice":
      set({ notice: m.message });
      break;
    case "plugins": {
      const { type: _, ...list } = m;
      set({ plugins: list });
      break;
    }
    case "stats":
      set({ stats: { t: m.t, values: m.values, problems: m.problems } });
      feedSeries(m.t, m.values);
      break;
    case "host":
      set({ host: { t: m.t, values: m.values, platform: m.platform, problems: m.problems } });
      feedSeries(m.t, m.values);
      break;
    case "reach": {
      const { type: _, ...reach } = m;
      set({ reach });
      break;
    }
    case "rfDetail":
      set({ rfDetail: { ...state.rfDetail, [m.source]: m } });
      break;
    case "decodeDetail":
      set({ decodeDetail: { ...state.decodeDetail, [m.system]: m } });
      break;
    case "monitorEvent":
      set({ events: withEvent(state.events, m) });
      break;
    case "tune": {
      const { type: _, ...tune } = m;
      // (A `check`'s plan changes nothing: not a tuning to show.)
      if (tune.phase !== "planned") set({ tune });
      break;
    }
    case "subscribed":
      break;
    case "statsResult":
    case "radioResult":
    case "callsResult":
    case "iqCaptures":
    case "iqRuleChecked":
    case "iqCaptureReview":
    case "dataSummary":
    case "dataDeleted":
    case "dataCompacted":
    case "tokenCreated":
    case "pluginActionResult":
    case "licenseResult":
    case "callSignResult":
    case "radioReferenceFound":
    case "radioReferenceDone":
    case "radioReferencePreview":
    case "radioReferenceSystem": {
      const r = pending.get(m.id);
      pending.delete(m.id);
      r?.(m);
      break;
    }
    case "pluginRuntime":
      if (state.plugins) set({ plugins: { ...state.plugins, plugins: state.plugins.plugins.map((p) => (p.id === m.id ? { ...p, runtime: m.runtime } : p)) } });
      break;
    case "store": {
      const { type: _, ...store } = m;
      set({ stores: { ...state.stores, [store.kind]: store } });
      break;
    }
    case "installProgress": {
      const { type: _, ...inst } = m;
      const installs = { ...state.installs[inst.kind] };
      if (inst.stage === "done" || inst.stage === "failed") {
        delete installs[inst.key];
        // Only the browser that asked says how it went.
        if (askedInstalls.delete(`${inst.kind}:${inst.key}`)) {
          // A new plugin's settings open (not an update's: the list still has it).
          const fresh = inst.kind === "plugin" && !!inst.id && !state.plugins?.plugins.some((p) => p.id === inst.id);
          if (inst.stage === "done") set({ notice: inst.message, ...(fresh ? { pluginJustInstalled: inst.id } : {}) });
          else set({ error: inst.message });
        }
      } else installs[inst.key] = inst;
      set({ installs: { ...state.installs, [inst.kind]: installs } });
      break;
    }
    case "interfaces": {
      const { type: _, ...list } = m;
      set({ interfaces: list });
      break;
    }
  }
}

// ── what this dashboard watches ──────────────────────────────────────────────
//
// Costly messages (waterfalls, the control channel log, detail views) only
// come while something on screen asks for them: each component that shows one
// holds its topic with useTopic(), and the union is sent as `subscribe`.

const held = new Map<string, number>();
let topicsTimer: ReturnType<typeof setTimeout> | null = null;
let topicsSent = "";

function sendTopics(now = false): void {
  if (topicsTimer) clearTimeout(topicsTimer);
  const go = () => {
    topicsTimer = null;
    const topics = [...held.keys()].sort();
    const key = topics.join(",");
    if (!now && key === topicsSent) return;
    topicsSent = key;
    transport.send({ type: "subscribe", topics });
  };
  if (now) go();
  else topicsTimer = setTimeout(go, 150);
}

/** Watch `topic` while the component is shown (null: nothing). */
export function useTopic(topic: string | null): void {
  useEffect(() => {
    if (!topic) return;
    held.set(topic, (held.get(topic) ?? 0) + 1);
    sendTopics();
    return () => {
      const n = (held.get(topic) ?? 1) - 1;
      if (n <= 0) held.delete(topic);
      else held.set(topic, n);
      sendTopics();
    };
  }, [topic]);
}

// ── queries ──────────────────────────────────────────────────────────────────

let nextId = 1;
const pending = new Map<number, (m: FromRecorder) => void>();

function ask<T extends FromRecorder>(msg: ToRecorder & { id: number }, waitMs = 20_000): Promise<T> {
  return new Promise((resolve) => {
    // Never answered (the connection dropped): let it go.
    const timer = setTimeout(() => {
      if (pending.delete(msg.id)) resolve({ type: "error", message: "no answer" } as unknown as T);
    }, waitMs);
    pending.set(msg.id, (m) => {
      clearTimeout(timer);
      resolve(m as T);
    });
    transport.send(msg);
  });
}

/** [`ask`], of what's answered with its own `error`: the answer, or `none` (why there's none, with nothing in it). */
async function askOr<T extends { error: string | null }>(msg: ToRecorder & { id: number }, waitMs: number, none: T): Promise<T> {
  const { type, id: _, ...got } = await ask<FromRecorder & { id: number }>(msg, waitMs);
  return type === ("error" as string) ? none : (got as unknown as T);
}

export type StatsResult = Extract<FromRecorder, { type: "statsResult" }>;

/** The history of `series` (names or `prefix*`) over `range`. */
export function statsQuery(series: string[], range: StatsRange, points?: number): Promise<StatsResult> {
  return ask<StatsResult>({ type: "statsQuery", id: nextId++, series, range, ...(points ? { points } : {}) }).then(noteSince);
}

/** How far back the history goes (Unix s; null: not known yet), as the latest `statsResult` said. */
let historySince: number | null = null;
const sinceListeners = new Set<() => void>();

function noteSince(r: StatsResult): StatsResult {
  if (r.type === "statsResult" && r.since !== undefined && r.since !== historySince) {
    historySince = r.since;
    for (const f of sinceListeners) f();
  }
  return r;
}

/** How far back the history goes ([`noteSince`]), kept up as answers come. */
export function useHistorySince(): number | null {
  return useSyncExternalStore(
    (f) => {
      sinceListeners.add(f);
      return () => sinceListeners.delete(f);
    },
    () => historySince,
    () => historySince,
  );
}

/** The history of `series` from `from` (Unix s) to now. */
export function statsSince(series: string[], from: number, points?: number): Promise<StatsResult> {
  return ask<StatsResult>({ type: "statsQuery", id: nextId++, series, from, to: Math.floor(Date.now() / 1000), ...(points ? { points } : {}) }).then(noteSince);
}

export type RadioQuery = Omit<Extract<ToRecorder, { type: "radioQuery" }>, "type" | "id">;

export function radioQuery(q: RadioQuery): Promise<RadioResult> {
  return ask<RadioResult>({ type: "radioQuery", id: nextId++, ...q });
}

export type CallsResult = Extract<FromRecorder, { type: "callsResult" }>;

/** Recorded calls by system, talkgroup, radio and time, newest first: a page, and `before` for the next. */
export function callsQuery(q: Omit<Extract<ToRecorder, { type: "callsQuery" }>, "type" | "id">): Promise<CallsResult> {
  return ask<CallsResult>({ type: "callsQuery", id: nextId++, ...q });
}

export type IqCaptures = Extract<FromRecorder, { type: "iqCaptures" }>;
type IqAnswer = IqCaptures | { type: "error"; message: string };

/** The radios' captures on disk, and the one being made. */
export function iqCaptures(): Promise<IqAnswer> {
  return ask<IqCaptures>({ type: "iqCaptures", id: nextId++ });
}

/** Record `what` for `seconds` (the next call: as long as it is), showing a problem or everything working. */
export function iqCaptureStart(what: CaptureWhat, seconds: number, note: string, problem: boolean): Promise<IqAnswer> {
  return ask<IqCaptures>({ type: "iqCaptureStart", id: nextId++, seconds, note, what, problem });
}

/** Give up capture `key`, asked for and still waiting. */
export function iqCaptureCancel(key: number): Promise<IqAnswer> {
  return ask<IqCaptures>({ type: "iqCaptureCancel", id: nextId++, key });
}

export type IqCaptureReview = Extract<FromRecorder, { type: "iqCaptureReview" }>;

/** What a capture would publish. */
export function iqCaptureReview(name: string): Promise<IqCaptureReview | { type: "error"; message: string }> {
  return ask<IqCaptureReview>({ type: "iqCaptureReview", id: nextId++, name }, 60_000);
}

/** Send a capture its owner has reviewed to the public corpus. */
export function iqCaptureSend(name: string): Promise<IqAnswer> {
  return ask<IqCaptures>({ type: "iqCaptureSend", id: nextId++, name });
}

/** Take a sent capture back from the corpus. */
export function iqCaptureWithdraw(name: string): Promise<IqAnswer> {
  return ask<IqCaptures>({ type: "iqCaptureWithdraw", id: nextId++, name });
}

/** Why a capture rule can't run, if so. */
export function iqRuleCheck(rule: CaptureRule): Promise<Extract<FromRecorder, { type: "iqRuleChecked" }> | { type: "error"; message: string }> {
  return ask({ type: "iqRuleCheck", id: nextId++, rule });
}

export function iqCaptureDelete(name: string): Promise<IqAnswer> {
  return ask<IqCaptures>({ type: "iqCaptureDelete", id: nextId++, name });
}

export type DataSummary = Extract<FromRecorder, { type: "dataSummary" }>;
export type DataDeleted = Extract<FromRecorder, { type: "dataDeleted" }>;

/** What the store keeps of each system it has (the config's, and those removed whose data stayed). */
export function dataSummary(): Promise<DataSummary | { type: "error"; message: string }> {
  return ask<DataSummary>({ type: "dataSummary", id: nextId++ });
}

/** Every kind of data the store keeps, as deleteData takes them. */
export const DATA_KINDS: DataKind[] = ["calls", "talkgroups", "unitNames", "talkerAliases", "registry", "dashboardHistory"];

/**
 * Delete `kinds` of system `system`'s data (its id; none: every system's)
 * from the store, after any config edit waiting to be sent (a system just
 * removed is gone from the config first, and the store forgets it too).
 * A big store takes a while: waited for up to 10 minutes.
 */
export function deleteData(kinds: DataKind[], system?: number): Promise<DataDeleted | { type: "error"; message: string }> {
  flushConfig();
  return ask<DataDeleted>({ type: "deleteData", id: nextId++, kinds, ...(system === undefined ? {} : { system }) }, 600_000);
}

export type DataCompacted = Extract<FromRecorder, { type: "dataCompacted" }>;

/** Give the space deleted data left in the store back to the disk: waited for up to 30 minutes (it rewrites the whole store). */
export function compactData(): Promise<DataCompacted | { type: "error"; message: string }> {
  return ask<DataCompacted>({ type: "compactData", id: nextId++ }, 1_800_000);
}

/** Where a table's CSV file is (every system's, or system `system`'s): the recorder names it by the system, the table and the time. */
export function exportUrl(table: DataTable, system?: number): string {
  return `/api/v1/export/${table}${system === undefined ? "" : `?system=${system}`}`;
}

export type PluginActionResult = Extract<FromRecorder, { type: "pluginActionResult" }>;

/** Press plugin `plugin`'s button `action` on `value` (the settings object it's on, as edited): how it went, as the plugin says. */
export function pluginAction(plugin: string, action: string, value: unknown): Promise<PluginActionResult> {
  return ask<PluginActionResult>({ type: "pluginAction", id: nextId++, plugin, action, value });
}

// ── signing in ───────────────────────────────────────────────────────────────
//
// Optional (server.auth): a browser signs in as a user with their access
// token's secret, and keeps a session cookie (POST /api/login). The desktop app's server alone: the
// browser build is its own recorder, with nothing to sign in to.

export type TokenCreated = Extract<FromRecorder, { type: "tokenCreated" }>;

/** A new user `name` with `access` and an access token: its secret, in the answer alone (shown this once). */
export function createToken(name: string, access: ApiAccess): Promise<TokenCreated> {
  return ask<TokenCreated>({ type: "createToken", id: nextId++, name, access });
}

export type { OwnPasskey, Session, SignedInApp };

/** How the recorder sees this browser (GET /api/session); null: it couldn't say (the browser build has no server). */
export async function fetchSession(): Promise<Session | null> {
  if (transport.kind !== "desktop") return null;
  try {
    const r = await fetch("/api/session", { cache: "no-store" });
    return r.ok ? ((await r.json()) as Session) : null;
  } catch {
    return null;
  }
}

/** Whether passkeys work on this page, by session `x`: the recorder says so, and this page is at the one origin they work at (not a tunnel's other port). */
export const passkeysHere = (x: Pick<Session, "passkeys" | "passkeyOrigin">, origin: string = typeof location === "undefined" ? "" : location.origin) => !!x.passkeys && x.passkeyOrigin === origin;

/** The session asked again, into the state: signing in, passkeys here, the proxy, the user's own passkeys. */
export async function refreshSession(): Promise<void> {
  const x = await fetchSession();
  if (x) set({ signingIn: x.auth, passkeys: passkeysHere(x), proxied: !!x.proxy, ownPasskeys: x.ownPasskeys ?? [], apps: x.apps ?? [] });
}

/** Sign app `id` out for good (POST /api/app/revoke), the session asked again; a problem to show, or null. */
export async function removeApp(id: string): Promise<string | null> {
  try {
    const r = await fetch("/api/app/revoke", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ id }), cache: "no-store" });
    if (!r.ok) return (await r.text()).trim() || `Failed: ${r.status}`;
  } catch {
    return "No answer";
  }
  await refreshSession();
  return null;
}

/** Who signed in (POST /api/login's answer): the user's role and name. */
export type SignedIn = { access: ApiAccess; user: string };

/** Sign this browser in with access token `secret` (its cookie set): who it signed in as; null: the recorder didn't take it. */
export async function signIn(secret: string): Promise<SignedIn | null> {
  if (transport.kind !== "desktop") return null;
  try {
    const r = await fetch("/api/login", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ token: secret.trim() }), cache: "no-store" });
    return r.ok ? ((await r.json()) as SignedIn) : null;
  } catch {
    return null;
  }
}

// Passkeys: WebAuthn ceremonies with the recorder (POST /api/passkey/…), its binary values base64url.
// (The sign-in page, signin.html, has its own copy: it's served alone, before signing in.)

const bytes = (s: string) => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4)), (c) => c.charCodeAt(0));
const b64url = (buf: ArrayBuffer) => btoa(String.fromCharCode(...new Uint8Array(buf))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const post = (url: string, body?: unknown) => fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body ?? {}), cache: "no-store" });

/** Why a passkey ceremony didn't finish, in a word or three. */
function passkeyFailed(x: unknown): string {
  const name = (x as { name?: string } | null)?.name;
  if (name === "NotAllowedError" || name === "AbortError") return "Cancelled";
  if (name === "InvalidStateError") return "On this device already";
  return String((x as { message?: string } | null)?.message ?? x).trim() || "Failed";
}

/** Sign this browser in with a passkey (the browser asks which): who it signed in as, or why not. */
export async function passkeySignIn(): Promise<SignedIn | string> {
  try {
    const r = await post("/api/passkey/login/start");
    if (!r.ok) return (await r.text()).trim();
    const { id, options } = (await r.json()) as { id: string; options: { publicKey: Record<string, unknown> & { challenge: string } } };
    const publicKey = { ...options.publicKey, challenge: bytes(options.publicKey.challenge) } as unknown as PublicKeyCredentialRequestOptions;
    const cred = (await navigator.credentials.get({ publicKey })) as PublicKeyCredential | null;
    if (!cred) return "Cancelled";
    const a = cred.response as AuthenticatorAssertionResponse;
    const response = { authenticatorData: b64url(a.authenticatorData), clientDataJSON: b64url(a.clientDataJSON), signature: b64url(a.signature), userHandle: a.userHandle ? b64url(a.userHandle) : null };
    const done = await post("/api/passkey/login/finish", { id, credential: { id: cred.id, rawId: b64url(cred.rawId), type: cred.type, extensions: {}, response } });
    return done.ok ? ((await done.json()) as SignedIn) : done.status === 401 ? "Not a passkey here" : (await done.text()).trim();
  } catch (x) {
    return passkeyFailed(x);
  }
}

/** Add a passkey called `name` for the user this browser signed in as (the browser makes it): its name as saved, or why not. */
export async function addPasskey(name: string): Promise<{ name: string } | string> {
  try {
    const r = await post("/api/passkey/register/start", { name });
    if (!r.ok) return (await r.text()).trim();
    type Options = { publicKey: Record<string, unknown> & { challenge: string; user: { id: string }; excludeCredentials?: { id: string }[] } };
    const { id, options } = (await r.json()) as { id: string; options: Options };
    const o = options.publicKey;
    const publicKey = { ...o, challenge: bytes(o.challenge), user: { ...o.user, id: bytes(o.user.id) }, excludeCredentials: (o.excludeCredentials ?? []).map((c) => ({ ...c, id: bytes(c.id) })) } as unknown as PublicKeyCredentialCreationOptions;
    const cred = (await navigator.credentials.create({ publicKey })) as PublicKeyCredential | null;
    if (!cred) return "Cancelled";
    const a = cred.response as AuthenticatorAttestationResponse;
    const response = { attestationObject: b64url(a.attestationObject), clientDataJSON: b64url(a.clientDataJSON) };
    const done = await post("/api/passkey/register/finish", { id, credential: { id: cred.id, rawId: b64url(cred.rawId), type: cred.type, extensions: {}, response } });
    if (!done.ok) return (await done.text()).trim();
    const added = (await done.json()) as { name: string };
    // (Its list, again: a View user's config doesn't hold it.)
    await refreshSession();
    return added;
  } catch (x) {
    return passkeyFailed(x);
  }
}

/** A name for a passkey made in this browser: its system and browser ("Mac Safari"), 1–3 words. */
export function passkeyName(ua: string = typeof navigator === "undefined" ? "" : navigator.userAgent): string {
  const os = /iPhone/.test(ua) ? "iPhone" : /iPad/.test(ua) ? "iPad" : /Android/.test(ua) ? "Android" : /Mac OS X|Macintosh/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : /CrOS/.test(ua) ? "Chromebook" : /Linux/.test(ua) ? "Linux" : "";
  const browser = /Edg\//.test(ua) ? "Edge" : /Firefox\//.test(ua) ? "Firefox" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "";
  return [os, browser].filter(Boolean).join(" ") || "Passkey";
}

/**
 * Sign `user` out everywhere (POST /api/logout `{all: true}`): every browser's session of theirs signed in until now ends
 * (access tokens don't). Left out, the user this browser signed in as (this browser too: then the page again). Why not, or null.
 */
export async function signOutEverywhere(user?: string): Promise<string | null> {
  try {
    const r = await fetch("/api/logout", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(user ? { all: true, user } : { all: true }), cache: "no-store" });
    if (!r.ok) return (await r.text()).trim() || `Failed: ${r.status}`;
  } catch {
    return "No answer";
  }
  if (!user) location.reload();
  return null;
}

/** Sign out (the cookie cleared), and the page again (`reload`): the server's sign-in page, or the app as anyone may see it. */
export async function signOut(reload = true): Promise<void> {
  try {
    await fetch("/api/logout", { method: "POST", cache: "no-store" });
  } catch {
    // Reloaded anyway.
  }
  if (reload) location.reload();
}

const RELOADED_KEY = "trp.signedOutAt";
let askingSession = false;

/**
 * The connection dropped, or couldn't be made: a WebSocket refused for want
 * of access (a user removed, signing in turned on) can't say so, the
 * session does. Without access, the page again: the server's sign-in page in
 * its place. Not when the session couldn't be asked (the recorder down), nor
 * twice within a minute.
 */
async function signedOut(): Promise<void> {
  if (askingSession || transport.kind !== "desktop") return;
  askingSession = true;
  const s = await fetchSession();
  askingSession = false;
  if (!s?.auth || s.access !== null) return;
  try {
    if (Date.now() - Number(sessionStorage.getItem(RELOADED_KEY) ?? 0) < 60_000) return;
    sessionStorage.setItem(RELOADED_KEY, String(Date.now()));
  } catch {
    // Not remembered: reloaded all the same.
  }
  location.reload();
}

/**
 * A query's answer, asked again every `everyMs` while shown (and when `key`
 * — what it depends on — changes). Null until the first answer.
 */
export function usePolled<T>(key: string, run: () => Promise<T>, everyMs: number): T | null {
  const [v, setV] = useState<{ key: string; v: T } | null>(null);
  useEffect(() => {
    let live = true;
    const go = () => run().then((r) => live && setV({ key, v: r }));
    go();
    const t = everyMs > 0 ? setInterval(go, everyMs) : null;
    return () => {
      live = false;
      if (t) clearInterval(t);
    };
  }, [key, everyMs]);
  return v && v.key === key ? v.v : null;
}

// ── names: talkgroups and radio names ───────────────────────────────────────

// A system's names are kept beside the config, in lists by system: its
// talkgroups and its own names for its radios. Each list is set whole (a
// file loaded) or edited a row at a time, shown at once and sent to the
// recorder, which answers every interface; each moves with its system.

/** The lists of a system's names, by their AppState key. */
export type NameList = "talkgroups" | "unitNames";
const NAME_LISTS: NameList[] = ["talkgroups", "unitNames"];
interface NameRows {
  talkgroups: Talkgroup[];
  unitNames: UnitName[];
}

/** An edit of one row: a talkgroup's cells, or a radio's name. */
type NameEdit = { list: "talkgroups"; system: string; key: number; edit: TalkgroupEdit } | { list: "unitNames"; system: string; key: number; name: string };

/** `rows` with `e` made, by `origin`: the recorder's own edit. */
function withNameEdit<L extends NameList>(rows: NameRows[L], e: NameEdit, origin: Origin): NameRows[L] {
  return (e.list === "talkgroups" ? withEdit(rows as Talkgroup[], e.key, e.edit, origin) : withUnitName(rows as UnitName[], e.key, e.name, origin)) as NameRows[L];
}

function sendNameEdit(e: NameEdit): void {
  transport.send(e.list === "talkgroups" ? { type: "setTalkgroup", system: e.system, talkgroup: e.key, edit: e.edit } : { type: "setUnitName", system: e.system, unit: e.key, name: e.name });
}

function sameNameEdit(a: NameEdit, b: NameEdit): boolean {
  if (a.list !== b.list || a.system !== b.system || a.key !== b.key) return false;
  return a.list === "talkgroups" ? sameEdit(a.edit, (b as typeof a).edit) : a.name.trim() === (b as typeof a).name.trim();
}

/** `lists` (one of AppState's) with system `system`'s now `rows` (`[]`: none). */
function withList<R>(lists: Record<string, R[]>, system: string, rows: R[]): Record<string, R[]> {
  const next = { ...lists };
  if (rows.length) next[system] = rows;
  else delete next[system];
  return next;
}

/** Edits this browser sent that the recorder hasn't answered yet, oldest first. */
let unanswered: NameEdit[] = [];
/** Whole lists this browser sent not answered yet, by list and system. */
const wholeSent = new Map<string, number>();
const sentKey = (list: NameList, system: string) => `${list}:${system}`;

/** `rows` (system `system`'s list `list` as the recorder has it) with this browser's edits not answered yet. */
function withUnanswered<L extends NameList>(list: L, system: string, rows: NameRows[L]): NameRows[L] {
  return unanswered.filter((u) => u.list === list && u.system === system).reduce((f, u) => withNameEdit<L>(f, u, editedNow()), rows);
}

/** Make edit `e`: shown at once, sent as the row's edit alone, the recorder's copy edited the same way. */
function editName(e: NameEdit): void {
  unanswered.push(e);
  const rows = withNameEdit(state[e.list][e.system] ?? [], e, editedNow());
  set({ [e.list]: withList<unknown>(state[e.list], e.system, rows), saveStatus: "saving", saveError: null } as Partial<AppState>);
  sendNameEdit(e);
}

/** An edit made (by this browser or another), by `origin`: this browser's answered, or another's made here too. */
function nameEdited(e: NameEdit, origin: Origin): void {
  if (unanswered.length && sameNameEdit(unanswered[0], e)) unanswered.shift();
  else {
    // Another's, made before this browser's not answered yet: those are made over it again.
    const rows = withNameEdit(state[e.list][e.system] ?? [], e, origin);
    set({ [e.list]: withList<unknown>(state[e.list], e.system, withUnanswered(e.list, e.system, rows)) } as Partial<AppState>);
  }
  saveSettled();
}

/** System `system`'s list `list`, as the recorder has it now. */
function namesTold<L extends NameList>(list: L, system: string, rows: NameRows[L]): void {
  const k = sentKey(list, system);
  if (wholeSent.get(k)) wholeSent.set(k, wholeSent.get(k)! - 1);
  set({ [list]: withList<unknown>(state[list], system, withUnanswered(list, system, rows)) } as Partial<AppState>);
  saveSettled();
}

/** System `system`'s list `list` is now `rows` (`[]`: none), from `from` (none: the rows' own origins): saved on the recorder at once. */
function setNames<L extends NameList>(list: L, system: string, rows: NameRows[L], from?: OriginFrom): void {
  const k = sentKey(list, system);
  wholeSent.set(k, (wholeSent.get(k) ?? 0) + 1);
  const had = state[list][system] ?? [];
  const shown = list === "talkgroups" ? talkgroupsReplace(had as Talkgroup[], rows as Talkgroup[], fromNow(from)) : unitNamesReplace(had as UnitName[], rows as UnitName[], fromNow(from));
  set({ [list]: withList<unknown>(state[list], system, shown), saveStatus: "saving", saveError: null } as Partial<AppState>);
  const send = () => transport.send(list === "talkgroups" ? { type: "setTalkgroups", system, talkgroups: rows as Talkgroup[], from } : { type: "setUnitNames", system, unitNames: rows as UnitName[], from });
  // After an edit of the config made before it (the recorder takes a system's names once it has the system: one just imported or added).
  if (!pendingConfig && !saving && !queued) send();
  else {
    listsAfterSave.push({ key: k, system, send });
    flushConfig();
  }
}

/** Whole lists set while an edit of the config waited to be saved: sent, in order, once it is. */
let listsAfterSave: { key: string; system: string; send: () => void }[] = [];

/** The config edits before them are answered: the lists waiting go; after one refused or lost (`has`: the recorder's config), only those of a system it has. */
function sendListsAfterSave(has?: Config | null): void {
  const waiting = listsAfterSave;
  listsAfterSave = [];
  for (const w of waiting) {
    if (has === undefined || systemNamed(has, w.system)) w.send();
    else if (wholeSent.get(w.key)) wholeSent.set(w.key, wholeSent.get(w.key)! - 1);
  }
  saveSettled();
}

/**
 * Whether system `system`'s list `list` may become `rows`: yes, unless that
 * changes or drops names edited by hand and the user, asked (`what`: what's
 * being loaded, "dc.csv"), says no.
 */
export async function mayReplaceNames(list: NameList, system: string, rows: NameRows[NameList], what: string): Promise<boolean> {
  const had: { origin?: Origin }[] = state[list][system] ?? [];
  if (!had.some((r) => r.origin?.kind === "edited")) return true;
  const key = (r: Talkgroup | UnitName) => ("number" in r ? String(r.number) : r.unit);
  const after = new Map<string, { origin?: Origin }>(
    (list === "talkgroups" ? talkgroupsReplace(had as Talkgroup[], rows as Talkgroup[], fromNow({ kind: "file" })) : unitNamesReplace(had as UnitName[], rows as UnitName[], fromNow({ kind: "file" }))).map((r) => [key(r), r]),
  );
  const lost = (had as (Talkgroup | UnitName)[]).filter((r) => r.origin?.kind === "edited" && after.get(key(r))?.origin?.kind !== "edited").length;
  return !lost || confirmed({ title: `${what} replaces ${lost} name${lost === 1 ? "" : "s"} edited by hand`, question: "Use it anyway?", action: "Use it" });
}

/** System `system`'s talkgroups are now `rows` (`[]`: none), from `from`: saved on the recorder at once. */
export function setTalkgroups(system: string, rows: Talkgroup[], from?: OriginFrom): void {
  setNames("talkgroups", system, rows, from);
}

/** System `system`'s own names for its radios are now `rows` (`[]`: none), from `from`: saved on the recorder at once. */
export function setUnitNames(system: string, rows: UnitName[], from?: OriginFrom): void {
  setNames("unitNames", system, rows, from);
}

/** Mark talkgroup `tg` of system `system` ignored (or not). */
export function setTalkgroupIgnore(system: string, tg: number, ignore: boolean, alphaTag = ""): void {
  editTalkgroup(system, tg, ignoreEdit(state.talkgroups[system] ?? [], tg, ignore, alphaTag));
}

/** Edit one talkgroup of system `system`'s (setTalkgroup): only the cells `edit` sets change. */
export function editTalkgroup(system: string, tg: number, edit: TalkgroupEdit): void {
  editName({ list: "talkgroups", system, key: tg, edit });
}

/** Name radio `unit` of system `system` (setUnitName; "": its own name taken out). */
export function nameUnit(system: string, unit: number, name: string): void {
  editName({ list: "unitNames", system, key: unit, name });
}

/** Whether an edit of this browser's still waits to be saved. */
const unsaved = (): boolean => !!pendingConfig || saving || queued || unanswered.length > 0 || [...wholeSent.values()].some((n) => n > 0);

/** Nothing of this browser's waiting to be saved any more: say it's saved (unless the last one failed). */
function saveSettled(): void {
  if (!unsaved() && state.saveStatus === "saving") set({ saveStatus: "saved" });
}

/**
 * Rename `sys` (one of `x`'s systems, trunked or conventional) to `to`, in an
 * updateConfig: its names move with it, and plugin settings that name it
 * follow. Setup and the first-run guide both rename this way.
 */
export function renameSystem(x: Config, sys: System | Conventional, to: string): void {
  if (sys.shortName === to) return;
  moveNames(sys.shortName, to, [...x.systems, ...x.conventional].some((s) => s !== sys && s.shortName === to));
  renameSystemRefs(x, sys.shortName, to, state.plugins?.plugins ?? []);
  // A site without a name of its own goes by the system's: so does the system's preferred site.
  if ("sites" in sys && sys.preferredSite === sys.shortName && sys.sites.some((s) => !s.name?.trim())) sys.preferredSite = to;
  sys.shortName = to;
}

/** A system's lists, as AppState has them. */
function namesOf(lists: Pick<AppState, NameList>, system: string): Partial<NameRows> {
  return Object.fromEntries(NAME_LISTS.filter((l) => lists[l][system] !== undefined).map((l) => [l, lists[l][system]]));
}

/** `lists` with system `from`'s moved to `to` (`""`: dropped), and `put`'s put under `to`. */
function withNamesAt(lists: Pick<AppState, NameList>, from: string, to: string, put: Partial<NameRows> = namesOf(lists, from)): Pick<AppState, NameList> {
  const out = { ...lists };
  for (const l of NAME_LISTS) {
    out[l] = withList<unknown>(out[l], from, []) as never;
    if (to && put[l]) out[l] = withList<unknown>(out[l], to, put[l]!) as never;
  }
  return out;
}

/** System `name` is gone from `x` (removed, or made a site of another), in an updateConfig: its names go too (once the config is saved), unless a system still has the name. */
export function forgetNames(x: Config, name: string): void {
  if ([...x.systems, ...x.conventional].some((s) => s.shortName === name)) return;
  const had = namesOf(state, name);
  if (!Object.keys(had).length) return;
  forgottenNames.set(name, had);
  set(withNamesAt(state, name, ""));
}

// Names follow the config they are edited with: moved and dropped in the
// store as the edit is made, on the recorder once the edit is saved (a
// refused edit puts them back).

/** Names following a renamed system: its name when the renaming began → its name now, and the name they sit under in the store. */
const movedNames = new Map<string, { now: string; at: string }>();
/** Names of systems removed (by name), in case the edit is refused. */
const forgottenNames = new Map<string, Partial<NameRows>>();

/**
 * System `from` is renamed `to` (as its short name is typed): its names
 * follow. Not onto "" or a name another system has (`taken`): they wait
 * under its last name of its own until the new one is.
 */
export function moveNames(from: string, to: string, taken = false): void {
  if (from === to) return;
  const began = [...movedNames].find(([, m]) => m.now === from)?.[0] ?? from;
  const move = movedNames.get(began) ?? { now: from, at: from };
  if (!Object.keys(namesOf(state, move.at)).length) return;
  move.now = to;
  if (to === began) movedNames.delete(began);
  else movedNames.set(began, move);
  if (to === "" || taken) return;
  if (move.at !== to) set(withNamesAt(state, move.at, to));
  move.at = to;
}

/** The config was saved: the recorder's names follow it (each row with its own origin). */
function sendNameMoves(): void {
  const send = (list: NameList, system: string, rows: NameRows[NameList]) =>
    transport.send(list === "talkgroups" ? { type: "setTalkgroups", system, talkgroups: rows as Talkgroup[] } : { type: "setUnitNames", system, unitNames: rows as UnitName[] });
  for (const [began, m] of movedNames) {
    // (Waiting for a name of its own: they stay where they were.)
    if (m.at !== m.now) continue;
    for (const l of NAME_LISTS) {
      if (!state[l][m.now]) continue;
      send(l, m.now, state[l][m.now]);
      send(l, began, []);
    }
    movedNames.delete(began);
  }
  for (const [name, had] of forgottenNames) for (const l of NAME_LISTS) if (had[l]) send(l, name, []);
  forgottenNames.clear();
}

/** The edit was refused: the names are where the recorder has them. */
function undoNameMoves(): void {
  let lists: Pick<AppState, NameList> = state;
  for (const [began, m] of movedNames) if (m.at !== began) lists = withNamesAt(lists, m.at, began);
  for (const [name, had] of forgottenNames) lists = withNamesAt(lists, name, name, had);
  movedNames.clear();
  forgottenNames.clear();
  set(lists);
}

// ── config ───────────────────────────────────────────────────────────────────

let pendingConfig: ReturnType<typeof setTimeout> | null = null;
/** The config as the recorder has it, and its version. */
let server: { config: Config | null; version: number } = { config: null, version: 0 };
/** The version the config in the store was taken from: what an edit of it is sent as editing (one made over a newer config is refused). */
let basedOn = 0;
/** An edit sent and not answered yet; and another made meanwhile, to send once it is. */
let saving = false;
let queued = false;

/** Send the config as edited: one edit at a time. */
function sendConfig(): void {
  if (!state.config) return;
  if (saving) {
    queued = true;
    return;
  }
  saving = true;
  transport.send({ type: "setConfig", config: bare(state.config), version: basedOn });
}

/** The answer to an edit: saved (its version now), or not (the config is the recorder's again, and why). */
function configSaved(version: number, error: string | undefined): void {
  saving = false;
  server.version = Math.max(server.version, version);
  if (error) {
    set({ saveStatus: "failed", saveError: error });
    queued = false;
    if (pendingConfig) clearTimeout(pendingConfig);
    pendingConfig = null;
    undoNameMoves();
    forgetAll();
    if (server.config) set({ config: keepCards(server.config, state.config) });
    basedOn = server.version;
    set({ error });
    sendListsAfterSave(server.config);
    return;
  }
  basedOn = version;
  sendNameMoves();
  if (queued) {
    queued = false;
    sendConfig();
  } else sendListsAfterSave();
  saveSettled();
}

/** Edit the config; saved on the recorder shortly after the last change. */
export function updateConfig(fn: (c: Config) => void): void {
  if (!state.config) return;
  const c = structuredClone(state.config);
  fn(c);
  forgetGone(c);
  set({ config: c, saveStatus: "saving", saveError: null });
  if (pendingConfig) clearTimeout(pendingConfig);
  pendingConfig = setTimeout(
    () => {
      pendingConfig = null;
      sendConfig();
    },
    leaving(state.update) ? 0 : 300,
  );
}

/** Put back what waits for the next Start as the recording started with it (so no restart is needed), keeping every other edit: the recorder does it (Config::undo_restart), after this browser's edit not sent yet. */
export function undoRestartChanges(): void {
  if (!state.restartNeeded) return;
  flushConfig();
  transport.send({ type: "undoRestart" });
}

function flushConfig(): void {
  if (pendingConfig && state.config) {
    clearTimeout(pendingConfig);
    pendingConfig = null;
    sendConfig();
  }
}

/** Link conventional system `index`'s channels to a CSV file on the recorder's computer, reload it, or unlink (""). */
export function setChannelFile(index: number, path: string): void {
  flushConfig();
  transport.send({ type: "channelFile", index, path });
}

/** A system: a trunked one by its place in `systems`, or conventional system `conv`. Only for the config it was read from: held on to (over a question, an answer awaited), it's its card key (cards.ts), from `systemCard`. */
export type SystemRef = number | { conv: number };

/** The system a ref names, or the one held by its card key, wherever it is now (undefined: gone). */
export function systemAt(c: Config, at: SystemRef | string): System | Conventional | undefined {
  if (typeof at === "string") return heldIn(c.systems, at) ?? heldIn(c.conventional, at);
  return typeof at === "number" ? c.systems[at] : c.conventional[at.conv];
}

/** The card key to hold on to system `at` by. */
export const systemCard = (c: Config, at: SystemRef): string => (typeof at === "number" ? sysKey(c.systems[at], at, c.systems) : convKey(c.conventional[at.conv], at.conv, c.conventional));

/** The configured system with short name `name` (trunked or conventional), and where it is: the one lookup by name. */
export function systemNamed(c: Config | null | undefined, name: string): { sys: System | Conventional; at: SystemRef } | null {
  if (!c) return null;
  const t = c.systems.findIndex((x) => x.shortName === name);
  if (t >= 0) return { sys: c.systems[t], at: t };
  const v = c.conventional.findIndex((x) => x.shortName === name);
  return v >= 0 ? { sys: c.conventional[v], at: { conv: v } } : null;
}

/** The configured system with id `id` (trunked or conventional): the one lookup by id. */
export function systemWithId(c: Config | null | undefined, id: number): System | Conventional | undefined {
  return c?.systems.find((x) => x.id === id) ?? c?.conventional.find((x) => x.id === id);
}

/** The lists a system keeps in the config, each edited as a whole (editList). */
type SystemList = "pluginDelays" | "signals";
type ListOf<K extends SystemList> = NonNullable<System[K]>;

/**
 * Edit a system's list (`pluginDelays`, `signals`), or with "every" the
 * config's own `pluginDelays` (every system's): `fn` gets a copy and returns
 * the list as it is to be; an empty one goes from the config.
 */
export function editList<K extends SystemList>(at: SystemRef | (K extends "pluginDelays" ? "every" : never), key: K, fn: (items: ListOf<K>) => ListOf<K>): void {
  updateConfig((x) => {
    const owner = (at === "every" ? x : systemAt(x, at)) as { [k in K]?: ListOf<K> } | undefined;
    if (!owner) return;
    const next = fn([...(owner[key] ?? [])] as ListOf<K>);
    if (next.length) owner[key] = next;
    else delete owner[key];
  });
}

/** Save text as a file through the browser. */
export function downloadText(name: string, text: string, type = "text/csv"): void {
  const url = URL.createObjectURL(new Blob([text], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

// ── pages ────────────────────────────────────────────────────────────────────

/** The page showing (outside React). */
export function currentView(): View {
  return state.view;
}

/** Show a page, and what in it (the address's #fragment follows, so back/forward and reloads work). */
export function setView(view: View, ...path: (string | number)[]): void {
  const p = path.map(String);
  const hash = `#/${[view, ...p].map(encodeURIComponent).join("/")}`;
  if (location.hash !== hash) history.pushState(null, "", hash);
  set({ view, path: p });
  scrollTo({ top: 0 });
}
addEventListener("popstate", () => set(routeFromHash()));

/** Setup, on one of its tabs (and a half of Plugins or Interfaces): where the Plugins and Interfaces pages send to change things. */
export function openSetup(tab: SetupTab, half?: StoreTab): void {
  setSetupTab(tab, half);
  setView("setup");
}

// ── plugins ──────────────────────────────────────────────────────────────────

// Plugins are set up in the config: each copy of a plugin (its own process,
// its own settings and server) in `plugins[id].copies`, on or off and for
// which systems; each system's settings for a copy in the system, by copy
// number.

/** Whether plugin `id` is on (in the config): some copy of it is. */
export function pluginOn(c: Config | null, id: string): boolean {
  return copiesOf(c, id).some((x) => x.enabled);
}

/** Change plugin `id`'s setup (made, one copy off, if it has none). */
function editPlugin(x: Config, id: string, fn: (p: PluginSetup) => void): void {
  const all = (x.plugins ??= {});
  const p: PluginSetup = all[id] ? { ...all[id], copies: all[id].copies.map((k) => ({ ...k })) } : newPluginSetup();
  if (!p.copies.length) p.copies = newPluginSetup().copies;
  fn(p);
  all[id] = p;
}

/** Change copy `copy` of plugin `id`. */
function editCopy(id: string, copy: number, fn: (k: PluginCopy) => void): void {
  updateConfig((x) =>
    editPlugin(x, id, (p) => {
      const k = p.copies.find((y) => y.id === copy);
      if (k) fn(k);
    }),
  );
}

export function setPluginEnabled(id: string, copy: number, enabled: boolean): void {
  editCopy(id, copy, (k) => void (k.enabled = enabled));
}

/** Copy `copy` of plugin `id` on or off for the system with id `system` (`systemsOff`). */
export function setPluginSystemOn(id: string, copy: number, system: number, on: boolean): void {
  setPluginOff(id, copy, "systemsOff", system, !on);
}

/** Copy `copy` of plugin `id` on or off for the site with id `site` (`sitesOff`). */
export function setPluginSiteOn(id: string, copy: number, site: number, on: boolean): void {
  setPluginOff(id, copy, "sitesOff", site, !on);
}

function setPluginOff(id: string, copy: number, list: "systemsOff" | "sitesOff", which: number, off: boolean): void {
  editCopy(id, copy, (k) => {
    const ids = (k[list] ?? []).filter((y) => y !== which);
    if (off) ids.push(which);
    if (ids.length) k[list] = ids.sort((a, b) => a - b);
    else delete k[list];
  });
}

/** Remove what systems and sites set again of plugin `id`'s settings that it doesn't let them (`offered`: those it does, of
 * a copy's; `siteOffered`: of its settings for each system): the recorder ignores those. */
export function dropIgnoredOverrides(id: string, offered: string[], siteOffered: string[]): void {
  const keep = (v: PluginValues, keys: string[]) => Object.fromEntries(Object.entries(v).filter(([k]) => keys.includes(k)));
  updateConfig((x) => {
    for (const sys of [...x.systems, ...x.conventional]) {
      if (!sys.plugins?.[id]) continue;
      const copies = systemCopies(sys.plugins[id]).map(([n, c]): [number, PluginValues] => {
        const sites = Object.fromEntries(Object.entries(copyPerSite(c)).map(([s, values]) => [s, keep(values, siteOffered)]));
        return [n, copyOf(copyOwn(c), keep(copyOverride(c), offered), sites)];
      });
      setSystemPlugin(sys, id, systemPluginValues(copies));
    }
  });
}

/** A system's `plugins[id]`, or none. */
function setSystemPlugin(sys: { plugins?: Record<string, SystemPluginValues> }, id: string, v: SystemPluginValues | undefined): void {
  const all = { ...(sys.plugins ?? {}) };
  if (v) all[id] = v;
  else delete all[id];
  if (Object.keys(all).length) sys.plugins = all;
  else delete sys.plugins;
}

/** Whether copy `copy` of a plugin is given calls decrypted with the recorder's keys. */
export function setPluginShareDecrypted(id: string, copy: number, share: boolean): void {
  editCopy(id, copy, (k) => {
    if (share) k.shareDecrypted = true;
    else delete k.shareDecrypted;
  });
}

/** Copy `copy` of a plugin's settings (its server, its key…). */
export function setPluginSettings(id: string, copy: number, settings: PluginValues): void {
  editCopy(id, copy, (k) => {
    if (blank(settings)) delete k.settings;
    else k.settings = settings;
  });
}

/**
 * Another copy of plugin `id`, named `name` (and the first named `firstName`, when it has no name yet: a plugin with
 * several names each): the next number, off. `systemsOff`: the systems it starts off for (a copy for another server
 * starts off for all, so the systems for it are picked). Its number.
 */
export function addPluginCopy(id: string, name: string, opts: { firstName?: string; systemsOff?: number[] } = {}): number {
  let n = 0;
  updateConfig((x) =>
    editPlugin(x, id, (p) => {
      const first = p.copies[0];
      if (opts.firstName?.trim() && first && !first.name?.trim()) first.name = opts.firstName.trim();
      const off = [...new Set(opts.systemsOff ?? [])].sort((a, b) => a - b);
      const { setup, copy } = addCopy(p, name);
      if (off.length) setup.copies[setup.copies.length - 1].systemsOff = off;
      Object.assign(p, setup);
      n = copy;
    }),
  );
  return n;
}

/** Copy `copy` of plugin `id` is called `name`. */
export function renamePluginCopy(id: string, copy: number, name: string): void {
  editCopy(id, copy, (k) => {
    if (name.trim()) k.name = name.trim();
    else delete k.name;
  });
}

/** Remove copy `copy` of plugin `id` (not its last): its settings for each system go, and the delay rules naming it lose
 * it (a rule that named only it goes, rather than coming to cover every plugin); what's held for it is dropped. */
export function removePluginCopy(id: string, copy: number): void {
  if (copiesOf(state.config, id).length <= 1) return;
  updateConfig((x) => {
    editPlugin(x, id, (p) => void (p.copies = p.copies.filter((k) => k.id !== copy)));
    // (As the recorder takes the edit: here at once.)
    const { systems, conventional, pluginDelays } = dropGoneCopies(x);
    Object.assign(x, { systems, conventional });
    if (pluginDelays) x.pluginDelays = pluginDelays;
    else delete x.pluginDelays;
  });
  set({ held: state.held.filter((h) => !(h.form.plugin === id && h.form.copy === copy)) });
}

/** Change a system's settings for copy `copy` of plugin `id` (trunked or conventional); nothing set: none kept. */
function editSystemPlugin(system: SystemRef, id: string, copy: number, f: (v: PluginValues | undefined) => PluginValues): void {
  updateConfig((x) => {
    const sys = systemAt(x, system);
    if (!sys) return;
    const copies = new Map(systemCopies(sys.plugins?.[id]));
    copies.set(copy, f(copies.get(copy)));
    setSystemPlugin(sys, id, systemPluginValues([...copies]));
  });
}
/** A system's own settings for copy `copy` of a plugin. */
export function setSystemPluginSettings(system: SystemRef, id: string, copy: number, values: PluginValues): void {
  editSystemPlugin(system, id, copy, (v) => copyOf(copyOwn(values), copyOverride(v), copyPerSite(v)));
}
/** The copy's settings a system sets again for itself; empty: none. */
export function setSystemPluginOverride(system: SystemRef, id: string, copy: number, over: PluginValues): void {
  editSystemPlugin(system, id, copy, (v) => copyOf(copyOwn(v), over, copyPerSite(v)));
}
/** What site `site` (its id) of a system sets again of its settings for a copy; empty: as the system's. */
export function setSystemPluginSiteSettings(system: SystemRef, id: string, copy: number, site: number, values: PluginValues): void {
  editSystemPlugin(system, id, copy, (v) => copyOf(copyOwn(v), copyOverride(v), { ...copyPerSite(v), [String(site)]: values }));
}
/**
 * A plugin settings form (Plugins.tsx `Held`): the plugin's own settings, a system's copy of
 * them, what a copy overrides of the plugin's, or what a site sets again of a copy.
 */
export type HeldForm =
  | { kind: "settings"; plugin: string; copy: number }
  | { kind: "copy" | "override"; plugin: string; system: SystemRef; copy: number }
  | { kind: "site"; plugin: string; system: SystemRef; copy: number; site: number };

/**
 * A change to a plugin settings form held until Apply: while recording, one that would restart
 * the plugin waits, so a restart is one the user chose rather than one per field. `name`: the
 * plugin's.
 */
export interface HeldChange {
  form: HeldForm;
  name: string;
  values: PluginValues;
}

const sameForm = (a: HeldForm, b: HeldForm) => JSON.stringify(a) === JSON.stringify(b);

/** Form `form`'s change held now, if any. */
export function heldAt(s: AppState, form: HeldForm): HeldChange | undefined {
  return s.held.find((h) => sameForm(h.form, form));
}

/** Hold `h` until it's applied or dropped (it replaces what its form held). */
export function holdChange(h: HeldChange): void {
  const i = state.held.findIndex((x) => sameForm(x.form, h.form));
  set({ held: i < 0 ? [...state.held, h] : state.held.map((x, j) => (j === i ? h : x)) });
}

/** Drop what form `form` held (Discard). */
export function dropHeld(form: HeldForm): void {
  set({ held: state.held.filter((h) => !sameForm(h.form, form)) });
}

/** Save form `form`'s values, with the setter for what it is. */
export function savePluginForm(form: HeldForm, values: PluginValues): void {
  switch (form.kind) {
    case "settings":
      return setPluginSettings(form.plugin, form.copy, values);
    case "copy":
      return setSystemPluginSettings(form.system, form.plugin, form.copy, values);
    case "override":
      return setSystemPluginOverride(form.system, form.plugin, form.copy, values);
    case "site":
      return setSystemPluginSiteSettings(form.system, form.plugin, form.copy, form.site, values);
  }
}

/**
 * Apply held changes (`forms`; none given: all): saved together, so they're one config save
 * (updateConfig gathers the edits made at once), and each plugin they're for restarts once.
 */
export function applyHeld(forms?: HeldForm[]): void {
  const go = state.held.filter((h) => !forms || forms.some((f) => sameForm(f, h.form)));
  set({ held: state.held.filter((h) => !go.includes(h)) });
  for (const h of go) savePluginForm(h.form, h.values);
}

export function addPlugin(path: string): void {
  transport.send({ type: "addPlugin", path });
}
export function removePlugin(id: string): void {
  transport.send({ type: "removePlugin", id });
}
/** M4A for the plugins that upload it. */
export function setM4a(patch: { encoder?: M4aEncoder; bitrateKbps?: number }): void {
  updateConfig((x) => void (x.recording.m4a = { ...(x.recording.m4a ?? { encoder: "auto", bitrateKbps: 32 }), ...patch }));
}
// ── the stores ───────────────────────────────────────────────────────────────
// The plugins' registry and the interfaces' store: the same lists, installs
// and progress, by kind.

/** A store's list (fetched again now with `refresh`). */
export function fetchStore(kind: StoreKind, refresh = false): void {
  transport.send({ type: "store", kind, refresh });
}
/** Installs this browser asked for (`kind:key`): it says how they went. */
const askedInstalls = new Set<string>();
function installing(kind: StoreKind, key: string, id: string): void {
  askedInstalls.add(`${kind}:${key}`);
  set({ installs: { ...state.installs, [kind]: { ...state.installs[kind], [key]: { kind, key, id, stage: "finding", message: null } } } });
}
/** Install (or update) a plugin or interface from its store. */
export function installFromStore(kind: StoreKind, id: string): void {
  installing(kind, id, id);
  transport.send({ type: "install", kind, id });
}
/** Install from a GitHub release that isn't in the store (its latest, or `tag`). */
export function installFromGitHub(kind: StoreKind, repository: string, tag?: string): void {
  const key = repository.trim();
  installing(kind, key, "");
  transport.send({ type: "install", kind, repository: key, ...(tag?.trim() ? { tag: tag.trim() } : {}) });
}
// ── interfaces ───────────────────────────────────────────────────────────────
// The other interfaces (docs/interfaces): each served on a port of its own,
// set up in the config's server.interfaces (port, on or off, access).

/** Serve a folder of your own as an interface. */
export function addInterface(path: string): void {
  transport.send({ type: "addInterface", path });
}
export function removeInterface(id: string): void {
  transport.send({ type: "removeInterface", id });
}
/** Change an interface's port, on/off or access: served so as soon as it's saved. */
export function setInterface(id: string, patch: Partial<InterfaceSetup>): void {
  updateConfig((x) => {
    const i = x.server.interfaces?.[id];
    if (i) x.server.interfaces![id] = { ...i, ...patch };
  });
}

export function settingsOpened(): void {
  set({ pluginJustInstalled: null });
}

/** How many lost calls the page keeps (the recorder's greeting gives its last 200). */
const DROPPED_KEPT = 200;

export function dismissError(): void {
  set({ error: null, runError: null });
}
export function setNotice(notice: string | null): void {
  set({ notice });
}
export function forgetHistory(): void {
  set({ history: [] });
}
/** List the radios found again (quick: no USRP or SoapySDR search); answered with `radios`. */
export function listRadios(): void {
  transport.send({ type: "listRadios" });
}
/** Search for USRPs and SoapySDR devices (and re-list Airspys and SoapySDR modules); a search can take seconds. */
export function findRadios(): void {
  // (A recorder without the drivers — the browser version — has none to find.)
  if (!can("drivers")) return;
  set({ findingRadios: true });
  transport.send({ type: "findRadios" });
}

/** Read a Trunk Recorder config.json (or a folder with one) and the files it names; the answer lands in `trConfig`. */
export function readTrConfig(path: string): void {
  set({ trConfig: null });
  transport.send({ type: "readTrConfig", path });
}

// ── the setup guide and what an import left to do ────────────────────────────

export function openGuide(mode: "start" | "import"): void {
  set({ guide: mode, trConfig: null });
}
export function closeGuide(): void {
  set({ guide: null });
}

function loadSetupTab(): SetupTab {
  try {
    const t = localStorage.getItem(TAB_KEY);
    if (t === "systems" || t === "radios" || t === "recording" || t === "access" || t === "data" || t === "plugins" || t === "interfaces") return t;
  } catch {
    // Not remembered.
  }
  return "systems";
}
/** Show a tab of the setup page (remembered in this browser); `half`: which half of its Plugins or Interfaces tab. */
export function setSetupTab(setupTab: SetupTab, half?: StoreTab): void {
  const storeTab = half && (setupTab === "plugins" || setupTab === "interfaces") ? { ...state.storeTab, [setupTab]: half } : state.storeTab;
  set({ setupTab, storeTab });
  try {
    localStorage.setItem(TAB_KEY, setupTab);
  } catch {
    // Not remembered.
  }
}

function loadUnitIds(): boolean {
  try {
    return localStorage.getItem(UNIT_IDS_KEY) === "1";
  } catch {
    return false;
  }
}
/** Show radios' IDs beside their names, or only on hover (remembered in this browser). */
export function setUnitIds(unitIds: boolean): void {
  set({ unitIds });
  try {
    localStorage.setItem(UNIT_IDS_KEY, unitIds ? "1" : "0");
  } catch {
    // Not remembered.
  }
}

function loadEventsOff(): string[] {
  try {
    const off = JSON.parse(localStorage.getItem(EVENTS_OFF_KEY) ?? "null") as unknown;
    return Array.isArray(off) ? off.filter((k) => typeof k === "string") : EVENTS_OFF;
  } catch {
    return EVENTS_OFF;
  }
}
/** List events of `kinds`, or don't (remembered in this browser). */
export function listEvents(kinds: string[], on: boolean): void {
  const others = state.eventsOff.filter((k) => !kinds.includes(k));
  const eventsOff = on ? others : [...others, ...kinds];
  set({ eventsOff });
  try {
    localStorage.setItem(EVENTS_OFF_KEY, JSON.stringify(eventsOff));
  } catch {
    // Not remembered.
  }
}

function loadEventsCleared(): number | null {
  try {
    return Number(localStorage.getItem(EVENTS_CLEARED_KEY)) || null;
  } catch {
    return null;
  }
}
/** Leave the events so far out of this browser's lists (the recorder keeps them), or, `on` false, list them again. */
export function clearEvents(on: boolean): void {
  // (By the recorder's clock, not this browser's: up to its latest event.)
  const eventsClearedS = on && state.events.length ? Math.max(...state.events.map((e) => e.t)) : null;
  set({ eventsClearedS });
  try {
    if (eventsClearedS !== null) localStorage.setItem(EVENTS_CLEARED_KEY, String(eventsClearedS));
    else localStorage.removeItem(EVENTS_CLEARED_KEY);
  } catch {
    // Not remembered.
  }
}

function loadCountsReset(): CountsReset | null {
  try {
    const r = JSON.parse(localStorage.getItem(COUNTS_KEY) ?? "null") as CountsReset | null;
    return r && typeof r.at === "number" && r.base && typeof r.base === "object" ? r : null;
  } catch {
    return null;
  }
}
function saveCountsReset(countsReset: CountsReset | null): void {
  set({ countsReset });
  try {
    if (countsReset) localStorage.setItem(COUNTS_KEY, JSON.stringify(countsReset));
    else localStorage.removeItem(COUNTS_KEY);
  } catch {
    // Kept for this session only.
  }
}
/** Count the since-start totals from now, in this browser (no one else's view changes). */
export function resetCounts(): void {
  saveCountsReset({ at: Math.round(Date.now() / 1000), base: countTotals(state) });
}
/** Back to counting since start. */
export function clearCountsReset(): void {
  saveCountsReset(null);
}
/** Keep only the reset's totals `keep` says (the rest count from nothing). */
function keepCountsReset(keep: (key: string) => boolean): void {
  const r = state.countsReset;
  if (!r) return;
  saveCountsReset({ at: r.at, base: Object.fromEntries(Object.entries(r.base).filter(([k]) => keep(k))) });
}

function loadTodo(): ImportTodo[] {
  try {
    return JSON.parse(localStorage.getItem(TODO_KEY) ?? "[]") as ImportTodo[];
  } catch {
    return [];
  }
}
/** Replace what's left to do (an import), or drop one item (done, or dismissed). */
export function setTodo(todo: ImportTodo[]): void {
  set({ todo });
  try {
    localStorage.setItem(TODO_KEY, JSON.stringify(todo));
  } catch {
    // Kept for this session only.
  }
}
export function dismissTodo(item: ImportTodo): void {
  setTodo(state.todo.filter((t) => t !== item));
}

/** List a folder on the recorder's computer ("" = the home folder); the answer lands in `dir`. */
export function listDir(path: string): void {
  transport.send({ type: "listDir", path });
}

// ── first-run survey ─────────────────────────────────────────────────────────

/**
 * Scan with source `radio` (or a spare radio no source uses, beside the
 * recording): `scan`'s bands and ranges, or, looking for a system
 * (`surveyFor`), just its frequencies, each listened to `listenS` (absent:
 * the recorder's default). `repeat`: pass after pass till it's stopped.
 */
export function startSurvey(radio: number | Source, scan: SurveyScan, findGain: boolean, { listenS, repeat }: { listenS?: number; repeat?: boolean } = {}): void {
  flushConfig();
  set({ error: null, surveySpectrum: null, surveyLicenses: null });
  const lookFor = state.surveyFor ? lookForMessage(state.surveyFor, listenS) : undefined;
  const where = typeof radio === "number" ? { source: radio } : { source: 0, radio };
  transport.send({ type: "surveyStart", ...where, ...scan, findGain, ...(lookFor ? { lookFor } : {}), ...(repeat ? { repeat } : {}) });
}

/**
 * The radios the recorder sees that no source uses: spare ones, to scan with while recording, those another program
 * had when last tried after the rest (it may have let go since). The desktop app's only (the browser version opens its
 * sources' dongles).
 */
export function spareRadios(s: Pick<AppState, "radios" | "config">): Source[] {
  if (!can("drivers")) return [];
  // (None a source names, has open or may open as "the first found", and none that can't be told apart: Config::radio_picks.)
  const picks = s.config ? pickable(s.config, null, s.radios) : null;
  const spare = detectRadios(s.radios, s.config, picks ?? undefined).filter((d) => s.radios[d.at].openBy == null && !picks?.at(d.at).unpickable && !picks?.at(d.at).first);
  return [...spare.filter((d) => !s.radios[d.at].taken), ...spare.filter((d) => s.radios[d.at].taken)].map((d) => d.source);
}
/** The survey's bands that hold any of these frequencies (none: the usual ones). */
export function bandsHolding(freqs: number[], bands: SurveyBand[]): string[] {
  const on = bands.filter((b) => freqs.some((hz) => hz >= b.loHz && hz <= b.hiHz)).map((b) => b.id);
  return on.length ? on : bands.filter((b) => b.defaultOn).map((b) => b.id);
}

/** Look for a system with the survey (null: stop looking). */
export function lookFor(l: LookingFor | null): void {
  set({ surveyFor: l });
}

/**
 * Find a system on the air: Setup's systems, and the survey looking for it
 * (just its frequencies), started with the first source, or while recording
 * a spare radio. Why it couldn't start (the survey waits, to start by hand),
 * or null.
 */
export function findOnAir(l: LookingFor): string | null {
  if (state.survey.stage !== "idle") stopSurvey();
  lookFor(l);
  setSetupTab("systems");
  setView("setup");
  const src = state.config?.sources[0];
  // (Idle, a source; recording, or none set up yet, a spare radio.)
  const spare = !holdsRadios(state.phase) && src ? undefined : spareRadios(state)[0];
  if (!state.connected) return "Not connected to the recorder.";
  if (holdsRadios(state.phase) && !spare) return "Recording has the radios: stop recording to scan, or plug in a spare radio to scan with meanwhile.";
  if (!src && !spare) return "Add a radio first (Setup → Radios).";
  const radio = spare ?? src!;
  if (desktopOnly(radio) && !can("drivers")) return "Its radio needs the desktop app.";
  startSurvey(spare ?? 0, { bands: bandsHolding(lookedFreqs(l), state.surveyBands) }, radio.type === "rtlsdr");
  return null;
}

/** Measure source `source`'s roll-off, tuned to `centerHz` (a capture keeps its own); the answer lands in `profile`. */
export function profileSource(source: number, centerHz: number): void {
  flushConfig();
  set({ profile: null, profiling: source });
  transport.send({ type: "profileSource", source, centerHz });
}

/** Tune the source numbered `source` (its id) by what its systems decode, while recording, and keep the best (saved); progress in `tune`. */
export function tuneGain(source: number): void {
  flushConfig();
  transport.send({ type: "tuneGain", source, apply: true });
}
/** Stop tuning: the radio goes back as it was. */
export function tuneStop(): void {
  transport.send({ type: "tuneStop" });
}
export function surveyListen(freqHz: number): void {
  transport.send({ type: "surveyListen", freqHz });
}
export function surveyRescan(): void {
  transport.send({ type: "surveyRescan" });
}
export function stopSurvey(): void {
  transport.send({ type: "surveyStop" });
}
// ── FCC license lookups ──────────────────────────────────────────────────────

/** A license lookup as it goes: where it was asked for, and what came back. */
export interface LicenseLookup {
  stage: "running" | "done" | "error";
  lat: number;
  lon: number;
  radiusM: number;
  results: LicenseResultRow[];
  error: string | null;
}
/** A frequency to look up, and how wide its signal is. */
export type LicenseSignal = { freqHz: number; widthHz?: number };

const NO_ANSWER = "No answer from the recorder.";
const NO_LOOKUP = "No answer from the license lookup.";
/** What the recorder asks RadioReference can take minutes (a big system, several requests of it). */
const RR_WAIT_MS = 300_000;

/** Send a RadioReference command and wait for it to be done: null, or why not. */
const rrDone = async (msg: ToRecorder & { id: number }): Promise<string | null> => (await askOr(msg, RR_WAIT_MS, { error: NO_ANSWER as string | null })).error;

/** Sign in to RadioReference with your own premium login (and an app key, when the recorder has none): null, or why not. */
export function radioReferenceSignIn(username: string, password: string, appKey = ""): Promise<string | null> {
  return rrDone({ type: "radioReferenceSignIn", id: nextId++, username, password, ...(appKey ? { appKey } : {}) });
}

/** Forget the RadioReference login. */
export function radioReferenceSignOut(): Promise<string | null> {
  return rrDone({ type: "radioReferenceSignOut", id: nextId++ });
}

/** What radioReferenceUpdate would do to system `system` (its id), nothing kept. */
export function radioReferencePreview(system: number, sid: number): Promise<{ preview: RadioReferencePreview | null; error: string | null }> {
  return askOr({ type: "radioReferencePreview", id: nextId++, system, sid }, RR_WAIT_MS, { preview: null, error: NO_ANSWER });
}

/** Link system `system` (its id) to RadioReference system `sid` and take its talkgroups and sites' names now: null, or why not. */
export function radioReferenceUpdate(system: number, sid: number): Promise<string | null> {
  return rrDone({ type: "radioReferenceUpdate", id: nextId++, system, sid });
}

/** Link conventional system `system` (its id) to RadioReference subcategories `subcats` and add their channels now: null, or why not. */
export function radioReferenceChannels(system: number, subcats: number[]): Promise<string | null> {
  return rrDone({ type: "radioReferenceChannels", id: nextId++, system, subcats });
}

/** The RadioReference systems with System ID `sysId`, asked by the recorder. */
export function radioReferenceFind(sysId: number): Promise<{ systems: RadioReferenceFoundSystem[]; error: string | null }> {
  return askOr({ type: "radioReferenceFind", id: nextId++, sysId }, 120_000, { systems: [], error: NO_ANSWER });
}

/** RadioReference system `sid` (its kind, System IDs, sites, talkgroups), asked by the recorder, to add. */
export function radioReferenceSystem(sid: number): Promise<{ system: RadioReferenceSystem | null; error: string | null }> {
  return askOr({ type: "radioReferenceSystem", id: nextId++, sid }, RR_WAIT_MS, { system: null, error: NO_ANSWER });
}

/** Who is licensed on `signals` within `radiusM` of (lat, lon): asked of trunkrecorder.pro, by the recorder. */
export function lookupLicenses(lat: number, lon: number, radiusM: number, signals: LicenseSignal[]): Promise<{ results: LicenseResultRow[]; error: string | null }> {
  return askOr({ type: "licenseQuery", id: nextId++, lat, lon, radiusM, signals }, 30_000, { results: [], error: NO_LOOKUP });
}

/** Who holds these call signs (heard on the air): asked of trunkrecorder.pro, by the recorder; no location. */
export function lookupCallSigns(callSigns: string[]): Promise<{ results: CallSignHolder[]; error: string | null }> {
  return askOr({ type: "callSignQuery", id: nextId++, callSigns }, 30_000, { results: [], error: NO_LOOKUP });
}

/** What to look licenses up for: the monitored system's control channels, then the signals found (not those ignored). */
export function surveySignals(sv: SurveyState, found: FoundSignal[]): LicenseSignal[] {
  const m = sv.stage === "idle" ? null : sv.monitor;
  const controls = m ? [m.advertisedHz, ...m.secondary].filter((f): f is number => !!f) : [];
  return licenseSignals(controls, found.filter((x) => !x.ignored));
}

/** "Identify surveyed sites": look up the signals found near (lat, lon); the answer lands in `surveyLicenses`. */
export function identifySurvey(lat: number, lon: number, radiusM: number): void {
  const signals = surveySignals(state.survey, state.found);
  if (!signals.length) return;
  const asked: LicenseLookup = { stage: "running", lat, lon, radiusM, results: [], error: null };
  set({ surveyLicenses: asked });
  void lookupLicenses(lat, lon, radiusM, signals).then((r) => {
    if (state.surveyLicenses === asked) set({ surveyLicenses: { ...asked, stage: r.error ? "error" : "done", ...r } });
  });
}

/** "DISTRICT OF COLUMBIA" → "District of Columbia". */
export function licenseeName(s: string): string {
  const small = new Set(["of", "the", "and", "for", "in", "on", "at"]);
  return s.toLowerCase().replace(/[a-z][a-z'.&-]*/g, (w, i: number) => (i > 0 && small.has(w) ? w : w[0].toUpperCase() + w.slice(1)));
}

/** A licensee found on some frequencies: how many of them, its call sign there, and how near. */
export interface Licensee {
  licensee: string;
  callSign: string;
  /** How many of the frequencies looked up it is licensed on. */
  frequencies: number;
  distanceM: number | null;
  bearingCardinal: string | null;
  service: string | null;
  /** None of its licenses there is active. */
  lapsed: boolean;
}

/** Who is licensed on `freqs` (within half a 6.25 kHz channel), by license: the most frequencies first, then the nearest (active before lapsed). */
export function licensees(results: LicenseResultRow[], freqs: number[]): Licensee[] {
  const by = new Map<string, Licensee & { seen: Set<number> }>();
  for (const r of results) {
    if (!freqs.some((f) => Math.abs(r.freqHz - f) <= 3125)) continue;
    for (const x of r.licenses) {
      if (!x.licensee || !x.callSign) continue;
      const k = `${x.licensee}|${x.callSign}`;
      const had = by.get(k);
      const near = (x.distanceM ?? Infinity) < (had?.distanceM ?? Infinity);
      const e = had ?? { licensee: x.licensee, callSign: x.callSign, frequencies: 0, distanceM: x.distanceM, bearingCardinal: x.bearingCardinal, service: x.serviceDesc, lapsed: r.historical, seen: new Set<number>() };
      if (near) Object.assign(e, { distanceM: x.distanceM, bearingCardinal: x.bearingCardinal });
      e.lapsed &&= r.historical;
      e.seen.add(r.freqHz);
      e.frequencies = e.seen.size;
      by.set(k, e);
    }
  }
  return [...by.values()]
    .map(({ seen: _, ...e }) => e)
    .sort((a, b) => b.frequencies - a.frequencies || Number(a.lapsed) - Number(b.lapsed) || (a.distanceM ?? Infinity) - (b.distanceM ?? Infinity));
}

/** What a location lookup found for each frequency, as FCC licenses: the nearest licensee on it (active before lapsed). */
export function lookupLicensesByFreq(results: LicenseResultRow[]): FccLicenses {
  const out: FccLicenses = {};
  for (const r of results) {
    const x = r.licenses.find((l) => l.callSign && l.licensee);
    if (x) out[fccKey(r.freqHz)] = { callSign: x.callSign!.toUpperCase(), name: x.licensee!, from: "lookup" };
  }
  return out;
}

/**
 * A lookup's licenses into `fcc`: on a frequency with none, or another
 * lookup's; on one with the same call sign, its name if it has none. Never
 * in place of the user's, or a call sign heard on the air. How many changed.
 */
export function mergeLookup(fcc: FccLicenses, found: FccLicenses): number {
  let n = 0;
  for (const [k, l] of Object.entries(found)) {
    const had = fcc[k];
    if (!had || (had.from === "lookup" && had.callSign !== l.callSign)) {
      fcc[k] = l;
      n++;
    } else if (had.callSign === l.callSign && !had.name && l.name) {
      fcc[k] = { ...had, name: l.name };
      n++;
    }
  }
  return n;
}

/** Names for the call signs `fcc` has without one, from a call sign lookup. How many it named. */
export function nameCallSigns(fcc: FccLicenses, holders: CallSignHolder[]): number {
  let n = 0;
  for (const [k, l] of Object.entries(fcc)) {
    const h = holders.find((x) => x.callSign === l.callSign && x.licensee);
    if (h && !l.name) {
      fcc[k] = { ...l, name: h.licensee! };
      n++;
    }
  }
  return n;
}

/** Change a system's FCC licenses with `f` (absent again when it leaves none). */
export function editFcc(at: SystemRef | string, f: (fcc: FccLicenses) => void): void {
  updateConfig((c) => {
    const x = systemAt(c, at);
    if (!x) return;
    const fcc = { ...(x.fcc ?? {}) };
    f(fcc);
    if (Object.keys(fcc).length) x.fcc = fcc;
    else delete x.fcc;
  });
}

/**
 * What the survey's license lookup found, and the licenses of the system it
 * looks for (when this is it: a control channel among them), into a system
 * just made from it or added to: the licensee on each of the site's control
 * and voice channels, and the system's name (if it has none).
 */
function withLicenses(sys: System, site: Site, isNew: boolean): void {
  const l = state.surveyLicenses;
  const freqs = [...site.controlChannelsHz, ...site.voiceChannelsHz].map(fccKey);
  const found = l?.stage === "done" ? Object.fromEntries(Object.entries(lookupLicensesByFreq(l.results)).filter(([k]) => freqs.includes(k))) : {};
  const sought = state.surveyFor?.fcc;
  if (sought && site.controlChannelsHz.some((hz) => sought[fccKey(hz)])) for (const k of freqs) if (sought[k]) found[k] = sought[k];
  if (!Object.keys(found).length) return;
  const fcc = { ...(sys.fcc ?? {}) };
  mergeLookup(fcc, found);
  sys.fcc = fcc;
  const top = fccPrimary(fcc, site.controlChannelsHz);
  if (isNew && !sys.name && top?.name) sys.name = licenseeName(top.name);
}

/** The frequencies of some sites (or a conventional system's channels) worth looking licenses up for: control, voice and repeater channels. */
export function siteFrequencies(sites: Site[]): LicenseSignal[] {
  const all = sites.flatMap((x) => [...x.controlChannelsHz, ...x.voiceChannelsHz, ...(x.dmrChannelsHz ?? []), ...(x.nxdnChannelsHz ?? []), ...Object.values(x.lcnTableHz ?? {})]);
  return [...new Set(all.filter((f) => f > 0).map(fccKey))].slice(0, 64).map((k) => ({ freqHz: Number(k) }));
}

/** What applying a survey result did to source `i`. */
export interface SurveyApplied {
  /** What it went into: "dcfd", or "dcfd-1-3, a site of dcfd". */
  system: string;
  /** Its card key. */
  card: string;
  /** The source's centre moved to cover it (false: other systems rely on where it is). */
  centered: boolean;
}

/** Where a survey result goes: a new system, or system `system`'s site `site` (replaced) or a new site of it. */
export type SurveyTarget = "new" | { system: number; site: number | "new" };

/** What the running sites say of themselves, by site id (none of one hearing another site). */
export const heardSites = (): [number, SiteIdentity][] => (state.status?.systems ?? []).flatMap((y) => y.sites).filter((x) => !x.mismatch).map((x) => [x.siteId, x.identity]);

/** Where a site heard belongs in `c`: its system and site, if they're set up (rules.ts, homeOf). The one answer for the scan, its neighbours and the discovered list. */
export const siteHome = (c: Config, type: SystemKind, id: SiteIdentity, controlChannelsHz: number[] = []) => homeOf(c, heardSites(), type, id, controlChannelsHz);

/** What `sys` says of itself on the air (its first site that's heard), else what its site locks do: the network its own sites are on. */
export function systemIdentity(sys: System): SiteIdentity {
  const heard = state.status?.systems.find((y) => y.shortName === sys.shortName)?.sites.map((x) => x.identity) ?? [];
  const fields = networkFields(sys.type);
  return [...heard, ...sys.sites.map((x) => x.expect)].find((id) => fields.length > 0 && fields.every((f) => id[f] != null)) ?? {};
}

/** Ask the directory what these sites `shortName` announces are called and where they are, and keep it. How many it knew. Throws when it can't be asked. */
export async function lookUpSiteNames(shortName: string, sites: { identity: SiteIdentity; freqHz?: number }[]): Promise<number> {
  const sys = state.config?.systems.find((x) => x.shortName === shortName);
  if (!sys) return 0;
  const found = await askDirectory(trpBase(state.config), sites, sys.directory?.id);
  if (found.length)
    updateConfig((c) => {
      const x = c.systems.find((y) => y.shortName === shortName);
      if (x) takeDirectoryNames(x, found, systemIdentity(x));
    });
  return found.length;
}

/** A new site of `sys` (not yet in it): `patch`, with its first site's modulation, band plan and NXDN rate. */
export function newSiteOf(c: Config, sys: System, patch: Partial<Site>): Site {
  const first = sys.sites[0];
  const like: Partial<Site> = first
    ? {
        modulation: first.modulation,
        ...(first.bandplan ? { bandplan: first.bandplan } : {}),
        ...(first.bandplanBaseHz ? { bandplanBaseHz: first.bandplanBaseHz } : {}),
        ...(first.bandplanSpacingHz ? { bandplanSpacingHz: first.bandplanSpacingHz } : {}),
        ...(first.bandplanOffset ? { bandplanOffset: first.bandplanOffset } : {}),
        ...(first.bandplanHighHz ? { bandplanHighHz: first.bandplanHighHz } : {}),
        ...(first.nxdnRate ? { nxdnRate: first.nxdnRate } : {}),
      }
    : {};
  return normalizeSite({ ...like, name: newSiteName(c, sys), ...patch }, sys);
}

/** "dcfd-1-3, a site of dcfd"; a system's only site, the system. */
const siteLabel = (sys: System, site: Site) => (sys.sites.length > 1 ? `${siteNameOf(sys, site)}, a site of ${sys.shortName}` : sys.shortName);

/**
 * Put what the survey found into the config: a site (of a new system, a new
 * site of `target`'s system, or `target`'s site replaced) with its control
 * channels, site identity and voice channels; and source `i`'s ppm and gain,
 * and its centre — unless another site is covered only where that source is now.
 */
export function applySurvey(i: number, sug: SurveySuggestion, target: SurveyTarget): SurveyApplied {
  let applied: SurveyApplied = { system: "", card: "", centered: false };
  updateConfig((c) => {
    const expect: SiteIdentity = { ...sug.identity };
    const b = sug.type === "smartnet" ? sug.bandplan : null;
    const type = sug.type === "smartnet" ? "smartnet" : "p25";
    // (In the config's own terms.)
    const band: Partial<Site> = b ?? {};
    const fields: Partial<Site> = { controlChannelsHz: sug.controlChannels, expect, voiceChannelsHz: sug.voiceChannels, enabled: true, ...band };
    // (Only a system of the kind found takes it: the survey offers no other, and one that changed since gets a new system.)
    let sys = target === "new" ? undefined : c.systems[target.system];
    if (sys?.type !== type) sys = undefined;
    let site: Site;
    if (!sys || target === "new") {
      sys = newSystem(c, { shortName: shortNameFor(c, expect, type === "smartnet"), type, ...fields });
      c.systems.push(sys);
      site = sys.sites[0];
      withLicenses(sys, site, true);
    } else if (target.site !== "new" && sys.sites[target.site]) {
      // Replaced: its name and modulation stay.
      site = normalizeSite({ ...sys.sites[target.site], ...fields }, sys);
      sys.sites[target.site] = site;
      withLicenses(sys, site, false);
    } else {
      site = newSiteOf(c, sys, { name: newSiteName(c, sys, expect), ...fields });
      sys.sites.push(site);
      withLicenses(sys, site, false);
    }
    sys.enabled = true;
    const src = c.sources[i];
    let centered = false;
    if (src && src.type !== "file") {
      if (sug.ppmApply !== null) src.ppm = sug.ppmApply;
      if (src.type === "rtlsdr" && sug.gainDb !== null) {
        src.gainDb = sug.gainDb;
        src.agc = false;
      }
      // Don't strand another site that only this source covers now.
      const within = (f: number) => reaches(src, sug.centerHz, f);
      const stranded = activeSites(c).some(({ sys: y, site: x }) => {
        if (x === site) return false;
        const on = x.controlChannelsHz.map((f) => receiverOf(c, y.shortName, f));
        const onlyHere = on.includes(i) && !on.some((k) => k >= 0 && k !== i);
        return onlyHere && !x.controlChannelsHz.some(within);
      });
      if (!stranded) {
        src.centerHz = sug.centerHz;
        centered = true;
      }
    }
    applied = { system: siteLabel(sys, site), card: systemCard(c, c.systems.indexOf(sys)), centered };
  });
  return applied;
}

/** Where what was added went: `name`, to say so ("dcfd-1-3, a site of dcfd"), and its place in the config. */
export interface Added {
  name: string;
  at: { system: number; site: number } | null;
}

/**
 * Add a site heard on the air (a neighbour the control channel announced, or
 * control channels found): to the site it is, if that is set up; else to its
 * system; else as a new system of its kind, with what `patch` says of it.
 * `from`: the system announcing it, and whether it's of that system (an
 * address may not say whose it is: TETRA's).
 */
export function addSite(controlChannels: number[], expect: SiteIdentity, type: SystemKind, from?: { shortName: string; same: boolean } | null, patch: SystemInput = {}): Added {
  let added: Added = { name: "", at: null };
  updateConfig((c) => {
    const by = c.systems.findIndex((x) => x.shortName === from?.shortName);
    const home = siteHome(c, type, expect, controlChannels);
    const k = from?.same ? by : (home?.system ?? -1);
    // Named already, as a neighbour: the site's own name from now on, whoever gave it.
    const announcing = c.systems[by >= 0 ? by : k];
    const own = announcing && systemIdentity(announcing);
    const named = siteNamed(c, type, expect, announcing && { shortName: announcing.shortName, identity: own! });
    if (announcing && named?.name) forgetSiteName(announcing, expect, own);
    if (k >= 0) {
      const sys = c.systems[k];
      let j = home?.system === k ? home.site : null;
      if (j === null) {
        // (Its system's band plan, not the one a new system would start with.)
        const { shortName: _, bandplan: __, ...its } = patch;
        const site = newSiteOf(c, sys, { ...(its as Partial<Site>), name: newSiteName(c, sys, expect), controlChannelsHz: controlChannels, expect });
        if (named?.name) nameSite(site, freeSiteName(c, sys, named.name), named.origin);
        j = sys.sites.push(site) - 1;
      } else {
        const has = sys.sites[j].controlChannelsHz;
        has.push(...controlChannels.filter((x) => !has.some((y) => sameSignal(x, y))));
      }
      withLicenses(sys, sys.sites[j], false);
      // (Added to be recorded, as a scan's is.)
      if (!systemLacks(sys)) sys.enabled = sys.sites[j].enabled = true;
      added = { name: siteLabel(sys, sys.sites[j]), at: { system: k, site: j } };
      return;
    }
    const sys = newSystem(c, { shortName: shortNameFor(c, expect, type === "smartnet"), type, controlChannelsHz: controlChannels, expect, ...patch });
    // (Start refuses what lacks something, and every system with it: off until it's filled in.)
    if (systemLacks(sys)) sys.enabled = false;
    if (named?.name) nameSite(sys.sites[0], freeSiteName(c, sys, named.name), named.origin);
    withLicenses(sys, sys.sites[0], true);
    c.systems.push(sys);
    added = { name: sys.shortName, at: { system: c.systems.length - 1, site: 0 } };
  });
  return added;
}

const named = (kind: string, of: string, n: number | null | undefined) => ({ shortName: n == null ? kind : `${kind}-${of}${n}` });

/** What a control channel of each kind says of its system beyond its address. */
const SAYS: Partial<Record<SurveyKind, (f: SignalReading) => SystemInput>> = {
  dmrControl: (f) => ({ ...named("dmr", "cc", f.dmr?.colorCode), ...(f.dmr?.colorCode != null ? { colorCode: f.dmr.colorCode } : {}) }),
  tetra: (f) => ({ ...named("tetra", "", f.identity.site), expect: {} }),
  nxdnControl: (f) => ({ ...named("nxdn", "ran", f.nxdn?.ran), ...(f.nxdn?.rate === "nxdn96" ? { nxdnRate: "nxdn96" } : {}), ...(f.nxdn?.ran != null ? { ran: f.nxdn.ran } : {}) }),
  // (Rebanded, as most 800 MHz ones are now: which it is isn't on the air. Off 800 and 900 MHz each has its own plan.)
  smartnet: (f) => ({ ...(f.identity.sysId == null ? { shortName: "smartnet" } : {}), bandplan: smartnetFixedPlan([f.freqHz], true, false) ?? "400_custom" }),
  edacs: () => ({ shortName: "edacs" }),
};

/** The channel a found signal is set up on: a TETRA carrier's is its cell's main one. */
export const foundHz = (f: SignalReading): number => f.tetra?.mainHz ?? f.freqHz;

/** Where a scan's candidate is: as heard, corrected once the radio's error is known. */
export const heardHz = (x: SurveyCandidate): number => x.correctedHz ?? x.freqHz;

/** A trunked system's site found: its control channels, the best heard first, and all they say of it between them. */
export interface FoundSite {
  type: SystemKind;
  signals: FoundSignal[];
  identity: SiteIdentity;
}

/** The trunked systems' sites among the found signals `list`, in its order: P25's control channels of one site together, TETRA's carriers of one cell. */
export function foundSites(list: FoundSignal[]): FoundSite[] {
  const sites: FoundSite[] = [];
  for (const f of list) {
    const of = signalSystem(f.kind);
    if (!of?.control) continue;
    const one = sites.find((x) => x.type === of.type && (foundHz(x.signals[0]) === foundHz(f) || sameSite(x.identity, f.identity)));
    if (!one) sites.push({ type: of.type, signals: [f], identity: { ...f.identity } });
    else {
      one.signals = [...one.signals, f].sort((a, b) => b.snrDb - a.snrDb);
      one.identity = { ...f.identity, ...known(one.identity) };
    }
  }
  return sites;
}
/** The fields of an address that are known. */
const known = (id: SiteIdentity): SiteIdentity => Object.fromEntries(Object.entries(id).filter(([, v]) => v != null));

/** The control channels a found site is set up with. */
export const siteHz = (x: { signals: SignalReading[] }): number[] => [...new Set(x.signals.map(foundHz))];

/** What of the found signals isn't set up, as they're listed: trunked systems, a site each, and the other signals. */
export function newFound(c: Config, list: FoundSignal[]): { sites: FoundSite[]; channels: number } {
  const fresh = list.filter((f) => foundPlace(c, f) === "new");
  const sites = foundSites(fresh);
  return { sites, channels: fresh.length - sites.flatMap((x) => x.signals).length };
}

/** Add a trunked site found, with all its control channels (`addSite`). */
export function addFoundSite(x: Pick<FoundSite, "type" | "identity"> & { signals: SignalReading[] }): Added {
  return addSite(siteHz(x), known(x.identity), x.type, null, SAYS[x.signals[0].kind]?.(x.signals[0]));
}

/** The conventional channel a found signal is set up as: with no code, so everyone on it is recorded. */
export const foundChannel = (f: SignalReading): Channel => ({ freqHz: foundHz(f), mode: f.kind === "nxdn" ? (f.nxdn?.rate ?? "nxdn48") : (f.kind as Channel["mode"]), name: "", enabled: true });

/**
 * Put `rows` in conventional system `to` of `c` (in an updateConfig), or a new
 * one: like `like`, the system they come from, when there is one, and with its
 * Record off if the radios can't take it beside what's on, so what is on still
 * starts. The one way channels found, or moved, get to a system.
 */
function putChannels(c: Config, rows: Channel[], to: ChannelsTo, like?: Conventional): Conventional {
  if (to !== "new") {
    c.conventional[to].channels.push(...rows);
    return c.conventional[to];
  }
  // (How it records; not which one it is, nor where its channels came from.)
  const { id: _i, shortName: _s, name: _n, channels: _c, channelFile: _f, channelFileStatus: _t, radioReference: _r, fcc: _l, ...its } = like ?? ({} as Conventional);
  const conv = newConventional(c, { ...structuredClone(its), channels: rows });
  delete (conv as unknown as Record<string, unknown>)[CARD];
  const k = c.conventional.push(conv) - 1;
  conv.enabled &&= recordsBeside(c, k);
  return conv;
}

/** Channels put in a system (`edit`: which one; undefined: there were none to put), and a line saying so: `what`, where, and what now keeps them from being recorded. Its card key. */
function channelsPut(what: () => string, edit: (c: Config) => Conventional | undefined): string | undefined {
  const before = state.config && startProblem(state.config);
  let conv: Conventional | undefined;
  updateConfig((c) => void (conv = edit(c)));
  if (!conv) return undefined;
  const now = startProblem(state.config!);
  const but = !conv.enabled ? "Its Record is off." : now !== before ? now : null;
  setNotice([`${what()} to ${conv.shortName}.`, but].filter(Boolean).join(" "));
  return convKey(conv, state.config!.conventional.indexOf(conv), state.config!.conventional);
}

/** Add a signal found that isn't a site's control channel to conventional system `to` (its card key, or "new"; left out, or gone: the one it belongs in). The system's card key. */
export function addFoundChannel(f: SignalReading, to?: string): string | undefined {
  const row = foundChannel(f);
  return channelsPut(() => `Added ${formatMhz(row.freqHz)} MHz`, (c) => putChannels(c, [row], conventionalHeld(c, to) ?? channelHome(c, [row])));
}

/** The rows of `all` that move with `rows`: every one on their frequencies (a frequency belongs to one system). */
export const withShared = (all: Channel[], rows: Channel[]): Channel[] => all.filter((x) => rows.some((y) => sameChannel(x, y)));

/** Move conventional system `from`'s rows `picked`, and those sharing their frequencies, to system `to` (left out, or gone: the one they belong in), all by card key: as they are, with their frequencies' licenses. Those gone since aren't moved. */
export function moveChannels(from: string, picked: string[], to?: string): void {
  let n = 0;
  channelsPut(() => `Moved ${n} channel${n === 1 ? "" : "s"}`, (c) => {
    const k = placeOf(c.conventional, from);
    const old = c.conventional[k];
    const rows = old ? withShared(old.channels, picked.flatMap((x) => heldIn(old.channels, x) ?? [])) : [];
    if (!rows.length) return undefined;
    n = rows.length;
    const at = conventionalHeld(c, to) ?? channelHome(c, rows, k);
    old.channels = old.channels.filter((x) => !rows.includes(x));
    // (A row's card key is its old table's.)
    for (const x of rows) delete (x as unknown as Record<string, unknown>)[CARD];
    const conv = putChannels(c, rows, at, old);
    const licenses = Object.entries(old.fcc ?? {}).filter(([key]) => rows.some((x) => x.freqHz > 0 && fccKey(x.freqHz) === key));
    if (licenses.length) {
      conv.fcc = { ...Object.fromEntries(licenses), ...conv.fcc };
      const left = Object.entries(old.fcc!).filter(([key]) => !licenses.some(([k]) => k === key) || old.channels.some((x) => x.freqHz > 0 && fccKey(x.freqHz) === key));
      if (left.length) old.fcc = Object.fromEntries(left);
      else delete old.fcc;
    }
    return conv;
  });
}

/** Dismiss a found signal, or take that back. */
export function ignoreFound(f: FoundSignal, ignore: boolean): void {
  transport.send({ type: "foundIgnore", freqHz: f.freqHz, ignore });
}

/** Where a found signal stands: set up already, dismissed, not identified, or new (a suggestion). */
export type FoundPlace = "new" | "setUp" | "ignored" | "other";
export function foundPlace(c: Config, f: FoundSignal): FoundPlace {
  if (ownerOf(c, foundHz(f))) return "setUp";
  return f.ignored ? "ignored" : f.kind === "other" ? "other" : "new";
}

/** Open key container `source` with its password, or (no password) lock it again. */
export function unlockKeys(source: string, password: string | null): void {
  transport.send(password === null ? { type: "lockKeys", source } : { type: "unlockKeys", source, password });
}

// ── run ──────────────────────────────────────────────────────────────────────

export function start(): void {
  flushConfig();
  set({ error: null, runError: null, ended: false });
  transport.send({ type: "start" });
  if (state.listen) void player.resume().catch(() => {});
}

/** Stop recording and end the desktop app (the web build has nothing to quit). */
export async function quitApp(): Promise<void> {
  if (isRecording(state.phase) && !(await confirmed({ title: "Recording is running. Quit anyway?", question: "Calls in progress are saved.", action: "Quit" }))) return;
  flushConfig();
  transport.send({ type: "quit" });
}

export function stop(): void {
  transport.send({ type: "stop" });
}

/** System `id` (trunked or conventional: its config id) switched on or off, as Setup's Record switch (the recorder saves it): while recording, it stops or starts at once and the others record on (a system off at Start waits for the next one). Its radios stay open. After this browser's edit not sent yet. */
export function setSystemEnabled(id: number, enabled: boolean): void {
  flushConfig();
  transport.send({ type: "setSystemEnabled", system: id, enabled });
}

/** Try system `id`'s (its config id) share with the directory, which failed, again now. */
export function shareNow(id: number): void {
  transport.send({ type: "shareNow", system: id });
}

/** Release the run's radio `source` (its id) while recording (closed, to swap or look at it; the others record on), or resume it. Not saved. */
export function releaseRadio(source: number, release: boolean): void {
  transport.send({ type: release ? "releaseRadio" : "resumeRadio", source });
}

// ── the recorder's update of itself ──────────────────────────────────────────
// Asked for here, done by the recorder, which says each stage (`update`) and closes the connection to start again on the new
// version. That one's greeting has this page load itself again; the old one's, that it's back (update.ts has the rules).

/** The recorder's version this page came from: the first that greeted it, or the one it loaded itself again for. */
let pageVersion: string | null = null;
/** This browser asked for the update under way: once it's done, it says so. */
let askedUpdate = false;
/** The update under way changes the call store, so coming back can take longer. */
let storeChanges = false;
/** Looking whether the version that's here is here to stay. */
let arrival: ReturnType<typeof setTimeout> | null = null;
/** A new version has to hold this long before the page loads from it (one that fails at once would leave a page that didn't load); while it's still getting its recording started, or an edit saved, up to the second. */
const HOLDS_MS = 3000;
const HOLDS_AT_MOST_MS = 15_000;

/** Install the latest release of the recorder and start again on it; asked again at `ready`, go on. After this browser's edit not sent yet. */
export function installUpdate(): void {
  flushConfig();
  set({ error: null });
  askedUpdate = true;
  transport.send({ type: "installUpdate" });
}

/** Put away what the recorder last said of an update (its banner), in this browser. */
export function putUpdateAway(): void {
  if (state.update && !going(state.update.stage)) seen(wordKey(state.startedAt, state.update));
}

function loadUpdateSeen(): string | null {
  try {
    return localStorage.getItem(UPDATE_SEEN_KEY);
  } catch {
    return null;
  }
}
function seen(updateSeen: string | null): void {
  if (updateSeen === state.updateSeen) return;
  set({ updateSeen });
  try {
    if (updateSeen !== null) localStorage.setItem(UPDATE_SEEN_KEY, updateSeen);
    else localStorage.removeItem(UPDATE_SEEN_KEY);
  } catch {
    // Kept for this session only.
  }
}

/** The recorder is starting again on another version (`here`: that has greeted this page): waited for, from the first word of it on. */
function waitForUpdate(here: string | null): void {
  const was = state.updating;
  const files = state.host?.platform.store?.sizes;
  const lateMs = lateAfter(storeChanges ? (files ? files.fileBytes + files.walBytes : 0) : null);
  set({ updating: { from: was?.from ?? pageVersion ?? "", to: here ?? was?.to ?? state.update?.version ?? null, since: was?.since ?? Date.now(), lateMs: was?.lateMs ?? lateMs, here: here !== null } });
}

function leaveField(): void {
  const at = globalThis.document?.activeElement as HTMLElement | null | undefined;
  if (at?.matches?.("input, textarea")) at.blur();
}

function dropArrival(): void {
  if (!arrival) return;
  clearTimeout(arrival);
  arrival = null;
  if (state.updating) set({ updating: { ...state.updating, here: false } });
}

/** Greeted by `version`: this page's own, or the one it loads itself again for. */
function greetedBy(version: string): void {
  // (The browser build is its own recorder.)
  if (transport.kind !== "desktop") return;
  const what = greeted(version, pageVersion, !!state.updating, state.update);
  pageVersion ??= version;
  if (what === "on" && state.updating) set({ updating: null });
  if (what !== "load") return;
  dropArrival();
  waitForUpdate(version);
  const since = Date.now();
  const look = () => {
    const held = Date.now() - since;
    if (held < HOLDS_MS || ((state.phase === "starting" || unsaved()) && held < HOLDS_AT_MOST_MS)) return void (arrival = setTimeout(look, 250));
    arrival = null;
    pageVersion = version;
    if (!loadAgain()) set({ updating: null, notice: `The recorder is v${version} now. Reload this page.` });
  };
  look();
}

// ── live audio ───────────────────────────────────────────────────────────────

/** The short name of the system a call or audio frame names by number (its number this run); "" if unknown. */
export function systemNameOf(s: AppState, system: number): string {
  return s.status?.systemNames?.[system] ?? "";
}

/** The `listen` filters the page's one system (its id; null = any) and talkgroup (null = any) make. */
const listenFilters = (system: number | null, talkgroup: number | null): ListenFilter[] => (system === null && talkgroup === null ? [] : [{ system, talkgroup }]);

function listenMessage(on: boolean, system: number | null, talkgroup: number | null): ToRecorder {
  return on ? { type: "listen", on, filters: listenFilters(system, talkgroup) } : { type: "listen", on };
}

/** Live audio on/off; optionally only one system's (its id; null = any) and/or one talkgroup's. */
export function setListen(on: boolean, system: number | null = state.listenSystem, talkgroup: number | null = state.listenTalkgroup): void {
  set({ listen: on, listenSystem: system, listenTalkgroup: talkgroup });
  transport.send(listenMessage(on, system, talkgroup));
  if (on) void player.resume().catch(() => {});
  else player.stop();
}

function onAudio(a: AudioChunk): void {
  // (What's still on its way after the filters changed: the recorder sends only what they want.)
  if (state.listen && listenWants(listenFilters(state.listenSystem, state.listenTalkgroup), systemId(state.status, a.system), a.talkgroup)) player.play(a);
}

// ── kept as the page loads itself again ──────────────────────────────────────

keep("version", () => pageVersion, (was) => void (typeof was === "string" && (pageVersion = was)));
keep("updated", () => askedUpdate && pageVersion, (was) => void (typeof was === "string" && addNotice(`Updated to v${was}.`)));
// (Not applied yet: still so in the page that comes. But not one with a key or password in it, which would stay in the tab's storage if that page never came. All of it goes, not the secret alone: applied without that, it would be another change than the one made. Its name does come, to say so.)
keep("held", () => state.held.filter((h) => !holdsSecret(h)), (was) => set({ held: (Array.isArray(was) ? (was as HeldChange[]) : []).filter((h) => typeof h?.form?.plugin === "string" && typeof h.name === "string" && !!h.values && typeof h.values === "object") }));
keep("dropped", () => [...new Set(state.held.filter(holdsSecret).map((h) => h.name))], (was) => {
  const names = (Array.isArray(was) ? was : []).filter((n) => typeof n === "string" && n);
  if (names.length) addNotice(`Your changes to ${names.join(", ")} weren't applied, and are gone: passwords and keys aren't kept when this page loads again. Make them again.`);
});
keep("listen", () => state.listen && { system: state.listenSystem, talkgroup: state.listenTalkgroup }, (was) => void (was && typeof was === "object" && listenAgain(was as { system: number | null; talkgroup: number | null })));

/** Whether change `h` can have a secret in it, by its plugin's manifest; when that isn't known, it can. */
function holdsSecret({ form, values }: HeldChange): boolean {
  const m = state.plugins?.plugins.find((p) => p.id === form.plugin)?.manifest;
  return mayHaveSecret(form.kind === "settings" || form.kind === "override" ? m?.config : m?.system_config, values);
}

/** Say `text` too, after what's said already. */
function addNotice(text: string): void {
  setNotice(state.notice ? `${state.notice} ${text}` : text);
}

/** Live audio on again, as it was in the page before, if the browser lets this one play before it's clicked in; else off, saying so. */
async function listenAgain({ system, talkgroup }: { system: number | null; talkgroup: number | null }): Promise<void> {
  set({ listen: true, listenSystem: system, listenTalkgroup: talkgroup });
  const plays = await Promise.race([player.resume().then(() => true, () => false), new Promise<boolean>((r) => setTimeout(() => r(false), 1000))]);
  if (plays || !state.listen) return;
  setListen(false);
  addNotice("The browser stopped live audio as this page loaded again: turn it on again.");
}
