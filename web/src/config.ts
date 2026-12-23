// Config helpers for the setup form (the recorder validates again).

import { ago, formatMhz } from "./fmt.ts";
import type { Channel, Config, Conventional, DirectoryLink, Drivers, RadioReferenceLink, FccLicense, FccLicenses, FoundRadio, LogSettings, RadioCaps, RecordingOverride, Site, SiteIdentity, Source, SourceStatus, System, SystemStatus, Talkgroup, UnitName, UnitNames, Origin } from "./protocol.ts";
import { readTalkgroupFile, splitCsvLine } from "./talkgroups.ts";
import { SYSTEM_KINDS, type SystemKind } from "./systemKinds.gen.ts";
import { SOURCE_INFO, type SourceType } from "./sourceKinds.gen.ts";

export { SYSTEM_KINDS };

/** Holds when `A` and `B` are the same type. */
type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;
/** The config's kinds of system are the recorder's table's (systemKinds.gen.ts). */
const sameKinds: Same<System["type"], SystemKind> = true;
void sameKinds;
/** The config's kinds of source are the recorder's table's (sourceKinds.gen.ts). */
const sameSourceKinds: Same<Source["type"], SourceType> = true;
void sameSourceKinds;

/** What a kind of system is called ("SmartNet"; P25 when none is said). */
export const kindLabel = (type: System["type"] | undefined) => SYSTEM_KINDS[type ?? "p25"].label;
import { readUnitNamesFile } from "./units.ts";
import { fromNow } from "./origins.ts";
import { hostOf } from "./pluginSettings.ts";
import { defaultConfig, defaultTalkgroups, folderProblem, parseChannelCsv, radioPicks, rateFor, readConfig, receivers, freeSourceId, sourceNames, usableHalfWidth, hzOf, type RadioPick } from "./rules.ts";

// The recorder's rules, as it applies them (rules.ts):
export { receivers, sourceInputs, sourceNames, bandplanProblem, channelsToCsv, defaultConfig, defaultTalkgroups, DEFAULT_GUARD_HZ, nameProblem, parseChannelCsv, placeSources, rateFor, rateOk, readConfig, resolvedCenters, sourceAdvice, sourceRates, startProblem, usableHalfWidth } from "./rules.ts";
export type { Advice, AdviceScore, Heard, RadioPick, Unpickable } from "./rules.ts";

/** A new RTL-SDR's gain, dB (higher overloads its front end near strong transmitters). */
export const RTL_DEFAULT_GAIN_DB = 25.4;


/** A fresh config (the web build; the desktop app gets its own from the recorder). */
/** The log's defaults (the recorder's LogSettings). */
export function defaultLog(): LogSettings {
  return defaultConfig().log!;
}


export function newDongle(): Source {
  return { type: "rtlsdr", serial: "", centerHz: 0, rateHz: 2_400_000, gainDb: RTL_DEFAULT_GAIN_DB, agc: false, biasTee: false, ppm: 0, bufLen: 0, buffers: 0 };
}
export function newUsrp(): Source {
  return { type: "usrp", args: "", centerHz: 0, rateHz: 8_000_000, gainDb: 40, agc: false, antenna: "", ppm: 0 };
}
export function newAirspy(): Source {
  return { type: "airspy", serial: "", centerHz: 0, rateHz: 6_000_000, gainMode: "linearity", gainStep: 14, lnaStep: 10, mixerStep: 10, vgaStep: 10, agc: false, biasTee: false, packing: true, ppm: 0 };
}
export function newHydrasdr(): Source {
  return { type: "hydrasdr", serial: "", centerHz: 0, rateHz: 5_000_000, gainMode: "linearity", gainStep: 14, lnaStep: 10, mixerStep: 10, vgaStep: 10, agc: false, biasTee: false, packing: true, rfPort: 0, ppm: 0 };
}
/** A source whose gain is set as an Airspy's ([`AirspyGains`]): its linearity and sensitivity tables, or its three stages (an Airspy, a HydraSDR). */
export const airspyGains = (x: Source): x is Extract<Source, { type: "airspy" | "hydrasdr" }> => x.type === "airspy" || x.type === "hydrasdr";
/** The kinds whose radio is picked by serial from those its driver found. */
export type SerialKind = "airspy" | "hydrasdr" | "bladerf" | "hackrf";
/** A source whose radio is picked by serial from those its driver found (an Airspy, a HydraSDR, a bladeRF, a HackRF). */
export const pickedBySerial = (x: Source): x is Extract<Source, { type: SerialKind }> => airspyGains(x) || x.type === "bladerf" || x.type === "hackrf";
export function newBladerf(): Source {
  return { type: "bladerf", serial: "", centerHz: 0, rateHz: 10_000_000, bandwidthHz: 0, gainDb: 30, agc: false, biasTee: false, ppm: 0 };
}
export function newHackrf(): Source {
  return { type: "hackrf", serial: "", centerHz: 0, rateHz: 8_000_000, lnaDb: 16, vgaDb: 20, amp: false, biasTee: false, ppm: 0 };
}
export function newSpyserver(): Source {
  return { type: "spyserver", address: "", centerHz: 0, rateHz: 2_500_000, iqFormat: "cu8", gain: 14, ppm: 0 };
}
/** The address of the radio on the network a source is (an RTL-SDR's `rtl_tcp` server, a SpyServer), trimmed; undefined: it isn't one. */
export function networkAddress(x: Source): string | undefined {
  const a = x.type === "spyserver" ? x.address : x.type === "rtlsdr" ? x.address ?? "" : "";
  return x.type === "spyserver" || a.trim() ? a.trim() : undefined;
}
/** A radio on the network (an RTL-SDR behind `rtl_tcp`, a SpyServer): reached by TCP from the desktop app, not the browser. */
export const onNetwork = (x: Source): boolean => networkAddress(x) !== undefined;
export function newSoapy(): Source {
  return { type: "soapy", args: "", centerHz: 0, rateHz: 8_000_000, agc: true, gainDb: null, gains: {}, antenna: "", settings: "", ppm: 0 };
}
export function newFile(): Source {
  return { type: "file", path: "", centerHz: 0, rateHz: 2_400_000, realtime: true, format: "cu8", ppm: 0 };
}

/** An internet stream (its rate is its audio's: the recorder's 8 kHz). */
export function newStream(url = ""): Source {
  return { type: "stream", url, centerHz: 0, rateHz: 8000, ppm: 0 };
}

export type Os = "windows" | "macos" | "linux";

/** A driver library a kind of radio needs (desktop app), and how to install it. */
export interface Driver {
  /** "libbladeRF 2.x", "UHD". */
  name: string;
  /** Install commands, and what to do on Windows. */
  macos: string;
  linux: string;
  windows: string;
  /** A step after installing ("run uhd_images_downloader"). */
  then?: string;
}

/**
 * What a kind of source is, as the recorder's table says it (SourceInfo, sourceKinds.gen.ts), in the
 * interface's terms.
 */
export interface SourceInfo {
  label: string;
  /** The field that names its device ("" = the first found); none: a capture file, a stream. */
  device: "serial" | "args" | "address" | undefined;
  /** Its radios' ids are hex: compared as numbers (`idForm`). */
  hexId: boolean;
  /** A radio may be named by the start of its id (a bladeRF's serial). */
  idPrefix: boolean;
  /** Sample rates offered, the usual first; `freeRate`: any other can be typed too. */
  rates: readonly number[];
  freeRate: boolean;
  /** The highest rate it runs at dependably (an RTL-SDR's 2.4 MSPS). */
  steadyMax: number | undefined;
  /** A radio (a driver's, or a server's), not a capture file or a stream: it has a gain, a crystal error and a radio to release. */
  radio: boolean;
  /** The port its server listens on unless given one (`rtl_tcp`'s for an RTL-SDR, a SpyServer's). */
  port: number | undefined;
  /** It's a radio on the network, reached by TCP from the desktop app: nothing to install, and not in the browser. */
  network: boolean;
  /** A driver of its own, built in: nothing to install (desktop app only). */
  native: boolean;
  /** The library it needs, loaded at run time (desktop app only): see `driver`. */
  library: boolean;
  /** The name SoapySDR lists it under, when this source drives it natively. */
  soapyDriver: string | undefined;
  /** Its AGC switches on or off while recording too (else only with AGC off is the gain live). */
  liveAgc: boolean;
  /** It powers an LNA through the antenna cable when `biasTee` is on (switched as the radio opens). */
  biasT: boolean;
  /** Its ppm is set in whole numbers. */
  wholePpm: boolean;
  /** A radio may be named by its place among those of its kind plugged in (an RTL-SDR's `deviceIndex`). */
  byPlace: boolean;
  /** It gives audio, demodulated already (a stream, fetched by the desktop app): no band, gain or crystal; its rows have no frequency. */
  audio: boolean;
}

/** What the page says of a kind beyond the recorder's table: a new source of it, its hints, and where to get its driver. */
interface SourceCopy {
  /** A new source of this kind. */
  fresh: () => Source;
  rateHint?: string;
  /** The bias-T switch's hint. */
  biasTHint?: string;
  /** The radios it covers, when its name doesn't say ("HackRF, SDRplay…"). */
  covers?: string;
  /** The library it needs and how to install it (its kind is `library`). */
  driver?: Driver;
}

/**
 * What the interface knows of each kind of source — Setup's card, the setup
 * guide, the survey, the import. Adding a radio starts in the recorder's table
 * (SourceKind::info), then here (its copy) and in protocol.ts.
 */
export interface SourceKind extends SourceInfo, SourceCopy {}

/** The recorder's table of source kinds, as the interface types it (the config's kinds are its). */
const SOURCE_INFO_BY_TYPE: Record<Source["type"], SourceInfo> = SOURCE_INFO;

const SOURCE_COPY: Record<Source["type"], SourceCopy> = {
  rtlsdr: { fresh: newDongle, rateHint: "2.4 or less is dependable", biasTHint: "Powers an LNA on the antenna cable (an RTL-SDR Blog V3 or V4)" },
  usrp: { fresh: newUsrp, rateHint: "Wider costs more CPU", driver: { name: "UHD", macos: "brew install uhd", linux: "sudo apt install libuhd-dev uhd-host", windows: "Ettus's UHD installer", then: "run uhd_images_downloader" } },
  airspy: { fresh: newAirspy, rateHint: "R2: 10 or 2.5; Mini: 6 or 3", biasTHint: "Powers an LNA on the antenna cable" },
  hydrasdr: { fresh: newHydrasdr, rateHint: "RFOne: 10, 5 or 2.5", biasTHint: "Powers an LNA via the ANT port (4.5 V, up to 300 mA)" },
  bladerf: {
    fresh: newBladerf,
    rateHint: "0.52–61.44 MSPS, 6.25–122.88 oversampling (original bladeRF: to 40)",
    driver: { name: "libbladeRF 2.x", macos: "brew install libbladerf", linux: "sudo apt install libbladerf2 bladerf-fpga-hostedxa4", windows: "Nuand's bladeRF installer" },
    biasTHint: "Powers an LNA via the antenna cable (bladeRF 2.0)",
  },
  hackrf: { fresh: newHackrf, rateHint: "1–20 MSPS", biasTHint: "Powers an LNA via the antenna port (up to 50 mA)" },
  spyserver: { fresh: newSpyserver, rateHint: "One the server offers: its top rate halved (R2: 2.5, 1.25…)" },
  soapy: {
    fresh: newSoapy,
    rateHint: "One the device supports",
    driver: { name: "SoapySDR and your radio's module", macos: "brew install soapysdr soapyhackrf", linux: "sudo apt install soapysdr0.8-module-all", windows: "PothosSDR or radioconda" },
    covers: "SDRplay, LimeSDR, PlutoSDR…",
  },
  file: { fresh: newFile },
  stream: { fresh: newStream },
};

