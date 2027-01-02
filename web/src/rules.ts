// The config's rules, the recorder's own: crates/trunk-web/src/rules.rs,
// over trunk-app's config.rs, compiled to WebAssembly (src/web/pkg, which
// `npm run wasm` builds). Setup says why Start would refuse as Start says it,
// places sources where Start will, and reads a stored config as the
// recorder reads one. Nothing here is written twice.
//
// The page awaits loadRules() before it renders (main.tsx); the engine worker
// loads the same module itself; under Node (npm test) it is loaded from its
// file on first use. For the store's config — which never changes in place:
// an edit makes a new one — answers are kept until it is replaced
// (configReplaced); for any other (a draft being edited) they are worked out
// each time.

import init, * as wasm from "./web/pkg/trunk_web.js";
import type { CallFates, Channel, Config, Conventional, FoundSignal, SignalReading, SiteIdentity, SurveyKind, SystemStatus, TalkgroupPick, FoundRadio, RadioCaps, HzRange, LossKind, Origin, OriginKind, PluginManifest, PluginSetup, SignalDef, Site, System, Talkgroup, TapInfo, TalkgroupEdit, TonePatternKind, UnitName } from "./protocol.ts";
import type { LicenseSignal } from "./controller.ts";
import type { SystemKind } from "./systemKinds.gen.ts";

let ready = false;

/** Load the rules (once; later calls return at once). */
export async function loadRules(): Promise<void> {
  if (!ready) await init();
  ready = true;
}

/** Ready to use: under Node, read from its file now. */
function rules(): typeof wasm {
  if (ready) return wasm;
  const node = (globalThis as { process?: { versions?: { node?: string }; getBuiltinModule?: (m: string) => unknown } }).process;
  if (node?.versions?.node && node.getBuiltinModule) {
    const fs = node.getBuiltinModule("node:fs") as { readFileSync: (u: URL) => Uint8Array };
    wasm.initSync({ module: fs.readFileSync(new URL("./web/pkg/trunk_web_bg.wasm", import.meta.url)) });
    ready = true;
    return wasm;
  }
  // (The worker loads the module itself before it reads a config.)
  ready = true;
  return wasm;
}

/** What's wrong with a talkgroup list (numbers, ranges, patterns), as the recorder and plugins read one; null: nothing. */
export function talkgroupListProblem(list: readonly unknown[]): string | null {
  return rules().talkgroupListProblem(JSON.stringify(list.map(String))) || null;
}

/** Which of `numbers` `pick` takes, as the recorder matches them; `problem`: why it can't say (then none is told). */
export function talkgroupsPicked(pick: TalkgroupPick | undefined, numbers: readonly number[]): { picked: boolean[]; problem: string | null } {
  return JSON.parse(rules().talkgroupsPicked(JSON.stringify(pick ?? {}), Uint32Array.from(numbers))) as { picked: boolean[]; problem: string | null };
}

/** Every signal tap, in the order of the receive chain: the recorder's own list. */
export function signalTaps(): TapInfo[] {
  return JSON.parse(rules().signalTaps()) as TapInfo[];
}

let fates: CallFates | undefined;

/** Why a call wasn't recorded or kept, and how one ends, each with its label: the recorder's own table (SDK `fate.rs`). */
export function callFates(): CallFates {
  return (fates ??= JSON.parse(rules().callFates()) as CallFates);
}

/** A fate's label (its key where the recorder lists none). */
export function fateLabel(kind: keyof CallFates, key: string): string {
  return callFates()[kind].find((f) => f.key === key)?.label ?? key;
}

/** Whether a copy with fate `key` was kept (the recorder's `CopyFate::kept`). */
export function copyKept(key: string): boolean {
  return !!callFates().copy.find((f) => f.key === key)?.kept;
}

/** A filename format's pieces and what's wrong with it: the recorder's own reading (filename.rs). */
export function filenameFormat(format: string): { pieces: FilenamePiece[]; problems: string[] } {
  return JSON.parse(rules().filenameFormat(format)) as { pieces: FilenamePiece[]; problems: string[] };
}

/** What's wrong with one piece of a filename format on its own, or null. */
export function filenamePieceProblem(p: FilenamePiece): string | null {
  return rules().filenamePieceProblem(JSON.stringify(p)) || null;
}

let tokens: string[] | undefined;

/** The tokens a filename format may use: the recorder's list. */
export function filenameTokens(): string[] {
  return (tokens ??= JSON.parse(rules().filenameTokens()) as string[]);
}

/** One piece of a filename format: a token, a start time, a folder, plain text. */
export type FilenamePiece =
  | { kind: "token"; name: string }
  /** `{time:FMT}` (local) or `{ztime:FMT}` (UTC). */
  | { kind: "time"; utc: boolean; fmt: string }
  /** A folder: `/` or `\`. */
  | { kind: "sep" }
  | { kind: "text"; text: string };