export const SOURCE_KINDS = Object.fromEntries((Object.keys(SOURCE_INFO_BY_TYPE) as Source["type"][]).map((k) => [k, { ...SOURCE_INFO_BY_TYPE[k], ...SOURCE_COPY[k] }])) as Record<Source["type"], SourceKind>;

/** The kinds of source with a driver (installed, or built in) and so the desktop app: the recorder reports each's state in `radios`' `drivers`. */
export type DriverKind = keyof Drivers;
/** A kind of source whose radios a driver of the desktop app opens: a library loaded at run time, or one of its own. */
export const kindNeedsDriver = (k: Source["type"]): k is DriverKind => !SOURCE_KINDS[k].network && (SOURCE_KINDS[k].library || SOURCE_KINDS[k].native);
export const DRIVER_KINDS = (Object.keys(SOURCE_KINDS) as Source["type"][]).filter(kindNeedsDriver);
/** A source that needs a driver, and so the desktop app. */
export const needsDriver = (x: Source): x is Extract<Source, { type: DriverKind }> => kindNeedsDriver(x.type);
/** A kind only the desktop app has: a driver's, or a radio on the network's. */
export const kindDesktopOnly = (k: Source["type"]): boolean => kindNeedsDriver(k) || !!SOURCE_KINDS[k].network || !!SOURCE_KINDS[k].audio;
/** A source only the desktop app opens: a driver's radio, or one on the network (the browser can't open a socket). */
export const desktopOnly = (x: Source): boolean => needsDriver(x) || onNetwork(x) || !!SOURCE_KINDS[x.type].audio;
/** Why the browser can't open source `x` ("SpyServer needs the desktop app."), or null when it can. */
export const desktopOnlyWhy = (x: Source): string | null => (!desktopOnly(x) ? null : `${onNetwork(x) && x.type === "rtlsdr" ? "An RTL-SDR on the network" : SOURCE_KINDS[x.type].label} needs the desktop app.`);
/** A source with a bias-T the recorder switches. */
export const hasBiasT = (x: Source): x is Extract<Source, { biasTee: boolean }> => SOURCE_KINDS[x.type].biasT;

/** The device a source names, as a key to compare and show, never read back ("" = the first found, or a file; "#2": an RTL-SDR by its index). */
export function deviceId(x: Source): string {
  const net = networkAddress(x);
  if (net !== undefined) return net;
  if (x.type === "rtlsdr" && x.deviceIndex != null) return `#${x.deviceIndex}`;
  const f = SOURCE_KINDS[x.type].device;
  return f ? ((x as Record<string, unknown>)[f] as string) : "";
}

/**
 * Set a USB RTL-SDR source to found dongle `d` as its pick says to name it (Config::radio_picks: by its index, `at`,
 * else by its serial), or with none to First available.
 */
export function nameDongle(x: Source, d?: FoundRadio, pick?: RadioPick): void {
  if (x.type !== "rtlsdr") return;
  x.serial = d && pick?.at == null ? d.id : "";
  if (d && pick?.at != null) x.deviceIndex = pick.at;
  else delete x.deviceIndex;
}

/** A device's key ("airspy:…"): two sources with one aren't both used. */
export const deviceKey = (type: Source["type"], id: string) => `${type}:${id}`;
export const sourceKey = (x: Source) => deviceKey(x.type, deviceId(x));

/** A new source of `type` for device `id` (`caps`: what the radio said it is — it starts at a rate the radio runs at). */
export function sourceFor(type: Source["type"], id: string, caps?: RadioCaps): Source {
  const k = SOURCE_KINDS[type];
  const s = (k.device ? { ...k.fresh(), [k.device]: id } : k.fresh()) as Source;
  s.rateHz = rateFor(s.rateHz, caps);
  return s;
}

/** The radios of kind `kind` its driver found (not those on the network), in its order: an RTL-SDR's place among them is its index. */
export function radiosOf(found: FoundRadio[], kind: Source["type"]): FoundRadio[] {
  return found.filter((f) => f.kind === kind && f.by !== "address");
}

/**
 * The radio a source names, as found: its driver's ("" = the first found; an RTL-SDR by its index), or the one on the
 * network at its address; undefined when it isn't found (not plugged in, not searched for, a capture file).
 */
export function foundRadio(found: FoundRadio[], x: Source): FoundRadio | undefined {
  const net = networkAddress(x);
  if (net !== undefined) return found.find((f) => f.by === "address" && f.kind === x.type && f.id === net);
  const mine = radiosOf(found, x.type);
  if (x.type === "rtlsdr" && x.deviceIndex != null) return mine[x.deviceIndex];
  if (!SOURCE_KINDS[x.type].device) return undefined;
  const id = idForm(x.type, deviceId(x));
  if (!id) return mine[0];
  const prefix = SOURCE_KINDS[x.type].idPrefix;
  return mine.find((d) => {
    const found = idForm(x.type, d.id);
    return found === id || (prefix && (found.startsWith(id) || id.startsWith(found)));
  });
}

/**
 * An id as radios of kind `kind` are compared, as the recorder compares them (`SourceInfo::id_form`): a hex id is
 * a number, so a leading `0x`, its case and its leading zeros don't tell two apart; any other id is itself. The
 * recorder's naming cases (`radioNaming.gen.ts`) hold `foundRadio` to its rule.
 */
export function idForm(kind: Source["type"], id: string): string {
  const t = id.trim();
  if (!SOURCE_KINDS[kind].hexId) return t;
  const hex = t.replace(/^0x/i, "").toLowerCase();
  return hex.replace(/^0+/, "") || (hex ? "0" : "");
}

/** What the radio a source names said it is (the rates it runs at, for the source's): an oversampling bladeRF's rates are its oversampling ones. */
export function sourceCaps(found: FoundRadio[], x: Source): RadioCaps | undefined {
  const caps = foundRadio(found, x)?.caps;
  return x.type === "bladerf" && x.oversample && caps?.oversampleRange ? { ...caps, rateRange: caps.oversampleRange } : caps;
}

/**
 * Whether a found radio is in use, in a few words: open in a source of this recorder's (`openBy`: so while it is), or
 * something else had it when the recorder last tried to open it (`taken`: a past observation, said with its age, which
 * may no longer hold); null when neither. Said, never a reason not to pick it.
 */
export function radioInUse(c: Config | null | undefined, f: FoundRadio | undefined, now = Date.now() / 1000): string | null {
  if (f?.openBy != null) {
    const i = c ? sourceIndex(c, f.openBy) : -1;
    return `open in ${c && i >= 0 ? sourceTitle(c, i) : "this recorder"}`;
  }
  return f?.taken ? `in use by another program, as of ${ago(f.taken.at, now)}` : null;
}

/** The highest rate a radio said it runs at (a SpyServer's), Hz; undefined when it listed none. */
export function highestRate(caps: RadioCaps | undefined): number | undefined {
  return caps?.rates?.length ? Math.max(...caps.rates) : undefined;
}

/** What the radio runs at, MSPS ("10 or 2.5", "0.521–61.44"; to the kHz, as the recorder says it), when it said; null when not. */
export function ratesText(caps: RadioCaps | undefined): string | null {
  const m = (hz: number) => Math.round(hz / 1e3) / 1e3;
  if (caps?.rates?.length) return caps.rates.map(m).join(" or ");
  if (caps?.rateRange) return `${m(caps.rateRange[0])}–${m(caps.rateRange[1])}`;
  return null;
}

/** "Airspy R2", "bladeRF 2.0": the kind with the model the radio said, if it did. */
export function radioName(type: Source["type"], caps: RadioCaps | undefined): string {
  const kind = SOURCE_KINDS[type].label;
  const model = caps?.model;
  return !model ? kind : model.toLowerCase().startsWith(kind.toLowerCase()) ? model : `${kind} ${model}`;
}

export interface Detected {
  key: string;
  kind: Source["type"];
  name: string;
  detail: string;
  source: Source;
  /** Why it can't be a source's: it can't be told apart from one before it (Config::radio_picks); null when it can. */
  cant: string | null;
  /** Whether it's in use (radioInUse): said, not a reason it can't be picked. */
  inUse: string | null;
  /** Its place among the radios found (its pick's, in pickable). */
  at: number;
}

/**
 * The radios found, as source `i` (null: a new one, or one to scan with) may be set to them
 * (Config::radio_picks, through radioPicks): `of(kind)` a kind's its driver found, in its order; `at(n)`
 * the `n`th found's; `own`: the one source `i` opens (none plugged in, or its driver picks).
 */
export function pickable(c: Config, i: number | null, found: FoundRadio[]): { of: (kind: Source["type"]) => RadioPick[]; at: (n: number) => RadioPick; freeSerial?: string; own?: FoundRadio } {
  const picks = radioPicks(c, i, found);
  return { of: (kind) => picks.radios.filter((_, n) => found[n].kind === kind && found[n].by !== "address"), at: (n) => picks.radios[n] ?? {}, freeSerial: picks.freeSerial, own: picks.own == null ? undefined : found[picks.own] };
}

/**
 * Every radio a driver found (not those on the network), as a source each; `picks` (pickable's): a dongle that can't
 * be told apart by its serial is named by its index. `c`: the config, for which source has one open.
 */
export function detectRadios(found: FoundRadio[], c: Config | null, picks?: ReturnType<typeof pickable>): Detected[] {
  // SoapySDR also lists radios with a driver of their own here; those are shown once, natively.
  const native = new Set(found.map((f) => (f.kind === "soapy" ? undefined : SOURCE_KINDS[f.kind].soapyDriver)));
  return found.flatMap((f, at): Detected[] => {
    if (f.by === "address") return [];
    const pick = picks?.at(at);
    const u = pick?.unpickable;
    const cant = u && u.why !== "source" && u.twin != null ? `can't be told apart from another: ${u.why === "noSerial" ? "no serial" : "the same serial"}` : null;
    const inUse = radioInUse(c, f);
    if (f.kind === "rtlsdr") {
      const source = newDongle();
      nameDongle(source, f, pick);
      const detail = pick?.at != null ? `Index ${pick.at} · ${f.label}${f.id ? ", its serial another's" : ""}` : f.label;
      return [{ key: sourceKey(source), kind: "rtlsdr", name: SOURCE_KINDS.rtlsdr.label, detail, source, cant, inUse, at }];
    }
    if (f.kind === "soapy") return f.driver && native.has(f.driver) ? [] : [{ key: deviceKey("soapy", f.id), kind: "soapy", name: f.label || f.driver || "SoapySDR", detail: `SoapySDR · ${f.driver ?? ""}`, source: sourceFor("soapy", f.id), cant, inUse, at }];
    return [{ key: deviceKey(f.kind, f.id), kind: f.kind, name: SOURCE_KINDS[f.kind].label, detail: f.label, source: sourceFor(f.kind, f.id, f.caps), cant, inUse, at }];
  });
}

/** A capture's sample format from its name (as the recorder guesses it). */
export function formatFromPath(path: string): "cu8" | "cs16" | "cf32" {
  const ext = path.split(".").pop()?.toLowerCase() ?? "";
  return ["cf32", "cfile", "fc32", "complex"].includes(ext) ? "cf32" : ["cs16", "sc16"].includes(ext) ? "cs16" : "cu8";
}

/** What source `i` is called: "Source 2", or "Source 2 (Whip)" once it has a `name` (the recorder's Source::title). */
export const sourceTitle = (c: Config, i: number): string => sourceNames(c)[i]?.title ?? "";

/** Left unused at each edge of a source's band unless it says otherwise (`guardHz`), Hz. */
/** The conventional channels being recorded: switched on, in a system that is. */
export function enabledChannels(c: Config): Channel[] {
  return (c.conventional ?? []).filter((v) => v.enabled).flatMap((v) => v.channels.filter((ch) => ch.enabled));
}

/** A conventional system with its defaults filled in. */
export function normalizeConventional(x: Partial<Conventional>): Conventional {
  const { fcc: _, ...rest } = x;
  return { shortName: "conv", enabled: true, squelchDb: 8, autoSquelch: true, ...rest, ...fccMap(x.fcc), channels: Array.isArray(x.channels) ? x.channels : [] };
}

/** A new conventional system (not yet in the config), named uniquely: conv, conv2… */
export function newConventional(c: Config, patch: Partial<Conventional> = {}): Conventional {
  return normalizeConventional({ ...patch, shortName: uniqueShortName(c, patch.shortName ?? "conv") });
}

/** Trunk Recorder's trunked DMR settings: `lcnTable` { "<lcn>": Hz } and `channels` (candidate voice frequencies), in Hz (or MHz: hzOf). */
function dmrImport(sys: Record<string, unknown>): SystemInput {
  const hz = (v: unknown) => (typeof v === "number" ? hzOf(v) : undefined);
  const out: SystemInput = { type: "dmr" };
  if (sys.lcnTable && typeof sys.lcnTable === "object") {
    const t: Record<string, number> = {};
    for (const [k, v] of Object.entries(sys.lcnTable as Record<string, unknown>)) if (hz(v)) t[k] = hz(v)!;
    if (Object.keys(t).length) out.lcnTableHz = t;
  }
  if (Array.isArray(sys.channels)) out.dmrChannelsHz = (sys.channels as unknown[]).map(hz).filter((v): v is number => v !== undefined);
  return out;
}

/**
 * The site-lock fields a system's protocol states (the recorder's
 * KindInfo::site_lock): the lock compares only these. NXDN Type-D states
 * none (its repeaters are told apart by RAN); a DMR or LTR site that never
 * states its network or site (Capacity Plus, LTR Standard) ignores them.
 */
export function siteLockFields(sys: Pick<System, "type" | "nxdnType">): (keyof SiteIdentity)[] {
  if (sys.type === "nxdn" && sys.nxdnType === "typeD") return [];
  return SYSTEM_KINDS[sys.type].siteLock.map((f) => f.key);
}

/** The fields of a site's address that say whose network it is on (P25: WACN and System ID; TETRA: MCC and network), of those a neighbour's states. */
export const networkFields = (type: SystemKind): (keyof SiteIdentity)[] => SYSTEM_KINDS[type].siteLock.map((f) => f.key as keyof SiteIdentity).filter((k) => k === "wacn" || k === "sysId" || k === "mcc" || k === "network");

/** A system's type as written: "p25" for one this version doesn't know. */
export function systemType(t: unknown): System["type"] {
  return typeof t === "string" && Object.hasOwn(SYSTEM_KINDS, t) ? (t as System["type"]) : "p25";
}

/** Frequencies a watching protocol (DMR, NXDN, EDACS, LTR) needs besides the control channels (the recorder's Site::watched_channels). */
export function watchedChannels(sys: Pick<System, "type">, x: Site): number[] {
  if (sys.type === "edacs") return Object.entries(x.lcnTableHz ?? {}).filter(([k, f]) => +k >= 1 && +k <= 25 && f > 0).map(([, f]) => f);
  if (sys.type === "ltr") return Object.entries(x.lcnTableHz ?? {}).filter(([k, f]) => +k >= 1 && +k < 2048 && f > 0).map(([, f]) => f);
  return sys.type === "dmr" ? (x.dmrChannelsHz ?? []) : sys.type === "nxdn" ? (x.nxdnChannelsHz ?? []) : [];
}

/** A site's fields in an older config's system (before sites, each system was one, its fields at the top). */
const SITE_KEYS = [
  "controlChannelsHz", "modulation", "expect", "voiceChannelsHz", "bandplan", "bandplanBaseHz", "bandplanSpacingHz", "bandplanOffset", "bandplanHighHz",
  "lcnTableHz", "dmrChannelsHz", "colorCode", "nxdnRate", "nxdnChannelsHz", "ran", "esk",
] as const satisfies readonly (keyof Site)[];

/** Every key of System this version knows (the rest are kept as they are: a newer version's, a hand edit's). */
const SYSTEM_KEYS: (keyof System)[] = [
  "shortName", "name", "fcc", "share", "shareSiteNames", "shareTalkgroups", "siteNames", "directory", "radioReference", "type", "nxdnType", "defaultMode", "enabled", "recording", "unitNames", "keys", "plugins", "pluginDelays", "signals", "sites",
];

/** Every key of Site this version knows. */
export const SITE_FIELDS: readonly string[] = ["name", "directoryId", "radioReferenceName", "enabled", ...SITE_KEYS];

/** A frequency's key in FccLicenses: Hz on the 6.25 kHz raster. */
export const fccKey = (hz: number) => String(Math.round(hz / 6250) * 6250);

/** FCC licenses as the config keeps them: keys on the raster, call signs upper case, empty ones and names left out; absent when there are none. */
function fccMap(x: unknown): { fcc?: FccLicenses } {
  const out: FccLicenses = {};
  for (const [k, v] of Object.entries(plain<Record<string, unknown>>(x) ?? {})) {
    const e = plain<Partial<FccLicense>>(v);
    const callSign = typeof e?.callSign === "string" ? e.callSign.trim().toUpperCase() : "";
    const hz = Number(k);
    if (!callSign || !(hz > 0)) continue;
    const name = typeof e?.name === "string" ? e.name.trim() : "";
    const from = e?.from === "air" || e?.from === "lookup" ? e.from : undefined;
    out[fccKey(hz)] = { callSign, ...(name ? { name } : {}), ...(from ? { from } : {}) };
  }
  return Object.keys(out).length ? { fcc: out } : {};
}

/** Whether some licenses have a call sign: for now, a system is shared only once it has one (Identify, the air, or typed). */
export const hasCallSign = (fcc: FccLicenses | undefined) => Object.values(fcc ?? {}).some((l) => l.callSign.trim() !== "");

/** The trunkrecorder.pro API base the config names (`server.trpApi`), no trailing slash: the FCC lookups, the directory and its map. */
export const trpBase = (c: Config | null | undefined) => (c?.server?.trpApi || "https://trunkrecorder.pro").replace(/\/+$/, "");

/** The license that names a system: its control channels' (in order), else the call sign on the most of its frequencies. */
export function fccPrimary(fcc: FccLicenses | undefined, controlChannelsHz: number[]): FccLicense | null {
  if (!fcc) return null;
  for (const f of controlChannelsHz) if (fcc[fccKey(f)]) return fcc[fccKey(f)];
  const n = new Map<string, { k: number; l: FccLicense }>();
  for (const l of Object.values(fcc)) n.set(l.callSign, { k: (n.get(l.callSign)?.k ?? 0) + 1, l });
  return [...n.values()].sort((a, b) => b.k - a.k || a.l.callSign.localeCompare(b.l.callSign))[0]?.l ?? null;
}

/**
 * A system as code that makes one writes it: the system's fields, with one
 * site's at the top level, or `sites`.
 */
export type SystemInput = Partial<Omit<System, "sites">> & Partial<Omit<Site, "name" | "enabled">> & { sites?: Partial<Site>[] };

/** `x` without the keys in `known`: what this version doesn't know of it, kept as it was (as the recorder's `other`). */
function unknownKeys<T extends object>(x: T, known: readonly string[]): Record<string, unknown> {
  return Object.fromEntries(Object.entries(x).filter(([k]) => !known.includes(k)));
}

/** A plain object (not an array, not null), or undefined. */
const plain = <T extends object>(v: unknown): T | undefined => (v && typeof v === "object" && !Array.isArray(v) ? (v as T) : undefined);

/** A site with defaults filled in, for a system of `type` (fields of another protocol left out); keys this version doesn't know are kept. */
export function normalizeSite(x: Partial<Site>, sys: Pick<System, "type">): Site {
  const type = sys.type;
  return {
    ...unknownKeys(x, SITE_FIELDS),
    ...(x.name?.trim() ? { name: x.name } : {}),
    ...(x.directoryId ? { directoryId: x.directoryId } : {}),
    ...(x.radioReferenceName ? { radioReferenceName: x.radioReferenceName } : {}),
    enabled: x.enabled ?? true,
    controlChannelsHz: Array.isArray(x.controlChannelsHz) ? x.controlChannelsHz : [],
    modulation: x.modulation ?? "auto",
    expect: plain<SiteIdentity>(x.expect) ?? {},
    voiceChannelsHz: Array.isArray(x.voiceChannelsHz) ? x.voiceChannelsHz : [],
    ...(type === "dmr"
      ? {
          ...(x.lcnTableHz && Object.keys(x.lcnTableHz).length ? { lcnTableHz: x.lcnTableHz } : {}),
          ...(x.dmrChannelsHz?.length ? { dmrChannelsHz: x.dmrChannelsHz } : {}),
          ...(typeof x.colorCode === "number" ? { colorCode: x.colorCode } : {}),
        }
      : {}),
    ...(type === "nxdn"
      ? {
          ...(x.nxdnRate === "nxdn96" ? { nxdnRate: "nxdn96" as const } : {}),
          ...(x.lcnTableHz && Object.keys(x.lcnTableHz).length ? { lcnTableHz: x.lcnTableHz } : {}),
          ...(x.nxdnChannelsHz?.length ? { nxdnChannelsHz: x.nxdnChannelsHz } : {}),
          ...(typeof x.ran === "number" ? { ran: x.ran } : {}),
        }
      : {}),
    ...(type === "edacs"
      ? {
          ...(x.lcnTableHz && Object.keys(x.lcnTableHz).length ? { lcnTableHz: x.lcnTableHz } : {}),
          ...(x.esk ? { esk: true } : {}),
        }
      : {}),
    ...(type === "ltr" && x.lcnTableHz && Object.keys(x.lcnTableHz).length ? { lcnTableHz: x.lcnTableHz } : {}),
    ...(type === "smartnet"
      ? {
          bandplan: x.bandplan ?? "800_standard",
          ...(x.bandplanBaseHz ? { bandplanBaseHz: x.bandplanBaseHz } : {}),
          ...(x.bandplanSpacingHz ? { bandplanSpacingHz: x.bandplanSpacingHz } : {}),
          ...(x.bandplanOffset ? { bandplanOffset: x.bandplanOffset } : {}),
          ...(x.bandplanHighHz ? { bandplanHighHz: x.bandplanHighHz } : {}),
        }
      : {}),
  };
}