/** The talkgroup files an older config's JSON holds, as JSON by short name (migrate.ts). */
export function configTalkgroups(json: string): string {
  return rules().configTalkgroups(json);
}

/** The unit names files an older config's JSON holds (`unitNames.csv`), as JSON by short name (migrate.ts). */
export function configUnitNames(json: string): string {
  return rules().configUnitNames(json);
}

/** A talkgroup file read ([`talkgroupsFromCsv`]): its rows, and what in it was passed over. */
export interface TalkgroupFileReport {
  talkgroups: Talkgroup[];
  /** No header: the old fixed columns (Decimal, Hex, Mode, Alpha Tag, Description, Tag, Group, Priority). */
  legacy: boolean;
  /** Rows with no talkgroup number in the Decimal column (their text, the first few). */
  skipped: string[];
  /** Columns neither Trunk Recorder nor this app knows (kept, as each row's `extra`). */
  unknownColumns: string[];
  /** Header problems Trunk Recorder would stop at (it needs Decimal, Mode and Description). */
  missing: string[];
}

/** A talkgroup file (Trunk Recorder's CSV, or one a spreadsheet saved) read as the recorder reads one (trunk_core::trunk::read_rows). */
export function talkgroupsFromCsv(text: string): TalkgroupFileReport {
  return JSON.parse(rules().talkgroupsFromCsv(text)) as TalkgroupFileReport;
}

/** Talkgroups as a talkgroup file: Trunk Recorder's headed CSV, comments and columns of their own kept ("" for none). */
export function talkgroupsToCsv(rows: Talkgroup[]): string {
  return rules().talkgroupsToCsv(JSON.stringify(rows));
}

/** `rows` with talkgroup `number` edited as `edit` says, by `origin`: the recorder's own edit for setTalkgroup. */
export function talkgroupsEdit(rows: Talkgroup[], number: number, edit: TalkgroupEdit, origin: Origin): Talkgroup[] {
  return JSON.parse(rules().talkgroupsEdit(JSON.stringify(rows), number, JSON.stringify(edit), JSON.stringify(origin))) as Talkgroup[];
}

/** Talkgroups `next` in place of `rows`, as the recorder takes setTalkgroups (`from`: its `from`, with the time set): rows that change are `from`'s. */
export function talkgroupsReplace(rows: Talkgroup[], next: Talkgroup[], from: Origin | undefined): Talkgroup[] {
  return JSON.parse(rules().talkgroupsReplace(JSON.stringify(rows), JSON.stringify(next), from ? JSON.stringify(from) : "")) as Talkgroup[];
}

/** A unit names file read ([`unitNamesFromCsv`]): its rows, and the patterns that aren't regular expressions. */
export interface UnitNamesFileReport {
  unitNames: UnitName[];
  bad: string[];
}

/** A unit names file (Trunk Recorder's unitTagsFile) read as the recorder reads one (trunk_core::trunk::read_unit_names). */
export function unitNamesFromCsv(text: string): UnitNamesFileReport {
  return JSON.parse(rules().unitNamesFromCsv(text)) as UnitNamesFileReport;
}

/** Radio names as a unit names file. */
export function unitNamesToCsv(rows: UnitName[]): string {
  return rules().unitNamesToCsv(JSON.stringify(rows));
}

/** `rows` with radio `unit` named `name` ("": its own name taken out), by `origin`: the recorder's own edit for setUnitName. */
export function unitNamesEdit(rows: UnitName[], unit: number, name: string, origin: Origin): UnitName[] {
  return JSON.parse(rules().unitNamesEdit(JSON.stringify(rows), unit, name, JSON.stringify(origin))) as UnitName[];
}

/** Radio names `next` in place of `rows`, as `talkgroupsReplace`. */
export function unitNamesReplace(rows: UnitName[], next: UnitName[], from: Origin | undefined): UnitName[] {
  return JSON.parse(rules().unitNamesReplace(JSON.stringify(rows), JSON.stringify(next), from ? JSON.stringify(from) : "")) as UnitName[];
}

/** Each system's names looked up, by its rows and mode: made once for each. */
const namers = new WeakMap<UnitName[], Map<string, wasm.UnitNamer>>();

/** Radio `unit`'s name by `rows` in `mode` (`heard`: the talker alias heard for it), as the recorder names its calls' talkers. */
export function unitNameOf(rows: UnitName[], mode: string, unit: number, heard: string | undefined): string | undefined {
  let byMode = namers.get(rows);
  if (!byMode) namers.set(rows, (byMode = new Map()));
  let namer = byMode.get(mode);
  if (!namer) {
    namer = new (rules().UnitNamer)(JSON.stringify(rows), mode);
    byMode.set(mode, namer);
  }
  return namer.name(unit, heard);
}