/**
 * A system with defaults filled in (configs saved before a field existed);
 * keys this version doesn't know are kept. An older config's system — one
 * site's fields at its top — gets that site.
 */
export function normalizeSystem(x: SystemInput): System {
  const type = systemType(x.type);
  const sites: Partial<Site>[] = Array.isArray(x.sites)
    ? x.sites.filter((s): s is Partial<Site> => !!plain(s))
    : [{ ...Object.fromEntries(SITE_KEYS.filter((k) => k in x).map((k) => [k, x[k]])), ...(x.enabled === false ? { enabled: false } : {}) }];
  return {
    ...unknownKeys(x, [...SYSTEM_KEYS, ...SITE_KEYS]),
    shortName: x.shortName ?? "sys1",
    ...(x.name?.trim() ? { name: x.name } : {}),
    ...fccMap(x.fcc),
    ...(x.share ? { share: true } : {}),
    ...(x.shareSiteNames === false ? { shareSiteNames: false } : {}),
    ...(x.shareTalkgroups === false ? { shareTalkgroups: false } : {}),
    ...(Array.isArray(x.siteNames) && x.siteNames.length ? { siteNames: x.siteNames.filter((r) => plain(r?.site)) } : {}),
    ...(plain<DirectoryLink>(x.directory)?.id ? { directory: { id: x.directory!.id } } : {}),
    ...(plain<RadioReferenceLink>(x.radioReference)?.sid ? { radioReference: { sid: x.radioReference!.sid, ...(x.radioReference!.keepUpdated ? { keepUpdated: true } : {}) } } : {}),
    type,
    ...(type === "nxdn" && x.nxdnType === "typeD" ? { nxdnType: "typeD" as const } : {}),
    ...(type === "smartnet" && x.defaultMode === "analog" ? { defaultMode: "analog" as const } : {}),
    enabled: x.enabled ?? true,
    ...(x.recording && Object.keys(x.recording).length ? { recording: x.recording } : {}),
    ...(x.unitNames?.mode ? { unitNames: { mode: x.unitNames.mode } } : {}),
    ...(x.keys?.trim() ? { keys: x.keys } : {}),
    ...(plain(x.plugins) && Object.keys(x.plugins!).length ? { plugins: x.plugins } : {}),
    ...(x.pluginDelays?.length ? { pluginDelays: x.pluginDelays } : {}),
    ...(x.signals?.length ? { signals: x.signals } : {}),
    sites: sites.map((s) => normalizeSite(s, { type })),
  };
}

/** A config stored by this browser, read as the recorder reads one (older ones upgraded, what it lacks at its default). */
export function storedConfig(raw: unknown): Config {
  return readConfig(raw).config;
}

/** Why a filename format can't be used, or null: filenameFormat.ts. */
export { filenameProblem } from "./filenameFormat.ts";

/** A site being recorded: enabled, with a control channel. */
export const siteActive = (x: Site) => x.enabled && x.controlChannelsHz.length > 0;

/** The systems being recorded (enabled, with a site that is), in the recorder's order (SystemStatus.index). */
export function activeSystems(c: Config): System[] {
  return c.systems.filter((x) => x.enabled && x.sites.some(siteActive));
}

/** The sites being recorded, each with its system, in the recorder's order (SiteStatus.index, a call's `site`). */
export function activeSites(c: Config): { sys: System; site: Site }[] {
  return activeSystems(c).flatMap((sys) => sys.sites.filter(siteActive).map((site) => ({ sys, site })));
}

/** A site's name: its own, else its system's short name. */
export const siteNameOf = (sys: System, x: Site) => x.name?.trim() || sys.shortName;

/** A name for a new site of `sys` none of its sites has: from what its control channel says ("dcfd-1-3"), else "dcfd-2"…. */
export function newSiteName(sys: System, id: SiteIdentity = {}): string {
  const taken = new Set(sys.sites.map((x) => siteNameOf(sys, x)));
  const base = id.site != null ? `${sys.shortName}-${id.rfss != null ? `${id.rfss}-` : ""}${id.site}` : `${sys.shortName}-${sys.sites.length + 1}`;
  if (!taken.has(base)) return base;
  for (let n = 2; ; n++) if (!taken.has(`${base}-${n}`)) return `${base}-${n}`;
}

/**
 * A system's colour, by short name: its place among the trunked systems in
 * the config, so it's the same in Setup, on the dashboard and on the
 * waterfall. Conventional systems are muted; a name not in the config, a line.
 */
export function systemColor(c: Config | null | undefined, name: string): string {
  const k = c?.systems.findIndex((x) => x.shortName === name) ?? -1;
  if (k >= 0) return `var(--sys-${k % 6})`;
  return c?.conventional.some((x) => x.shortName === name) ? "var(--muted)" : "var(--line)";
}

/**
 * A short name no system uses yet, trunked or conventional: `base`, else
 * base2, base3… A short name is a system's identity (its folder, how plugins
 * know it), so no two share one.
 */
export function uniqueShortName(c: Config, base: string, except?: System | Conventional): string {
  const clean = base.replace(/[^\w.-]/g, "") || "sys";
  const taken = new Set([...c.systems, ...c.conventional].filter((x) => x !== except).map((x) => x.shortName));
  if (!taken.has(clean)) return clean;
  const stem = clean.replace(/\d+$/, "");
  for (let n = 2; ; n++) if (!taken.has(`${stem}${n}`)) return `${stem}${n}`;
}

/** A new system (not yet in the config), named uniquely. */
export function newSystem(c: Config, patch: SystemInput = {}): System {
  const sys = normalizeSystem(patch);
  sys.shortName = uniqueShortName(c, patch.shortName ?? `sys${c.systems.length + 1}`);
  return sys;
}

/** A SmartNet system's settings from a Trunk Recorder system (its base / spacing / high are MHz; Hz here — a value already in Hz is kept). */
function smartnetImport(sys: Record<string, unknown>): SystemInput {
  const hz = (v: unknown, mhzBelow: number) => (typeof v === "number" && v > 0 ? (v < mhzBelow ? Math.round(v * 1e6) : v) : undefined);
  const out: SystemInput = { type: "smartnet", bandplan: typeof sys.bandplan === "string" ? sys.bandplan : "800_standard" };
  const base = hz(sys.bandplanBase, 1e5);
  const spacing = hz(sys.bandplanSpacing, 1);
  const high = hz(sys.bandplanHigh, 1e5);
  if (base) out.bandplanBaseHz = base;
  if (spacing) out.bandplanSpacingHz = spacing;
  if (high) out.bandplanHighHz = high;
  if (typeof sys.bandplanOffset === "number") out.bandplanOffset = sys.bandplanOffset;
  return out;
}

/** A default short name for a new system, from its site: "p25-<sysid>-<rfss>-<site>", or "sysN". */
export function shortNameFor(c: Config, id: SiteIdentity, smartnet = false): string {
  if (smartnet && id.sysId != null) return uniqueShortName(c, `smartnet-${id.sysId.toString(16)}`);
  if (id.sysId != null && id.site != null) return uniqueShortName(c, `p25-${id.sysId.toString(16)}-${id.rfss ?? 0}-${id.site}`);
  return uniqueShortName(c, `sys${c.systems.length + 1}`);
}

/** Sites of one system: the same WACN and System ID (both known). */
export function sameSystem(a: SiteIdentity, b: SiteIdentity): boolean {
  return a.wacn != null && a.sysId != null && a.wacn === b.wacn && a.sysId === b.sysId;
}

/** One site: the same System ID (TETRA: network) and site, and no WACN, RFSS or MCC that both state and disagree on. */
export function sameSite(a: SiteIdentity, b: SiteIdentity): boolean {
  const agree = (x: number | null | undefined, y: number | null | undefined) => x == null || y == null || x === y;
  const of = (x: SiteIdentity) => (x.sysId != null ? `system ${x.sysId}` : x.network != null ? `network ${x.network}` : null);
  return of(a) !== null && a.site != null && of(a) === of(b) && a.site === b.site && agree(a.wacn, b.wacn) && agree(a.rfss, b.rfss) && agree(a.mcc, b.mcc);
}

/** A site by its address: each field a site of `type` states that `id` has, as the recorder's table names it ("WACN BEE00 · SysID 954 · RFSS 1 · Site 7"). */
export function siteAddress(id: SiteIdentity, type: SystemKind): string {
  const shown = SYSTEM_KINDS[type].siteFields.flatMap((f) => {
    const v = id[f.key];
    return v == null ? [] : [`${f.label} ${f.hex ? v.toString(16).toUpperCase() : v}`];
  });
  return shown.length ? shown.join(" · ") : "?";
}

/**
 * What a radio of `from` crosses to reach site `to`, in TIA-102's roaming
 * terms: another site or RFSS of its own system (intra-system), another
 * system of its WACN (inter-system), or another WACN (inter-WACN). A TETRA
 * or DMR site of another network (MCC or network) is another system.
 */
export function roaming(from: SiteIdentity, to: SiteIdentity): "intra-system" | "inter-system" | "inter-WACN" {
  if (from.wacn != null && to.wacn != null && from.wacn !== to.wacn) return "inter-WACN";
  const differs = (x: number | null | undefined, y: number | null | undefined) => y != null && x !== y;
  return from.sysId !== to.sysId || differs(from.network, to.network) || differs(from.mcc, to.mcc) ? "inter-system" : "intra-system";
}

/**
 * Systems set up apart whose sites announce one system on the air (P25:
 * the same WACN and System ID; SmartNet, NXDN Type-C: the same System ID),
 * heard by the running recorder (`live`) or locked: each pair once, for
 * Setup to offer making them one.
 */
export function sameOnTheAir(c: Config, live: SystemStatus[]): [System, System][] {
  const key = (sys: System): string | null => {
    if (sys.type === "dmr" || (sys.type === "nxdn" && sys.nxdnType === "typeD")) return null;
    const heard = live.find((y) => y.shortName === sys.shortName)?.sites.map((x) => x.identity) ?? [];
    const ids: SiteIdentity[] = [...heard, ...sys.sites.map((x) => x.expect)];
    const id = ids.find((i) => i.sysId != null && (sys.type !== "p25" || i.wacn != null));
    return id ? `${sys.type}:${id.wacn ?? ""}.${id.sysId}` : null;
  };
  const keyed = c.systems.map((sys) => [sys, key(sys)] as const);
  const out: [System, System][] = [];
  keyed.forEach(([a, ka], i) => keyed.slice(i + 1).forEach(([b, kb]) => ka && ka === kb && out.push([a, b])));
  return out;
}

/** A site's number as its protocol states it: P25's RFSS-site ("1-3"), else the site alone; null: not known. */
export function siteNumber(id: SiteIdentity): string | null {
  if (id.site == null) return null;
  return id.rfss != null ? `${id.rfss}-${id.site}` : `${id.site}`;
}

/** A site in words: "site 1-3" (P25), "net 12 · site 4" (a DMR Tier III network's), "site 4"; null: not known. */
export function siteLabel(id: SiteIdentity): string | null {
  const n = siteNumber(id);
  if (n === null) return null;
  return id.network != null && id.rfss == null ? `net ${id.network} · site ${n}` : `site ${n}`;
}

/** The system (and its site) a control channel is already configured on, if any. */
export function systemWithChannel(c: Config, hz: number): System | undefined {
  return c.systems.find((sys) => sys.sites.some((x) => [...x.controlChannelsHz, ...watchedChannels(sys, x)].some((f) => Math.abs(f - hz) < 6_000)));
}

/** The system (trunked or conventional) that has `hz` already: a control or voice channel of its sites, or a row. */
export function ownerOf(c: Config, hz: number): System | Conventional | undefined {
  const near = (f: number) => Math.abs(f - hz) < 6_000;
  return systemWithChannel(c, hz) ?? c.systems.find((x) => x.sites.some((y) => y.voiceChannelsHz.some(near))) ?? c.conventional.find((v) => v.channels.some((ch) => near(ch.freqHz)));
}

/** Whether its calls and control channels correct its frequency error (Trunk Recorder's autoTune). */
export const autoTuneOn = (x: Source | undefined): boolean => !!x && "autoTune" in x && !!x.autoTune;

/** Where in the config the source numbered `id` is (Config::source_at), or -1: Setup may have added, removed or moved sources since Start, so a running source is found by its id, not its place. */
export const sourceIndex = (c: Config, id: number): number => c.sources.findIndex((x) => x.id === id);

/** Give every system (trunked or conventional) without an id one, as the recorder does when it's saved
 * (Config::assign_ids_of_systems): above every id given and `nextSystemId`. Changes `c`. */
export function numberSystems(c: Config): void {
  const all: { id?: number }[] = [...c.systems, ...c.conventional];
  let next = Math.max(c.nextSystemId ?? 0, ...all.map((x) => (x.id ?? 0) + 1), 1);
  const seen = new Set<number>();
  for (const x of all) {
    if (!x.id || seen.has(x.id)) x.id = next++;
    seen.add(x.id);
  }
  c.nextSystemId = next;
}

/** Number source `s`, just added to `c.sources`, as the recorder numbers one (Config::free_source_id): its id is what a system's receiveOn names it by, and its status and series. */
export function numberSource(c: Config, s: Source): void {
  s.id = freeSourceId(c);
  c.nextSourceId = s.id + 1;
}

/** Whether a source of `s`'s rate and guard tuned to `center` reaches `hz` (Source::reaches). */
export function reaches(s: { rateHz: number; guardHz?: number }, center: number, hz: number): boolean {
  return Math.abs(hz - center) <= usableHalfWidth(s.rateHz, s.guardHz);
}

/** The source system `system`'s frequency `hz` is received on (the recorder's choice: the first of those it may be received on that reaches it), or -1. */
export function receiverOf(c: Config, system: string, hz: number): number {
  return receivers(c).find((r) => r.system === system && r.hz === hz)?.source ?? -1;
}

/** A conventional channel's talkgroup when none is given: its frequency in kHz. */
export function defaultTalkgroup(freqHz: number): number {
  return Math.round(freqHz / 1000);
}

/** A talkgroup for another row on `freqHz`: the first of 1543251, 1543252 … no row uses. */
export function nextTalkgroup(channels: Channel[], freqHz: number): number {
  const dflt = defaultTalkgroups(channels);
  const used = new Set(channels.map((c, i) => c.talkgroup ?? dflt[i]));
  let k = 1;
  while (used.has(defaultTalkgroup(freqHz) * 10 + k)) k++;
  return defaultTalkgroup(freqHz) * 10 + k;
}

/** The filter width a channel with none set gets, kHz (dsp::AnalogTuning): AM from 225 MHz (UHF military air) is wider. */
export function defaultBandwidthKhz(ch: Channel): number {
  return ch.mode === "am" && ch.freqHz >= 225e6 ? 16 : 11;
}

/** Widths to pick from for an analog channel, kHz. */
export const BANDWIDTH_PRESETS: Record<"fm" | "am", { khz: number; label: string }[]> = {
  fm: [
    { khz: 11, label: "narrow" },
    { khz: 16, label: "wide FM" },
  ],
  am: [
    { khz: 6, label: "8.33 ch." },
    { khz: 11, label: "25 kHz ch." },
    { khz: 16, label: "wide" },
  ],
};

export function mhzCell(hz: number): string {
  const [int, frac = ""] = (hz / 1e6).toFixed(6).split(".");
  return `${int}.${frac.replace(/0+$/, "").padEnd(4, "0")}`;
}

export function parseFreqList(text: string): number[] {
  return text
    .split(/[\s,;]+/)
    .map((t) => t.trim())
    .filter(Boolean)
    .map(Number)
    .map(hzOf)
    .filter((v): v is number => v !== undefined);
}

export { formatMhz };

/** Where a call or a conventional channel is, as a list shows it: its frequency in MHz, or "stream" (a stream's has none). */
export function placeText(hz: number, digits = 5): string {
  return hz > 0 ? formatMhz(hz, digits) : "stream";
}

/** A gain in dB to a tenth, for display (an RTL-SDR step is an f32: 33.799999…). */
export function formatGain(db: number): string {
  return String(Math.round(db * 10) / 10);
}

/** osmosdr device strings → SoapySDR's driver names, for radios with no source of their own here. */
const OSMOSDR_DRIVERS: Record<string, string> = {
  hackrf: "hackrf",
  airspyhf: "airspyhf",
  lime: "lime",
  limesdr: "lime",
  sdrplay: "sdrplay",
  plutosdr: "plutosdr",
  redpitaya: "redpitaya",
  xtrx: "xtrx",
};

/**
 * A Trunk Recorder osmosdr device string → SoapySDR device arguments, or null
 * when it's a radio with its own source (rtl=, airspy=, bladerf=, uhd). "soapy=0,driver=sdrplay"
 * keeps its arguments; "hackrf=0" → "driver=hackrf"; "hackrf=0000000000000000a06063c8"
 * → "driver=hackrf,serial=…". Other osmosdr options (bias=1, buffers=…) are left out
 * (an RTL-SDR source keeps buflen= and buffers=).
 */
export function osmosdrToSoapy(dev: string): string | null {
  const parts = dev.split(",").map((p) => p.trim()).filter(Boolean);
  const [key, value = ""] = (parts[0] ?? "").split("=");
  if (key.toLowerCase() === "soapy") return parts.slice(1).join(",");
  const driver = OSMOSDR_DRIVERS[key.toLowerCase()];
  if (!driver) return null;
  // A small number is osmosdr's device index; anything longer is a serial.
  return /^\d{1,2}$/.test(value) || value === "" ? `driver=${driver}` : `driver=${driver},serial=${value}`;
}

/**
 * Something an import couldn't finish, for the user to (the setup form
 * highlights it until it's done). Systems are named by short name.
 */
export type ImportTodo =
  /** Its talkgroup file wasn't loaded. */
  | { kind: "talkgroups"; system: string; file: string }
  /** Its unit names file (unitTagsFile) wasn't loaded. */
  | { kind: "units"; system: string; file: string }
  /** A conventional system's channel file wasn't loaded; `had` channels were imported without it. */
  | { kind: "channels"; system: string; file: string; had: number }
  /** Trunk Recorder's siteId: a Site lock to fill in. */
  | { kind: "siteLock"; system: string; siteId: string; site?: number }
  /** An RTL-SDR that wasn't free when imported (`serial` as configured). */
  | { kind: "source"; index: number; serial: string }
  /** A source whose driver isn't installed here. */
  | { kind: "driver"; index: number; driver: DriverKind }
  /** Conventional squelch means something else here (a conventional system's). */
  | { kind: "squelch"; system: string }
  /** Trunk Recorder plugins with no counterpart here. */
  | { kind: "plugins"; names: string[] }
  /** A plugin whose settings came over: to add (install) and turn on. */
  | { kind: "plugin"; id: string; name: string }
  /** No source covers any of the system's control channels. */
  | { kind: "coverage"; system: string };

/** A copy of a plugin brought over from Trunk Recorder: its settings, and its settings for each system by short name. Several
 * may share an `id` (Trunk Recorder took several blocks of a plugin; each server, or Rdio Scanner API key, is a copy here):
 * then each has a `copyName`. */
export interface PluginImport {
  id: string;
  name: string;
  /** What the copy is called, when the plugin has several. */
  copyName?: string;
  config: Record<string, unknown>;
  /** By short name, as imported. */
  systems: Record<string, Record<string, unknown>>;
}

/**
 * Trunk Recorder's uploaders and streamers, as this app's plugins: OpenMHz
 * and Broadcastify keys on the systems (with Broadcastify's talkgroup allow /
 * deny lists; their servers, broadcastifyOTA at the top), uploadScript, and
 * the rdioscanner (talkgroupAllow / talkgroupDeny too), openmhz, broadcastify
 * and simplestream entries of `plugins`. `name` is the plugin's manifest name
 * (shown when it isn't installed). `names`: Trunk Recorder short name → short name here;
 * `imported`: each of its systems → its short name here (keys follow the system, even renamed).
 * Plugins with nothing like them here come back in `other`.
 */