/** The store's config now, and what has been worked out of it. */
let current: Config | null = null;
let kept = new Map<unknown, unknown>();

/** The store's config is now `c` (controller.ts): what was kept was of the one before. */
export function configReplaced(c: Config | null): void {
  if (c !== current) {
    current = c;
    kept = new Map();
  }
}

/** `f(config)`: for the store's config, worked out once while it lasts. */
function perConfig<T>(f: (json: string) => T): (c: Config) => T {
  const rule = (c: Config): T => {
    if (c !== current) return f(JSON.stringify(c));
    if (!kept.has(rule)) kept.set(rule, f(JSON.stringify(c)));
    return kept.get(rule) as T;
  };
  return rule;
}

/** A source's guard band when it sets none, Hz (the recorder's DEFAULT_GUARD_HZ). */
export const DEFAULT_GUARD_HZ = 75_000;

/** Why the config can't start, or null (the recorder's Config::problem). */
export const startProblem = perConfig((j) => rules().configProblem(j) ?? null);

/** Two systems sharing a short name, or one without, or two sites of a system one name (Config::name_problem), or null. */
export const nameProblem = perConfig((j) => rules().configNameProblem(j) ?? null);

/** Each source's label (Source::label, "RTL-SDR SN 200": the radio it opens) and title ("Source 2 (Whip)", Source::title: what every message and page calls it), for showing. A source is told from another by its `id`, not these. */
export const sourceNames = perConfig((j) => JSON.parse(rules().configSources(j)) as { label: string; title: string }[]);

/** Whose a frequency is (Config::owner_of): its system's short name; `control`: one a site listens to all the time (a control channel, or one watched as one is). */
export interface Owner {
  shortName: string;
  control: boolean;
}
const owners = perConfig((j) => new (rules().Owners)(j));

/** Whose the signal at `hz` is already, by `c` as it is being edited (Config::owner_of, what the recorder leaves alone when it finds signals): undefined when it isn't set up. */
export function ownerOf(c: Config, hz: number): Owner | undefined {
  const o = owners(c).ownerOf(hz);
  return o === undefined ? undefined : (JSON.parse(o) as Owner);
}

/** The trunked system a voice channel found on the air may be one of, by its code and band, as set or as the running systems (`live`) heard (Config::maybe_of): its short name. */
export function maybeOf(c: Config, live: SystemStatus[], f: SignalReading): string | undefined {
  const heard: [number, SiteIdentity[]][] = live.map((y) => [y.id, y.sites.map((x) => x.identity)]);
  return owners(c).maybeOf(JSON.stringify(f), JSON.stringify(heard));
}

/** Where conventional channels go: a conventional system, by its place in the config, or a new one. */
export type ChannelsTo = number | "new";

/** Where channels were found to go, kept as `owners` is: Discovered asks it of every row it shows. */
const homes = perConfig(() => new Map<string, ChannelsTo>());

/** Where `channels` go: the conventional system nearest them that they fit, not `from` (Config::channel_home). */
export function channelHome(c: Config, channels: Channel[], from?: number): ChannelsTo {
  const [kept, rows] = [homes(c), JSON.stringify(channels)];
  const key = `${from ?? ""} ${rows}`;
  if (!kept.has(key)) kept.set(key, owners(c).channelHome(rows, from) ?? "new");
  return kept.get(key)!;
}

/** The channels of conventional system `k` that the radios can't receive with the rest of it however they're tuned, Hz (Config::channels_missed). */
export function channelsMissed(c: Config, k: number): number[] {
  return Array.from(owners(c).channelsMissed(k));
}

/** Whether `channels` fit in system `to`: they put nothing out of the radios' reach that wasn't already (Config::channels_fit). */
export function channelsFit(c: Config, to: ChannelsTo, channels: Channel[]): boolean {
  return to === "new" || owners(c).channelsFit(to, JSON.stringify(channels));
}

/** Whether conventional system `k` can be recorded beside everything else that's on (Config::records_beside). */
export function recordsBeside(c: Config, k: number): boolean {
  return owners(c).recordsBeside(k);
}

/** Whether some system that records names encryption keys, so a call may be decrypted (Config::has_keys). */
export const hasKeys = perConfig((j) => rules().configHasKeys(j));

/** Some talkgroups that wait alike (trunk-app delay.rs `OwnDelay`): as the rules' lists name them, a narrower entry over a wider one. */
export interface OwnDelay {
  talkgroups: string[];
  delayS: number;
}
/** What the delay rules come to for a plugin on a system (`InEffect`): the talkgroups no rule names wait `restS`. */
export interface InEffect {
  restS: number;
  own: OwnDelay[];
}
const delayRules = perConfig((j) => new (rules().DelayRules)(j));