function trPlugins(j: Record<string, unknown>, names: Map<string, string>, imported: Map<unknown, string>): { plugins: PluginImport[]; other: string[] } {
  const out: PluginImport[] = [];
  const other: string[] = [];
  /** A copy of its own (a `plugins` block). */
  const copy = (id: string, name: string) => {
    const p: PluginImport = { id, name, config: {}, systems: {} };
    out.push(p);
    return p;
  };
  /** The copy the keys on Trunk Recorder's systems go to (its built-in uploaders). */
  const builtIn = new Map<string, PluginImport>();
  const plugin = (id: string, name: string) => builtIn.get(id) ?? builtIn.set(id, copy(id, name)).get(id)!;
  const str = (v: unknown) => (typeof v === "string" ? v.trim() : typeof v === "number" ? String(v) : "");
  const num = (v: unknown) => (typeof v === "number" ? v : typeof v === "string" && /^\d+$/.test(v.trim()) ? Number(v) : undefined);
  const short = (v: unknown) => names.get(str(v)) ?? str(v);
  /** A system's settings, leaving out the empty ones. */
  const forSystem = (p: PluginImport, sys: unknown, values: Record<string, unknown>, name = short(sys)) => {
    const kept = Object.fromEntries(Object.entries(values).filter(([, v]) => v !== undefined && v !== ""));
    if (name && Object.keys(kept).length) p.systems[name] = { ...p.systems[name], ...kept };
  };
  const list = <T,>(v: unknown) => (Array.isArray(v) ? (v as T[]) : []);
  /** A talkgroup allow / deny list (numbers or patterns like 507*), or undefined when there's none. */
  const patterns = (v: unknown) => {
    const kept = list<unknown>(v).map(str).filter((x) => x);
    return kept.length ? kept : undefined;
  };
  /** The first of a system's keys that has a list (Trunk Recorder's Broadcastify takes several names). */
  const firstList = (x: Record<string, unknown>, keys: string[]) => keys.map((k) => patterns(x[k])).find((v) => v);
  const bcfyAllow = (x: Record<string, unknown>) => firstList(x, ["broadcastifyAllow", "broadcastifyWhitelist", "talkgroupWhitelist"]);
  const bcfyDeny = (x: Record<string, unknown>) => firstList(x, ["broadcastifyDeny", "broadcastifyBlacklist", "talkgroupBlacklist"]);
  /** Allow / deny lists as the plugins' talkgroup menu has them: only some (less those denied), or all but some. */
  const talkgroups = (allow: string[] | undefined, deny: string[] | undefined) => ({
    talkgroupMode: allow ? "only" : deny ? "allBut" : undefined,
    talkgroupAllow: allow,
    talkgroupDeny: deny,
  });
  // Built in to Trunk Recorder: keys on each system, servers at the top.
  for (const sys of list<Record<string, unknown>>(j.systems)) {
    const here = imported.get(sys);
    if (here === undefined) continue;
    if (str(sys.apiKey)) forSystem(plugin("openmhz", "OpenMHz"), null, { apiKey: str(sys.apiKey), systemName: str(sys.openmhzSystemId) }, here);
    if (str(sys.broadcastifyApiKey))
      forSystem(
        plugin("broadcastify", "Broadcastify Calls"),
        null,
        { apiKey: str(sys.broadcastifyApiKey), systemId: num(sys.broadcastifySystemId), ...talkgroups(bcfyAllow(sys), bcfyDeny(sys)) },
        here,
      );
    if (str(sys.uploadScript)) forSystem(plugin("upload-script", "Upload script"), null, { script: str(sys.uploadScript) }, here);
  }
  if (builtIn.has("openmhz") && str(j.uploadServer)) plugin("openmhz", "OpenMHz").config.server = str(j.uploadServer);
  if (builtIn.has("broadcastify")) {
    const b = plugin("broadcastify", "Broadcastify Calls");
    if (str(j.broadcastifyCallsServer)) b.config.server = str(j.broadcastifyCallsServer);
    if (j.broadcastifySslVerifyDisable === true) b.config.skipCertificateCheck = true;
    if (typeof j.broadcastifyOTA === "boolean") b.config.talkerAliases = j.broadcastifyOTA;
  }
  for (const pl of list<Record<string, unknown>>(j.plugins)) {
    const what = `${str(pl.name)} ${str(pl.library)}`.toLowerCase();
    if (pl.enabled === false) continue;
    const systems = list<Record<string, unknown>>(pl.systems);
    if (/rdio/.test(what)) {
      // The API key is a copy's: the one most of the block's systems use; systems with another go to a copy of their own.
      const keys = new Map<string, Record<string, unknown>[]>();
      for (const x of systems) keys.set(str(x.apiKey), [...(keys.get(str(x.apiKey)) ?? []), x]);
      const unkeyed = keys.get("") ?? [];
      keys.delete("");
      const byUse = [...keys.entries()].sort((a, b) => b[1].length - a[1].length);
      const groups = byUse.length ? byUse.map(([k, xs], i) => [k, i === 0 ? [...xs, ...unkeyed] : xs] as const) : [["", unkeyed] as const];
      for (const [key, xs] of groups) {
        const p = copy("rdioscanner", "Rdio Scanner");
        if (str(pl.server)) p.config.server = str(pl.server);
        if (key) p.config.apiKey = key;
        for (const x of xs) forSystem(p, x.shortName, { systemId: num(x.systemId), ...talkgroups(patterns(x.talkgroupAllow), patterns(x.talkgroupDeny)) });
      }
    } else if (/openmhz/.test(what)) {
      const p = copy("openmhz", "OpenMHz");
      if (str(pl.server ?? pl.uploadServer)) p.config.server = str(pl.server ?? pl.uploadServer);
      for (const x of systems) forSystem(p, x.shortName, { apiKey: str(x.apiKey), systemName: str(x.openmhzSystemId) });
    } else if (/broadcastify/.test(what)) {
      const p = copy("broadcastify", "Broadcastify Calls");
      if (str(pl.broadcastifyCallsServer ?? pl.server)) p.config.server = str(pl.broadcastifyCallsServer ?? pl.server);
      if (pl.broadcastifySslVerifyDisable === true) p.config.skipCertificateCheck = true;
      if (typeof pl.broadcastifyOTA === "boolean") p.config.talkerAliases = pl.broadcastifyOTA;
      for (const x of systems)
        forSystem(p, x.shortName, { apiKey: str(x.apiKey ?? x.broadcastifyApiKey), systemId: num(x.systemId ?? x.broadcastifySystemId), talkgroupAllow: bcfyAllow(x), talkgroupDeny: bcfyDeny(x) });
    } else if (/simplestream/.test(what)) {
      const streams = list<Record<string, unknown>>(pl.streams).map((st) => ({
        url: str(st.url) || `${st.useTCP === true ? "tcp" : "udp"}://${str(st.address) || "127.0.0.1"}:${num(st.port) ?? 9123}`,
        TGID: num(st.TGID) ?? 0,
        shortName: st.shortName ? short(st.shortName) : "",
        sendTGID: st.sendTGID === true,
        sendJSON: st.sendJSON === true,
        sendCallStart: st.sendCallStart === true,
        sendCallEnd: st.sendCallEnd === true,
      }));
      if (streams.length) copy("simplestream", "simplestream").config.streams = streams;
    } else other.push(str(pl.name) || str(pl.library).replace(/^lib|\.(so|dylib|dll)$/g, "") || "plugin");
  }
  // A plugin with several copies names each: by its server's host ("rdio.example.com", "rdio.example.com 2").
  for (const id of new Set(out.map((p) => p.id))) {
    const copies = out.filter((p) => p.id === id);
    if (copies.length < 2) continue;
    const taken = new Set<string>();
    for (const p of copies) {
      const base = hostOf(p.config.server) || p.name;
      let name = base;
      for (let n = 2; taken.has(name.toLowerCase()); n++) name = `${base} ${n}`;
      taken.add(name.toLowerCase());
      p.copyName = name;
    }
  }
  return { plugins: out, other };
}

/** A Trunk Recorder system's unitTagsMode (for the config), and its unitTagsFile's names (from `files`, else a to-do; kept beside the config: setUnitNames). */
function trUnitNames(sys: Record<string, unknown>, files: Record<string, string>, shortName: string, todo: ImportTodo[]): { mode?: UnitNames; rows?: UnitName[] } {
  const mode = sys.unitTagsMode;
  const out: { mode?: UnitNames; rows?: UnitName[] } = mode === "ota" || mode === "user_only" || mode === "none" ? { mode: { mode } } : {};
  if (typeof sys.unitTagsFile === "string" && sys.unitTagsFile) {
    const csv = files[sys.unitTagsFile];
    if (csv === undefined) todo.push({ kind: "units", system: shortName, file: sys.unitTagsFile });
    else out.rows = fromTrunkRecorder(readUnitNamesFile(csv).unitNames, sys.unitTagsFile);
  }
  return out;
}

/** `rows`, read from Trunk Recorder's file `file`, with that as where they came from. */
function fromTrunkRecorder<R extends { origin?: Origin }>(rows: R[], file: string): R[] {
  const origin = fromNow({ kind: "trunkRecorder", name: baseName(file) });
  return rows.map((r) => ({ ...r, origin }));
}

/**
 * A Trunk Recorder system's recording settings, as a system's own here. Its
 * digitalLevels / analogLevels (×1 and ×8 by default) become dB from those.
 */
function trRecording(sys: Record<string, unknown>): RecordingOverride {
  const o: RecordingOverride = {};
  const num = (k: string) => (typeof sys[k] === "number" ? (sys[k] as number) : undefined);
  const bool = (k: string) => (typeof sys[k] === "boolean" ? (sys[k] as boolean) : undefined);
  const set = <K extends keyof RecordingOverride>(k: K, v: RecordingOverride[K] | undefined) => {
    if (v !== undefined) o[k] = v;
  };
  set("recordUnknown", bool("recordUnknown"));
  set("minCallS", num("minDuration"));
  set("maxCallS", num("maxDuration"));
  set("minTransmissionS", num("minTransmissionDuration"));
  // (audioArchive kept the audio, compressWav an .m4a of it too: as the recorder's migrate.rs reads them.)
  const archive = bool("audioArchive");
  set("archiveWav", archive);
  set("archiveM4a", archive === false ? false : bool("compressWav"));
  set("callLog", bool("callLog"));
  const db = (x: number | undefined, base: number) => (x && x > 0 && x !== base ? Math.round(20 * Math.log10(x / base) * 10) / 10 : undefined);
  set("digitalLevelDb", db(num("digitalLevels"), 1));
  set("analogLevelDb", db(num("analogLevels"), 8));
  if (typeof sys.filenameFormat === "string" && sys.filenameFormat.trim()) o.filenameFormat = sys.filenameFormat.trim();
  return o;
}

/** The talkgroup and channel files a Trunk Recorder config.json names, as it names them. */
export function trConfigFiles(text: string): { file: string; kind: "talkgroups" | "channels" | "units"; system: string }[] {
  const j = JSON.parse(text.replace(/^\uFEFF/, "")) as { systems?: Record<string, unknown>[] };
  const out: { file: string; kind: "talkgroups" | "channels" | "units"; system: string }[] = [];
  for (const sys of j.systems ?? []) {
    const name = typeof sys.shortName === "string" ? sys.shortName : "";
    if (typeof sys.talkgroupsFile === "string" && sys.talkgroupsFile) out.push({ file: sys.talkgroupsFile, kind: "talkgroups", system: name });
    if (typeof sys.unitTagsFile === "string" && sys.unitTagsFile) out.push({ file: sys.unitTagsFile, kind: "units", system: name });
    if (typeof sys.channelFile === "string" && sys.channelFile) out.push({ file: sys.channelFile, kind: "channels", system: name });
  }
  return out;
}

/** "talkgroups/dc.csv" → "dc.csv". */
const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** Which device a source is, when it names one (null: the first free, or a file). */
const deviceOf = (s: Source): string | null => (deviceId(s) ? sourceKey(s) : null);

/**
 * Import a Trunk Recorder config.json: its sources (one per dongle / SDR),
 * every P25 system (each site is a system here too) and its conventional
 * channels — with the talkgroup and channel files it names, from `files`
 * (by the name the config gives). What couldn't be finished is in `todo`;
 * `notes` say what changed meaning on the way.
 *
 * `merge`: added to `base` instead of replacing its radios and systems (a
 * setup split over several Trunk Recorder configs, imported one by one).
 * A system already there (same short name and kind, and for a trunked one a
 * control channel in common) is left as it is; the Recording and log
 * settings stay `base`'s, and the config's that differ become its systems'
 * own. `added`: the sources (indices) and systems (short names) it brought.
 */
export function importTrunkRecorderConfig(
  text: string,
  base: Config,
  files: Record<string, string> = {},
  merge = false,
): { config: Config; talkgroups: Record<string, Talkgroup[]>; unitNames: Record<string, UnitName[]>; notes: string[]; todo: ImportTodo[]; plugins: PluginImport[]; added: { sources: number[]; systems: string[] } } {
  // A byte-order mark (Windows editors add one) is not JSON; Trunk Recorder skips it, so do we.
  const j = JSON.parse(text.replace(/^\uFEFF/, "")) as Record<string, unknown>;
  const notes: string[] = [];
  const todo: ImportTodo[] = [];
  // Trunk Recorder short name → the one here (made unique; the first system of a name), and each system → its name here.
  const names = new Map<string, string>();
  const systemNames = new Map<unknown, string>();
  const cfg: Config = structuredClone(base);
  // Each system's talkgroups and radio names (read from its files), by its short name here (kept beside the config: setTalkgroups, setUnitNames), each row from its file.
  const talkgroups: Record<string, Talkgroup[]> = {};
  const unitNames: Record<string, UnitName[]> = {};
  const sources = (j.sources as Record<string, unknown>[] | undefined) ?? [];
  const systems = (j.systems as Record<string, unknown>[] | undefined) ?? [];
  const imported: Source[] = [];
  for (const s of sources) {
    const dev = typeof s.device === "string" ? s.device : "";
    const center = typeof s.center === "number" ? s.center : 0;
    // Trunk Recorder's "error" is a fixed offset in Hz it tunes up by (+ = signals come in high); here it is ppm, the other way.
    const ppm = typeof s.ppm === "number" ? s.ppm : typeof s.error === "number" && center ? Math.round((-s.error / center) * 1e6 * 100) / 100 : 0;
    const gain = typeof s.gain === "number" ? s.gain : undefined;
    const agc = s.agc === true;
    const autoTune = s.autoTune === true ? { autoTune: true } : {};
    const stage = (v: unknown) => (typeof v === "number" ? v : undefined);
    if (s.driver === "usrp") {
      imported.push({
        type: "usrp",
        args: dev,
        centerHz: center,
        rateHz: typeof s.rate === "number" ? s.rate : 8_000_000,
        gainDb: gain ?? 40,
        agc,
        antenna: typeof s.antenna === "string" ? s.antenna : "",
        ppm,
        ...autoTune,
      });
      notes.push("USRP source imported: it needs UHD installed on this computer.");
      continue;
    }
    // Trunk Recorder builds with a native bladeRF driver use "driver": "bladerf" (same device string).
    const bladerfDriver = s.driver === "bladerf";
    if (s.driver && s.driver !== "osmosdr" && !bladerfDriver) {
      notes.push(`Source driver "${String(s.driver)}" skipped — not supported.`);
      continue;
    }
    const soapyArgs = osmosdrToSoapy(dev);
    if (soapyArgs !== null) {
      const gains: Record<string, number> = {};
      const stages = { IF: s.ifGain, BB: s.bbGain, MIX: s.mixGain, LNA: s.lnaGain, TIA: s.tiaGain, PGA: s.pgaGain, AMP: s.ampGain, VGA: s.vgaGain, VGA1: s.vga1Gain, VGA2: s.vga2Gain };
      for (const [k, v] of Object.entries({ ...stages, ...(s.gainSettings as Record<string, unknown> | undefined) })) if (typeof v === "number" && v !== 0) gains[k] = v;
      imported.push({
        type: "soapy",
        args: soapyArgs,
        centerHz: center,
        rateHz: typeof s.rate === "number" ? s.rate : 8_000_000,
        agc: agc || (gain === undefined && !Object.keys(gains).length),
        gainDb: gain ?? null,
        gains,
        antenna: typeof s.antenna === "string" ? s.antenna : "",
        settings: "",
        ppm,
        ...autoTune,
      });
      notes.push(`"${dev}" imported as a SoapySDR source (${soapyArgs || "first found"}): it needs SoapySDR and the device's module installed on this computer.`);
      continue;
    }
    if (bladerfDriver || /(^|,)\s*bladerf(=|,|$)/i.test(dev)) {
      // osmosdr: "bladerf=0" (index) or "bladerf=<serial>", anywhere in the string ("numchan=1,bladerf=…"),
      // with options such as biastee=rx|on, bandwidth=…, feature=oversample, sample_format=8bit|16bit|16bit_packed
      const id = /bladerf=([^,\s]*)/i.exec(dev)?.[1] ?? "";
      const oversample = /feature=oversample/i.test(dev);
      const format = /sample_format=([^,\s]*)/i.exec(dev)?.[1]?.toLowerCase();
      const wireFormat = format === "8" || format === "8bit" ? "sc8" : format === "16packed" || format === "16bit_packed" ? "sc12" : format === "16" || format === "16bit" ? "sc16" : undefined;
      const bw = /bandwidth=(\d+(?:\.\d+)?(?:e\d+)?)/i.exec(dev)?.[1];
      const bwHz = typeof s.bandwidth === "number" ? s.bandwidth : bw ? Number(bw) : 0;
      // Trunk Recorder's bladeRF gain is one overall dB value (gain, or gainSettings.full).
      const full = stage((s.gainSettings as Record<string, unknown> | undefined)?.full) ?? stage((s.gainSettings as Record<string, unknown> | undefined)?.FULL);
      imported.push({
        type: "bladerf",
        serial: /^\d{1,2}$/.test(id) ? "" : id,
        centerHz: center,
        rateHz: typeof s.rate === "number" ? s.rate : 10_000_000,
        bandwidthHz: oversample ? 0 : bwHz,
        gainDb: gain ?? full ?? 30,
        agc,
        biasTee: /bias(tee)?=(1|on|rx|both|true)/i.test(dev),
        ...(oversample ? { oversample } : {}),
        ...(wireFormat ? { wireFormat } : {}),
        ppm,
        ...autoTune,
      });
      notes.push(`bladeRF source imported (${agc ? "AGC" : `gain ${gain ?? full ?? 30} dB`}): it needs libbladeRF 2.x and the board's FPGA image installed on this computer.`);
      continue;
    }
    // (gr-osmosdr's HydraSDR source takes an Airspy's settings, and opens the first one.)
    const hydra = /hydrasdr/i.test(dev);
    if (hydra || /airspy/.test(dev)) {
      const sn = /(?:airspy|hydrasdr)=(0x)?([0-9a-fA-F]{8,16})/i.exec(dev)?.[2] ?? "";
            const rate = typeof s.rate === "number" && SOURCE_KINDS[hydra ? "hydrasdr" : "airspy"].rates.includes(s.rate) ? s.rate : hydra ? 5_000_000 : 6_000_000;
      // Trunk Recorder sets the Airspy's stages by name (LNA, MIX, IF = VGA); else one overall gain, read here as the linearity step.
      const lna = stage(s.lnaGain) ?? stage((s.gainSettings as Record<string, unknown> | undefined)?.LNA);
      const mix = stage(s.mixGain) ?? stage((s.gainSettings as Record<string, unknown> | undefined)?.MIX);
      const vga = stage(s.ifGain) ?? stage(s.vgaGain) ?? stage((s.gainSettings as Record<string, unknown> | undefined)?.IF);
      const manual = lna !== undefined || mix !== undefined || vga !== undefined;
      const clamp = (v: number | undefined, max: number) => Math.max(0, Math.min(max, Math.round(v ?? 10)));
      const gains = {
        serial: sn.toUpperCase(),
        centerHz: center,
        rateHz: rate,
        gainMode: manual || agc ? "manual" : "linearity",
        gainStep: Math.max(0, Math.min(21, Math.round(gain ?? 14))),
        lnaStep: clamp(lna, 14),
        mixerStep: clamp(mix, 15),
        vgaStep: clamp(vga, 15),
        agc,
        biasTee: /bias=1/.test(dev),
        packing: true,
        ppm,
        ...autoTune,
      } as const;
      imported.push(hydra ? { type: "hydrasdr", ...gains, rfPort: 0 } : { type: "airspy", ...gains });
      notes.push(
        `${hydra ? "HydraSDR" : "Airspy"} source imported (${manual ? "its LNA, mixer and VGA stages" : agc ? "AGC" : "gain as the linearity step 0–21"}): its driver is built in.`,
      );
      continue;
    }
    const serial = /(?:^|,)rtl=([^,\s]+)/.exec(dev)?.[1] ?? "";
    // gr-osmosdr's rtl_tcp=host:port: the same dongle, on another machine.
    const address = /rtl_tcp=([^,\s]+)/.exec(dev)?.[1] ?? "";
    // osmosdr's buflen= / buffers= (bytes per USB transfer, transfers in flight).
    const bufLen = Number(/buflen=(\d+)/.exec(dev)?.[1] ?? 0);
    const buffers = Number(/buffers=(\d+)/.exec(dev)?.[1] ?? 0);
    const okLen = bufLen % 512 === 0 && bufLen <= 16 << 20;
    if (!okLen) notes.push(`buflen=${bufLen} isn't a multiple of 512 bytes; using the default USB transfer size.`);
    let rate = typeof s.rate === "number" ? s.rate : 2_400_000;
    if (rate > 3_200_000) {
      notes.push(`Rate ${rate} is more than an RTL-SDR can do; using 2.4 MSPS.`);
      rate = 2_400_000;
    }
    // (osmosdr's rtl=0: a dongle's index, counted from 0; a serial is longer, as 00000001.)
    const index = /^\d{1,2}$/.test(serial) ? Number(serial) : undefined;
    imported.push({
      type: "rtlsdr",
      serial: index === undefined ? serial : "",
      ...(index !== undefined && !address ? { deviceIndex: index } : {}),
      ...(address ? { address } : {}),
      centerHz: center,
      rateHz: rate,
      gainDb: gain ?? RTL_DEFAULT_GAIN_DB,
      agc,
      biasTee: /bias=1/.test(dev),
      ppm: Math.round(ppm),
      bufLen: okLen ? bufLen : 0,
      buffers: Math.min(buffers, 256),
      ...autoTune,
    });
  }
  const addedSources: number[] = [];
  if (!merge) {
    if (imported.length) {
      cfg.sources = imported;
      imported.forEach((src) => numberSource(cfg, src));
    }
    addedSources.push(...cfg.sources.keys());
  } else {
    for (const src of imported) {
      const dev = deviceOf(src);
      const same = dev === null ? undefined : cfg.sources.find((x) => deviceOf(x) === dev);
      if (same && same.centerHz === src.centerHz && same.rateHz === src.rateHz) continue;
      if (same) notes.push(`${dev!.replace(":", " ")} is already one of your radios, centred elsewhere: one device can't be both — change or remove one.`);
      addedSources.push(cfg.sources.push(src) - 1);
      numberSource(cfg, src);
    }
    if (imported.length > addedSources.length) notes.push(`${imported.length - addedSources.length} of its radios ${imported.length - addedSources.length === 1 ? "is" : "are"} already here.`);
  }
  // A system of this config already in `base` (merging): left as it is.
  const already: string[] = [];
  const existing = (sys: Record<string, unknown>, list: (System | Conventional)[], same: (x: System | Conventional) => boolean) => {
    if (!merge || typeof sys.shortName !== "string") return undefined;
    const name = sys.shortName.replace(/[^\w.-]/g, "");
    const x = list.find((y) => y.shortName === name && same(y));
    if (x) {
      already.push(x.shortName);
      systemNames.set(sys, x.shortName);
      if (!names.has(sys.shortName)) names.set(sys.shortName, x.shortName);
    }
    return x;
  };
  const mine: { recording?: RecordingOverride }[] = [];
  const p25 = systems.filter((x) => x.type === "p25" || x.type === "smartnet" || x.type === "dmr");
  const conv = systems.filter((x) => x.type === "conventional" || x.type === "conventionalP25" || x.type === "conventionalDMR");
  const skipped = systems.filter((x) => !p25.includes(x) && !conv.includes(x)).map((x) => `${String(x.shortName ?? "?")} (${String(x.type)})`);
  if (skipped.length) notes.push(`Skipped unsupported systems: ${skipped.join(", ")}.`);
  // Each conventional system is one here: its channels (listed, or its channel file), short name and rules.
  if (!merge) cfg.conventional = [];
  for (const sys of conv) {
    const mode: Channel["mode"] = sys.type === "conventionalP25" ? "p25" : sys.type === "conventionalDMR" ? "dmr" : "fm";
    if (existing(sys, cfg.conventional, (y) => (y as Conventional).channels.some((ch) => ch.mode === mode))) continue;
    const channels: Channel[] = [];
    if (Array.isArray(sys.channels)) {
      for (const f of sys.channels as unknown[]) if (typeof f === "number" && f > 0) channels.push({ freqHz: f, mode, name: "", enabled: true });
    }
    const x = newConventional(cfg, { shortName: typeof sys.shortName === "string" ? sys.shortName : undefined, ...(sys.enabled === false ? { enabled: false } : {}) });
    if (typeof sys.channelFile === "string" && sys.channelFile) {
      const csv = files[sys.channelFile];
      const read = csv === undefined ? null : parseChannelCsv(csv);
      if (!read || read.error) todo.push({ kind: "channels", system: x.shortName, file: sys.channelFile, had: channels.length });
      else {
        // A file with no Mode column is its system's kind.
        const moded = /(^|[,;\t])\s*"?mode"?\s*([,;\t]|$)/im.test(csv!.split(/\r?\n/, 1)[0] ?? "");
        channels.push(...read.channels.map((ch) => (moded ? ch : { ...ch, mode })));
      }
    }
    x.channels = channels;
    const own = trRecording(sys);
    if (Object.keys(own).length) x.recording = own;
    const units = trUnitNames(sys, files, x.shortName, todo);
    if (units.mode) x.unitNames = units.mode;
    if (units.rows) unitNames[x.shortName] = units.rows;
    cfg.conventional.push(x);
    mine.push(x);
    if (channels.length) todo.push({ kind: "squelch", system: x.shortName });
    systemNames.set(sys, x.shortName);
    if (typeof sys.shortName === "string" && !names.has(sys.shortName)) names.set(sys.shortName, x.shortName);
  }
  if (conv.length > 1) notes.push(`${conv.length} conventional systems imported, each with its own folder and channels.`);
  if (p25.length) {
    // Trunk Recorder's sites of one system: multiSite on, one multiSiteSystemName. Here they are
    // one system (named so), each a site named as Trunk Recorder named it; the first's talkgroup
    // file, unit names and rules are the system's.
    const groupOf = (sys: Record<string, unknown>) => (sys.multiSite === true && typeof sys.multiSiteSystemName === "string" ? sys.multiSiteSystemName.trim() : "");
    const members = new Map<string, number>();
    for (const sys of p25) if (groupOf(sys)) members.set(groupOf(sys), (members.get(groupOf(sys)) ?? 0) + 1);
    const made = new Map<string, System>();
    if (!merge) cfg.systems = [];
    for (const sys of p25) {
      const ccs = Array.isArray(sys.control_channels) ? (sys.control_channels as unknown[]) : [];
      const kind = sys.type === "smartnet" || sys.type === "dmr" ? sys.type : "p25";
      if (existing(sys, cfg.systems, (y) => (y as System).type === kind && (y as System).sites.some((x) => x.controlChannelsHz.some((f) => ccs.includes(f))))) continue;
      const ownName = typeof sys.shortName === "string" ? sys.shortName : "";
      const group = (members.get(groupOf(sys)) ?? 0) > 1 ? groupOf(sys) : "";
      const one = newSystem(cfg, {
        shortName: group || (ownName ? ownName : undefined),
        controlChannelsHz: ccs.filter((v): v is number => typeof v === "number"),
        modulation: sys.modulation === "qpsk" || sys.modulation === "fsk4" ? sys.modulation : "auto",
        ...(Object.keys(trRecording(sys)).length ? { recording: trRecording(sys) } : {}),
        ...(sys.type === "smartnet" ? smartnetImport(sys) : {}),
        // Trunk Recorder's defaultMode is global and only SmartNet's; here each SmartNet system has its own.
        ...(sys.type === "smartnet" && j.defaultMode === "analog" ? { defaultMode: "analog" as const } : {}),
        ...(sys.type === "dmr" ? dmrImport(sys) : {}),
      });
      if (group && ownName) one.sites[0].name = ownName.replace(/[^\w.-]/g, "");
      // A later site of a system already made here joins it.
      const x = (group && made.get(group)) || one;
      if (x === one) {
        cfg.systems.push(x);
        mine.push(x);
        if (group) made.set(group, x);
      } else {
        x.sites.push(one.sites[0]);
      }
      const site = x.sites.length - 1;
      systemNames.set(sys, x.shortName);
      if (ownName && !names.has(ownName)) names.set(ownName, x.shortName);
      if (typeof sys.talkgroupsFile === "string" && sys.talkgroupsFile) {
        const csv = files[sys.talkgroupsFile];
        const had = talkgroups[x.shortName];
        if (x !== one && had) {
          const rows = (t: Talkgroup[]) => JSON.stringify(t.map(({ origin: _, ...r }) => r));
          if (csv !== undefined && rows(readTalkgroupFile(csv).talkgroups) !== rows(had)) notes.push(`${ownName}'s talkgroup file wasn't used: ${x.shortName}'s sites share the first one's.`);
        } else if (csv === undefined) todo.push({ kind: "talkgroups", system: x.shortName, file: sys.talkgroupsFile });
        else talkgroups[x.shortName] = fromTrunkRecorder(readTalkgroupFile(csv).talkgroups, sys.talkgroupsFile);
      }
      if (sys.siteId !== undefined && sys.siteId !== null && sys.siteId !== "") todo.push({ kind: "siteLock", system: x.shortName, siteId: String(sys.siteId), site });
      if (x === one) {
        const units = trUnitNames(sys, files, x.shortName, todo);
        if (units.mode) x.unitNames = units.mode;
        if (units.rows) unitNames[x.shortName] = units.rows;
      }
    }
    const joined = [...made.values()].filter((x) => x.sites.length > 1);
    for (const x of joined) notes.push(`${x.shortName}: ${x.sites.length} sites (${x.sites.map((s) => siteNameOf(x, s)).join(", ")}), one system: a call heard on several is saved once.`);
    const apart = mine.filter((x): x is System => "sites" in x).length;
    if (apart > 1) notes.push(`${apart} systems imported, each with its own folder.`);
  }
  if (already.length) notes.push(`Already here, left as ${already.length === 1 ? "it is" : "they are"}: ${already.join(", ")}.`);
  const owners = merge ? mine : [...cfg.systems.map((x) => x as { recording?: RecordingOverride }), ...cfg.conventional];
  // An instance-level format is every system's that has none of its own (a system's own wins, as in Trunk Recorder).
  if (typeof j.filenameFormat === "string" && j.filenameFormat.trim()) {
    const top = j.filenameFormat.trim();
    if (!owners.length && !merge) cfg.recording.filenameFormat = top;
    for (const o of owners) if (o.recording?.filenameFormat === undefined) o.recording = { ...o.recording, filenameFormat: top };
  }
  if (merge) {
    // The Recording tab's settings stay; what this config sets the same is dropped, what it sets otherwise is its systems' own.
    const rec = cfg.recording as unknown as Record<string, unknown>;
    for (const o of owners) {
      for (const k of Object.keys(o.recording ?? {}) as (keyof RecordingOverride)[]) if (o.recording![k] === rec[k]) delete o.recording![k];
      if (o.recording && !Object.keys(o.recording).length) delete o.recording;
    }
    const differs = [
      typeof j.captureDir === "string" && j.captureDir !== cfg.recording.captureDir && "captureDir",
      typeof j.callTimeout === "number" && j.callTimeout !== cfg.recording.callTimeoutS && "callTimeout",
      typeof j.recordUUVCalls === "boolean" && j.recordUUVCalls !== cfg.recording.recordUnitToUnit && "recordUUVCalls",
      typeof j.archiveFilesOnFailure === "boolean" && j.archiveFilesOnFailure !== cfg.recording.archiveFilesOnFailure && "archiveFilesOnFailure",
    ].filter((k): k is string => !!k);
    if (differs.length) notes.push(`Its ${differs.join(", ")} ${differs.length === 1 ? "wasn't" : "weren't"} taken: your Recording settings stay.`);
  } else if (owners.length) {
    // A setting the same on every system there is the Recording tab's here; the rest stay each system's own.
    const keys = new Set(owners.flatMap((o) => Object.keys(o.recording ?? {}))) as Set<keyof RecordingOverride>;
    for (const k of keys) {
      const vals = owners.map((o) => o.recording?.[k]);
      if (vals.every((v) => v !== undefined && v === vals[0])) {
        (cfg.recording as unknown as Record<string, unknown>)[k] = vals[0];
        for (const o of owners) delete o.recording?.[k];
      }
    }
    for (const o of owners) if (o.recording && !Object.keys(o.recording).length) delete o.recording;
  }
  if (systems.some((x) => x.conversationMode === false)) notes.push("conversationMode off (one file per transmission) isn't supported: each call is one file.");
  const { plugins, other } = trPlugins(j, names, systemNames);
  if (other.length) todo.push({ kind: "plugins", names: other });
  const added = { sources: addedSources, systems: mine.map((o) => (o as System | Conventional).shortName) };
  if (merge) return { config: cfg, talkgroups, unitNames, notes, todo, plugins, added };
  if (typeof j.captureDir === "string") {
    // Trunk Recorder reads a relative one from the folder it's started in; the recorder takes full paths only.
    if (folderProblem(j.captureDir)) notes.push(`Its captureDir "${j.captureDir}" isn't a full path, so recordings go to ${cfg.recording.captureDir}: set the folder in Setup → Recording.`);
    else cfg.recording.captureDir = j.captureDir;
  }
  if (typeof j.callTimeout === "number") cfg.recording.callTimeoutS = j.callTimeout;
  if (typeof j.recordUUVCalls === "boolean") cfg.recording.recordUnitToUnit = j.recordUUVCalls;
  if (typeof j.archiveFilesOnFailure === "boolean") cfg.recording.archiveFilesOnFailure = j.archiveFilesOnFailure;
  // The log: Trunk Recorder's keys at the top (its talkgroupDisplayFormat is a system's: the first one's).
  const log: LogSettings = { ...defaultLog(), ...(cfg.log ?? {}) };
  const levels = ["trace", "debug", "info", "warning", "error", "fatal"];
  if (typeof j.logLevel === "string" && levels.includes(j.logLevel)) log.level = j.logLevel as LogSettings["level"];
  if (typeof j.consoleLog === "boolean") log.console = j.consoleLog;
  if (typeof j.logFile === "boolean") log.file = j.logFile;
  if (typeof j.logDir === "string") log.dir = j.logDir;
  if (typeof j.syslogFriendly === "boolean") log.syslogFriendly = j.syslogFriendly;
  if (typeof j.logColor === "string" && ["all", "console", "logfile", "none"].includes(j.logColor)) log.color = j.logColor;
  if (j.frequencyFormat === "exp" || j.frequencyFormat === "mhz" || j.frequencyFormat === "hz") log.frequencyFormat = j.frequencyFormat;
  if (typeof j.statusAsString === "boolean") log.statusAsString = j.statusAsString;
  if (typeof j.controlWarnRate === "number") log.controlWarnRatePerS = j.controlWarnRate;
  const tgFormat = systems.map((x) => x.talkgroupDisplayFormat).find((v) => v === "id" || v === "id_tag" || v === "tag_id");
  if (tgFormat) log.talkgroupDisplayFormat = tgFormat as LogSettings["talkgroupDisplayFormat"];
  if (log.file && log.dir && !log.dir.startsWith("/")) notes.push(`The log folder "${log.dir}" is now next to the config file.`);
  cfg.log = log;
  return { config: cfg, talkgroups, unitNames, notes, todo, plugins, added };
}