/** How long the plugin copy `label` waits for calls on `system` (its short name), by the rule the recorder holds them by (Delays::in_effect). */
export function delaysInEffect(c: Config, label: string, system: string): InEffect {
  const e = delayRules(c).inEffect(label, system);
  return e === undefined ? { restS: 0, own: [] } : (JSON.parse(e) as InEffect);
}

/** `c` without what names a copy of a plugin it no longer has: a system's settings for it, and its label in delay rules (Config::drop_gone_copies, as the recorder takes any edit). */
export function dropGoneCopies(c: Config): Config {
  const kept = rules().configDropGoneCopies(JSON.stringify(c));
  return kept === undefined ? c : (JSON.parse(kept) as Config);
}

/** What copy `copy` of plugin `id` goes by in delay rules, problems, notes and its data folder: `id` for the first, `id#N` for copy N (CopyId::label). */
export function copyLabel(id: string, copy: number): string {
  return rules().copyLabel(id, copy);
}

/** A label's plugin id and copy number (CopyId::parse). */
export function parseLabel(label: string): { id: string; copy: number } {
  return JSON.parse(rules().parseLabel(label)) as { id: string; copy: number };
}

/** A plugin as the config starts it: one copy, off. */
export function newPluginSetup(): PluginSetup {
  return JSON.parse(rules().newPluginSetup()) as PluginSetup;
}

/** `setup` with another copy named `name`, off: the next number, and a name no other copy has ("Home 2"; PluginSetup::add_copy). Its number is `copy`. */
export function addCopy(setup: PluginSetup, name: string): { setup: PluginSetup; copy: number } {
  return JSON.parse(rules().addCopy(JSON.stringify(setup), name)) as { setup: PluginSetup; copy: number };
}

/** What a plugin takes, by the topics it subscribes to (trunk-app plugins.rs `Takes`): some of it may be of decrypted calls, and some the config's delays hold back. */
export function pluginTakes(m: Pick<PluginManifest, "subscribe">): { decrypted: boolean; delayed: boolean } {
  return JSON.parse(rules().pluginTakes(JSON.stringify(m.subscribe))) as { decrypted: boolean; delayed: boolean };
}

/** Whether version `a` is newer than `b`, as the recorder tells an update (a prerelease is older than its release). */
export function newer(a: string, b: string): boolean {
  return rules().newerVersion(a, b);
}

/** Where each system's series go, recording or not (Config::series_keys): by its id, its own key (`sys/<short name>`), each site's by its id, and (conventional) each channel's it records. */
export interface SeriesKeys {
  id: number;
  key: string;
  sites: [number, string][];
  channels: string[];
}
export const seriesKeys = perConfig((j) => JSON.parse(rules().configSeriesKeys(j)) as SeriesKeys[]);

/** Whether the storage settings keep where talkgroups and radios are heard, by site (StorageSettings::keeps_sites). */
export const keepsSites = perConfig((j) => rules().configKeepsSites(j));

/** The id a source added to `c` now is given: above every one it has and its `nextSourceId` (Config::free_source_id), as the recorder numbers one. */
export const freeSourceId = perConfig((j) => rules().configFreeSourceId(j));

/** A source, by its place in the config and its title ("Source 2 (Whip)"). */
export interface SourceRef {
  index: number;
  title: string;
}
/** Why a found radio can't be a source's own: no serial or another's (with more than one of its family plugged in), or another source names it. */
export type Unpickable =
  /** `twin`: the first found before it that it can't be told from (none: it is the first). */
  | { why: "noSerial" | "sameSerial"; twin?: number | null }
  | ({ why: "source" } & SourceRef);
/**
 * A found radio, to one source: why it can't be its own, another source on "the first found" that takes it (a kind
 * its driver picks: may take it), and `at`: its kind may be named by place (an RTL-SDR's `deviceIndex`) and it
 * can't be told apart by its serial, or this source names it so: a source names it by this place among its kind's.
 */
export interface RadioPick {
  unpickable?: Unpickable;
  first?: SourceRef;
  at?: number;
}

/**
 * The radios found (the `radios` message's: their kind, what names them and that name), as source `i` (null: a new
 * one, or one to scan with) may be set to them (Config::radio_picks; one on the network isn't a driver's to pick, and
 * says nothing); with, when an RTL-SDR can't be told apart, a serial none has (`freeSerial`), for rtl_eeprom; and
 * `own`, the place in `found` of the one source `i` opens (Config::takes).
 */
export function radioPicks(c: Config, i: number | null, found: Pick<FoundRadio, "kind" | "by" | "id">[]): { radios: RadioPick[]; freeSerial?: string; own?: number } {
  return JSON.parse(rules().configRadioPicks(JSON.stringify(c), i ?? -1, JSON.stringify(found)));
}

/** The source each frequency the config lists is received on, as Start will choose it, pins and all (Config::receivers); source null: none it may be received on reaches it. */
export const receivers = perConfig((j) => JSON.parse(rules().configReceivers(j)) as { system: string; hz: number; source: number | null }[]);

/** Each source's centre: as set, or (0 = auto) where Start places it; null where nothing fits (Config::resolved_centers). */
export const resolvedCenters = perConfig((j) => Array.from(rules().configCenters(j), (c) => c || null));

/** How far from a source's centre a channel may be: half its band less the guard (never under a quarter of the band). */
export function usableHalfWidth(rateHz: number, guardHz: number = DEFAULT_GUARD_HZ): number {
  return rules().usableHalfWidth(rateHz, guardHz);
}

/** A source to place (placeSources): its rate and guard, and its centre if it can't move (a capture file). */
export interface Placing {
  rateHz: number;
  guardHz?: number;
  fixedHz?: number | null;
}

/**
 * What radios are placed to reach (place::Targets): groups of channels, each
 * with how much it counts (calls seen; 1 when unknown), what it needs reached
 * before any channel counts — one of `need` (a site's control channels), or
 * with `all` every one (a conventional system's channels) — and on any
 * source (the guide's are).
 */
export interface Targets {
  groups: { channels: { hz: number; weight: number }[]; need?: number[]; all?: boolean }[];
}

/**
 * Where to tune each radio, as Start places auto ones (the recorder's
 * place_sources): a fixed one stays, each other over a group of needs not
 * reached yet, then the busiest channels still out of reach, else alongside;
 * each off the DC spike.
 */
export function placeSources(sources: Placing[], targets: Targets): (number | null)[] {
  return JSON.parse(rules().placeSources(JSON.stringify({ sources, targets })));
}

/** How good a way of tuning the sources is (place::Score), compared in this order. */
export interface AdviceScore {
  /** Systems (sites, conventional systems) whose control channel, or channels, no source reaches. */
  unmet: number;
  /** The weight of channels reached (one each; calls heard, when known). */
  reached: number;
  /** Sources something needs. */
  needed: number;
  /** Their sample rates together, Hz. */
  rateHz: number;
  /** Sources whose centre or rate changes. */
  changes: number;
}

/** Better centres and rates for the sources (place::Advice): how they do now and with it, and each source as advised. */
export interface Advice {
  before: AdviceScore;
  after: AdviceScore;
  sources: {
    centerHz: number | null;
    rateHz: number;
    /** Its centre or rate is other than now. */
    changed: boolean;
    /** Taken alone, it can be on auto (it is, or goes back to it) rather than set to `centerHz`. */
    auto: boolean;
    /** On auto in the advice: taking all of it, it is set to auto. */
    released: boolean;
    /** Something needs it, with the advice; false: it can go. */
    needed: boolean;
  }[];
}

/** What each system was heard on, by short name: each frequency and its calls (out of band too), to weigh advice by. */
export type Heard = Record<string, { hz: number; weight: number }[]>;

/**
 * Better centres and rates for `c`'s sources than they have, or null
 * (Config::advice): `found` is what each source's radio said it is (sourceCaps), `heard` what each
 * system was heard on.
 */
export function sourceAdvice(c: Config, found: (RadioCaps | undefined)[], heard: Heard = {}): Advice | null {
  return JSON.parse(rules().configAdvice(JSON.stringify(c), JSON.stringify(found.map((f) => f ?? null)), JSON.stringify(heard)));
}

/** What a radio said it is (its `rates` or `rateRange`, as the rules read them); undefined: it hasn't said. */
type Found = RadioCaps | undefined;

/** The rates a source of kind `kind` may run at (rates::offered): its radio's (`found`), else its kind's, the usual first. */
export function sourceRates(kind: string, found?: Found): number[] {
  return Array.from(rules().sourceRates(kind, JSON.stringify(found ?? null)));
}

/** The inputs a source of kind `kind` picks from, by number (a HydraSDR's); none for the others. */
export function sourceInputs(kind: string): string[] {
  return rules().sourceInputs(kind);
}

/** Whether the radio runs at `hz`, as it said when opened (true when it didn't say). */
export function rateOk(hz: number, found: Found): boolean {
  return rules().rateOk(hz, JSON.stringify(found ?? null));
}

/** `hz` if the radio runs at it (or didn't say), else the nearest it does: its first rate, or the end of its range. */
export function rateFor(hz: number, found: Found): number {
  return rules().rateFor(hz, JSON.stringify(found ?? null));
}

/**
 * A config as the recorder reads it: every setting it lacks at its default,
 * an older one upgraded (trunk_app::migrate); `notes` say what that changed.
 * A config the recorder couldn't read gives the defaults, and why.
 */
export function readConfig(raw: unknown): { config: Config; notes: string[]; error?: string } {
  const r = JSON.parse(rules().configNormalize(JSON.stringify(raw ?? {}))) as { config?: Config; notes?: string[]; error?: string };
  if (r.config) return { config: r.config, notes: r.notes ?? [] };
  return { ...readConfig({}), error: r.error };
}

/** The recorder's defaults. */
export function defaultConfig(): Config {
  return readConfig({}).config;
}

/** A conventional channel CSV read as the recorder reads it (channels.rs). */
export function parseChannelCsv(text: string): { channels: Channel[]; notes: string[]; error?: string } {
  const r = JSON.parse(rules().channelsParse(text)) as { channels?: Channel[]; notes?: string[]; error?: string };
  return { channels: r.channels ?? [], notes: r.notes ?? [], ...(r.error ? { error: r.error } : {}) };
}

/** The channels as CSV, which parseChannelCsv and the recorder read back unchanged. */
export function channelsToCsv(channels: Channel[]): string {
  return rules().channelsWrite(JSON.stringify(channels));
}

/** What's wrong with a signal (a system's `signals` entry), or null (SignalDef::problem: Start says the same). */
export function signalProblem(d: SignalDef): string | null {
  return rules().signalProblem(JSON.stringify(d)) ?? null;
}

/** What the recorder counts as signal `d`: how near its tones have to be, and the other paging codes that takes in. */
export function signalNote(d: SignalDef): string {
  return rules().signalNote(JSON.stringify(d));
}

/** Signal `d` in words, as the recorder logs a pattern heard ("two-tone 313 → 1642 Hz", "KNOX 0123"); `kind: false`: less its kind ("313 → 1642 Hz"), where that's said already. */
export function signalText(d: Partial<SignalDef>, kind = true): string {
  return rules().signalText(JSON.stringify(d), kind);
}

/** A signal's id made from what people call it ("Norwalk EMS page" → NORWALK_EMS_PAGE). */
export function signalId(text: string): string {
  return rules().signalId(text);
}

/** One step of a tone pattern: these frequencies together (none: silence), for `s` seconds. */
export type Step = { hz: number[]; s: number };

/** What a tone pattern (as the call JSON's `tone_patterns` and the tones log have it) sounds like, step by step. */
export function toneSteps(p: { pattern: TonePatternKind; tones: number[]; lengths: number[]; digits?: string; knox?: boolean; cycles?: number }): Step[] {
  return JSON.parse(rules().toneSteps(JSON.stringify(p)));
}

/** What a row of a conventional mode can say: the recorder's ConvMode (convModes). */
export interface ModeFacts {
  mode: Channel["mode"];
  /** In a message ("AM channels carry no tone or code"). */
  name: string;
  /** What tells its rows on a frequency apart ("tone", "NAC or talkgroup"); none: one row, no code. */
  codeName: string | null;
  takesCode: boolean;
  /** Every transmission names its talkgroup, which a row can match (and AutoTune use): the digital modes. */
  matchesTalkgroup: boolean;
  /** A call's talkgroup may be the air's: the digital modes, and auto when it settles on one. */
  airNamesTalkgroup: boolean;
  /** FM or AM and nothing else. */
  analog: boolean;
  /** Has an analog receiver, whose bandwidth and Demodulation settings it takes: analog, and auto. */
  analogReceiver: boolean;
  /** Has an FM receiver (tones, de-emphasis). */
  hasFm: boolean;
  /** A row can pick a slot: DMR. */
  slotted: boolean;
}

/** Every conventional mode, in the order Setup lists them (modes.ts adds how each is shown). */
/** Where a source's samples can be lost (its status's `lost`): what each is called and most likely points at, as the log says it (lossKinds). */
export interface LossKindInfo {
  kind: LossKind;
  label: string;
  cause: string;
}

let kinds: LossKindInfo[] | null = null;
/** The kinds of loss, in the order the recorder lists them. */
export function lossKinds(): LossKindInfo[] {
  return (kinds ??= JSON.parse(rules().lossKinds()) as LossKindInfo[]);
}

export function convModes(): ModeFacts[] {
  return JSON.parse(rules().convModes()) as ModeFacts[];
}

/** A row's code, and the slot and talkgroup it records (absent: any). */
export interface AccessParts {
  code: string;
  slot?: number;
  matchTalkgroup?: number;
}

/**
 * A row's Code column for its mode, as the recorder reads it (Access::parse): FM's tone or DCS code,
 * P25's NAC and talkgroup, DMR's colour code, slot and talkgroup, NXDN's RAN and group; or why not.
 */
export function parseAccess(mode: Channel["mode"], text: string): AccessParts | { error: string } {
  return JSON.parse(rules().accessParse(mode, text)) as AccessParts | { error: string };
}

/** Whether two rows of `mode` record the same transmissions (a DCS code and its alias too): Access::same. */
export function sameAccess(mode: Channel["mode"], a: AccessParts, b: AccessParts): boolean {
  return rules().accessSame(mode, JSON.stringify(a), JSON.stringify(b));
}

/** A tone as shown, and what FRS/GMRS radios call it there (privacy code 1–38 on every brand; 39–121 Motorola's). */
export interface ToneLabel {
  text: string;
  privacy: { code: number; motorola: boolean } | null;
}

/**
 * A CTCSS tone or DCS code, written any way a channel's Code may be, as it's shown ("151.4 Hz",
 * "D023N"), and on FRS/GMRS frequency `freqHz` its privacy code: Tone::label, Tone::privacy_code.
 * As written when it isn't one.
 */
export function toneLabel(code: string, freqHz = 0): ToneLabel {
  const t = JSON.parse(rules().toneLabel(code, freqHz)) as { text: string; privacy?: ToneLabel["privacy"] };
  return { text: t.text, privacy: t.privacy ?? null };
}

/** Why `path` can't be a folder the recorder writes to (it must be a full path, or ~/…), or null: config::folder_problem. */
export function folderProblem(path: string): string | null {
  return rules().folderProblem(path) ?? null;
}

/**
 * What each channel files a call under when neither it nor the air names a talkgroup: by its place among the rows
 * sharing its channel — the frequency in kHz, then that with a digit (154325, 1543251 …). config::default_talkgroups.
 */
export function defaultTalkgroups(channels: Channel[]): number[] {
  return JSON.parse(rules().defaultTalkgroups(JSON.stringify(channels))) as number[];
}

/** Whether two conventional rows are one channel: on one frequency, or a stream's same side on the same sources (Channel::shares). Rows that are share its mode, bandwidth and sources. */
export function sameChannel(a: Channel, b: Channel): boolean {
  return rules().channelsShare(JSON.stringify(a), JSON.stringify(b));
}

/** A talkgroup's mode from RadioReference's letter and its encryption (0 none, 1 some, 2 all): "T" all encrypted is "TE"; null: not a mode. talkgroups::radioreference_mode. */
export function radioReferenceMode(letter: string, enc: 0 | 1 | 2): string | null {
  return rules().radioReferenceMode(letter, enc) ?? null;
}

/** A frequency as written (a field, a list, an imported config): Hz, from MHz under 10 000, else as given; undefined when not above 0. channels::hz_of. */
export function hzOf(v: number): number | undefined {
  return rules().hzOf(v) ?? undefined;
}

/** The channel a carrier heard at `hz` is on, whole Hz: its band's raster (found::channel_hz). */
export function channelHz(hz: number): number {
  return rules().channelHz(hz);
}

/** A frequency's key in FccLicenses (config::fcc_key): a license's, not the channel a signal is on (channelHz). */
export function fccKey(hz: number): string {
  return rules().fccKey(hz);
}

/** What to look licenses up for (licenses::of_signals): the monitored system's `controls` first, then the signals found, identified ones first, strongest first (not the weak unknown ones). */
export function licenseSignals(controls: number[], found: FoundSignal[]): LicenseSignal[] {
  return JSON.parse(rules().licenseSignals(Float64Array.from(controls), JSON.stringify(found))) as LicenseSignal[];
}

let monitored: SurveyKind[] | undefined;

/** Whether the survey can listen to a signal, to learn its system (Kind::monitored). */
export function canListen(x: SignalReading): boolean {
  return (monitored ??= JSON.parse(rules().monitoredKinds()) as SurveyKind[]).includes(x.kind);
}

let signalKinds: Record<SurveyKind, [SystemKind | "conventional", boolean] | null> | undefined;

/** The kind of system a signal of kind `x` is of, and whether it's a site's control channel; null: not known (Kind::system). */
export function signalSystem(x: SurveyKind): { control: true; type: SystemKind } | { control: false } | null {
  const of = (signalKinds ??= JSON.parse(rules().signalSystems()) as NonNullable<typeof signalKinds>)[x];
  return of && (of[1] ? { control: true, type: of[0] as SystemKind } : { control: false });
}

/** Ranges of frequencies as typed ("420-450, 851000000-852000000"), commas between, each end read as hzOf reads it: the ranges (in order, each once), and the parts that aren't one. channels::ranges_of. */
export function rangesOf(text: string): { ranges: HzRange[]; bad: string[] } {
  return JSON.parse(rules().rangesOf(text)) as { ranges: HzRange[]; bad: string[] };
}

/** Whether a source of kind `from` may name what is `named` already, `was` saying by whom: only what has no name, or its own; never what the user typed. names::may_name. */
export function mayName(named: boolean, was: Origin | undefined, from: OriginKind): boolean {
  return rules().mayName(named, was ? JSON.stringify(was) : "", from);
}

/** A site's name from somewhere else as the config keeps one: on one line, without what a folder name can't hold. config::clean_site_name. */
export function cleanSiteName(name: string): string {
  return rules().cleanSiteName(name);
}

/** `want`, cleaned, as a name for a new site of `sys` (in `c`, or not yet) that Start takes: with `sep` and a number when another site of it, or another system, has it. "": nothing was left of it. Config::free_site_name. */
export function freeSiteName(c: Config, sys: System, want: string, sep: " " | "-" = " "): string {
  const names = (x: { shortName: string }[]) => x.map(({ shortName }) => ({ shortName }));
  const own = { shortName: sys.shortName, sites: sys.sites.map((x) => ({ name: x.name ?? "" })) };
  return rules().configFreeSiteName(JSON.stringify({ systems: names(c.systems), conventional: names(c.conventional) }), JSON.stringify(own), want, sep);
}

/** Whether `a` and `b` may be one site, for two known to be of one system: the same site number, and nothing of its address or NAC that both state and disagree on. Identity::same_site. */
export function siteAgrees(a: SiteIdentity, b: SiteIdentity): boolean {
  // (Asked of every neighbour and row as a page is drawn: most differ here.)
  return a.site != null && a.site === b.site && rules().siteAgrees(JSON.stringify(a), JSON.stringify(b));
}

/** A site as somewhere else lists it: the control channels it marks (none, where it marks none), and its other frequencies. */
export interface ListedSite {
  directoryId?: string;
  expect: SiteIdentity;
  controlChannelsHz: number[];
  unmarkedHz: number[];
}

/** Which of `sys`'s sites, by place, each of `listed` (a list of that system's sites) is; null: one it doesn't have. `heard`: what its running sites say of themselves, by site id. sites::sites_listed. */
export function sitesListed(sys: System, heard: [number, SiteIdentity][], listed: ListedSite[]): (number | null)[] {
  return JSON.parse(rules().sitesListed(JSON.stringify(sitesOf(sys)), JSON.stringify(heard), JSON.stringify(listed))) as (number | null)[];
}

/** `sys` as the rules that tell its sites apart read it: what each is and is on. */
const sitesOf = (sys: System) => ({
  type: sys.type,
  sites: sys.sites.map(({ id, directoryId, expect, controlChannelsHz, voiceChannelsHz, dmrChannelsHz, nxdnChannelsHz, lcnTableHz }) => ({ id, directoryId, expect, controlChannelsHz, voiceChannelsHz, dmrChannelsHz, nxdnChannelsHz, lcnTableHz })),
});

/** Where a site of kind `type` heard on the air (what it says of itself, its control channels) belongs in `c`: its system and, if it's there, its site, by place; null: a system `c` doesn't have. `heard` as sitesListed's. sites::home_of. */
export function homeOf(c: Config, heard: [number, SiteIdentity][], type: SystemKind, expect: SiteIdentity, controlChannelsHz: number[]): { system: number; site: number | null } | null {
  const site: ListedSite = { directoryId: "", expect, controlChannelsHz, unmarkedHz: [] };
  const at = JSON.parse(rules().homeOf(JSON.stringify(c.systems.map(sitesOf)), JSON.stringify(heard), type, JSON.stringify(site))) as [number, number | null] | null;
  return at && { system: at[0], site: at[1] };
}

/** What a system needs filled in, that the air doesn't tell, before it can be recorded, or null. Site::lacks. */
export function systemLacks(sys: System): string | null {
  return rules().systemLacks(JSON.stringify(sys)) ?? null;
}

/** SmartNet's fixed band plan (as `bandplan` names it) for a site on these control channels, rebanded or a splinter one; undefined: its band's plans are each system's own. smartnet::plan::fixed_plan. */
export function smartnetFixedPlan(controlChannelsHz: number[], rebanded: boolean, splinter: boolean): string | undefined {
  return rules().smartnetFixedPlan(Float64Array.from(controlChannelsHz), rebanded, splinter) ?? undefined;
}

/** Give every system (trunked or conventional) without an id one, as the recorder does when it's saved. Changes `c`. Config::assign_system_ids. */
export function numberSystems(c: Config): void {
  const numbered = (x: (System | Conventional)[]) => x.map(({ id, shortName }) => ({ id: id ?? 0, shortName }));
  const got = rules().configSystemIds(JSON.stringify({ systems: numbered(c.systems), conventional: numbered(c.conventional), nextSystemId: c.nextSystemId ?? 0 }));
  if (!got) return;
  const ids = JSON.parse(got) as { systems: number[]; conventional: number[]; next: number };
  c.systems.forEach((x, i) => (x.id = ids.systems[i]));
  c.conventional.forEach((x, i) => (x.id = ids.conventional[i]));
  c.nextSystemId = ids.next;
}
