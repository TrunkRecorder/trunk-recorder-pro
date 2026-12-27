// A system from the systems directory (trunkrecorder.pro/directory), into
// this recorder: its bundle (format "trp-system": its config, its named
// talkgroups, where it came from) arrives by a link (#import=<the bundle's
// URL>, from the directory's "Open in Trunk Recorder Pro") or as a file
// (Setup's Import…). Either way it's shown first: which sites, what to call
// it, and, if the config already has the system (the same directory record,
// identity, control channels or licenses), updating that one instead of adding
// it again. A system no one has shared comes known only by its licenses (no
// site to follow yet): the survey looks for it, marking the signals it finds
// on its licensed frequencies, and adding what it finds gives it them. A
// system with sites can be checked first: which of them can be heard here
// (the survey listens to their frequencies), the ones that can kept ticked.
// A RadioReference sites export (trs_sites_NNNN.csv) imports the same way,
// its kind of system chosen here, the sites far away left out; and so does a
// system RadioReference itself gives, asked with the user's login
// (radioReferenceBundle: its kind known, its talkgroups too, linked to it).

import { useEffect, useState, useSyncExternalStore } from "react";
import { Fig, Figs, Info } from "./charts.tsx";
import { fccPrimary, kindLabel, mhzCell, newSiteName, normalizeSite, normalizeSystem, sameSystem, SITE_FIELDS, SYSTEM_KINDS, trpBase, uniqueShortName, watchedChannels, type SystemInput } from "./config.ts";
import { findOnAir, heardSites, setTalkgroups, snapshot, updateConfig, useSelect } from "./controller.ts";
import { bundleSiteName, lookForBundle } from "./lookFor.ts";
import { cleanShortName } from "./fieldText.ts";
import { directoryOrigin, fromNow, nameSite } from "./origins.ts";
import { systemPage } from "./rrLinks.ts";
import { askTrp, findPlaces, type Place } from "./trpApi.ts";
import { cleanSiteName, freeSiteName, hzOf, sitesListed, smartnetFixedPlan } from "./rules.ts";
import { webUrl } from "./StoreParts.tsx";
import { Modal } from "./Identify.tsx";
import type { Config, OriginFrom, RadioReferenceSystem, Site, System, Talkgroup } from "./protocol.ts";
import { mergeTalkgroups, readTalkgroupFile, splitCsvLine } from "./talkgroups.ts";

export interface Bundle {
  format: "trp-system";
  v: 1;
  /** Where it came from: a directory (its address), a file (none), RadioReference (`radioReference`: its system's number there). */
  source: { directory: string; id: string; rev: number; url?: string; licensee?: string; radioReference?: number };
  system: SystemInput & { sites: Partial<Site>[] };
  talkgroupsCsv: string;
  /** Its talkgroups as rows (RadioReference's), instead of a file. */
  talkgroups?: Talkgroup[];
  /** Known only by its licenses: what kind they make it likely to be ("dmr", "analog"). A guess (parseBundle keeps it out of `system.type`): every kind is listened for. */
  likely?: string;
  /** What its source calls its kind of system ("Project 25 Phase II"). */
  kindWords?: string;
  /** Whether each site's control channels are a guess: its source marked none, so they're every frequency it has (siteChannels). Absent: none is. */
  controlGuessed?: boolean[];
  /** Where each site is (lat, lon), where known (a sites file says). */
  locations?: ([number, number] | null)[];
  /** Each site's frequencies by LCN (a sites file: by where they are in its row, from 1): asType. */
  byPosition?: Record<string, number>[];
  /** What its source says of each site's 800 MHz band plan (SmartNet's: asType). Absent: nothing. */
  bands?: { rebanded: boolean; splinter: boolean }[];
}

/** The page was opened to import a system (#import=…): the first-run guide waits. (Read as it loads: the import takes the link off.) */
export const ARRIVED_TO_IMPORT = typeof location !== "undefined" && location.hash.startsWith("#import=");

/**
 * A directory bundle, or null when `x` isn't one. Its kind of system is one this version knows, or left out (the import
 * asks): a system known only by its licenses has a guess of one instead (`likely`). A site's frequencies go where its kind uses them (placed).
 */
export function parseBundle(x: unknown): Bundle | null {
  const b = x as Partial<Bundle> | null;
  if (!b || typeof b !== "object" || b.format !== "trp-system" || b.v !== 1) return null;
  if (!b.system || typeof b.system !== "object" || !Array.isArray(b.system.sites) || !b.source?.id) return null;
  const { type: said, ...rest } = b.system;
  const type = typeof said === "string" && Object.hasOwn(SYSTEM_KINDS, said) ? said : undefined;
  const got: Bundle = { ...(b as Bundle), system: rest, talkgroupsCsv: typeof b.talkgroupsCsv === "string" ? b.talkgroupsCsv : "" };
  if (toFind(got)) return { ...got, likely: typeof said === "string" ? said : "" };
  return type ? { ...got, system: { ...rest, type, sites: rest.sites.map((x) => placed(x, type)) } } : got;
}

/**
 * A site's channels from RadioReference's list of its frequencies: those it marks as control channels, the rest as
 * voice channels. None marked: every one may be the control channel, a guess (Bundle.controlGuessed).
 */
function siteChannels(freqs: { hz: number; control: boolean }[]): { channels: Pick<Site, "controlChannelsHz" | "voiceChannelsHz">; guessed: boolean } {
  const of = (control: boolean) => freqs.filter((f) => f.control === control).map((f) => f.hz);
  const guessed = !freqs.some((f) => f.control);
  return { channels: guessed ? { controlChannelsHz: of(false), voiceChannelsHz: [] } : { controlChannelsHz: of(true), voiceChannelsHz: of(false) }, guessed };
}

/**
 * A RadioReference sites export (trs_sites_NNNN.csv: a site a row, its
 * frequencies, MHz, from the Frequencies column to the row's end, a `c`
 * marking a control channel, an `a` an alternate one) as a bundle: its sites, their control
 * channels (none marked: all of them; the rest as voice channels), RFSS,
 * site and NAC, and where they are. Its kind of system isn't in it: the
 * import asks. Null when `text` isn't one.
 *
 * RadioReference keeps an EDACS site's frequencies by LCN: the nth is LCN n,
 * an unused LCN below the highest a placeholder (0.0, shown as N/A: its
 * Database Administrator Handbook, "Logical Channel Numbering"). So each
 * frequency's place in the row is kept too, a cell that isn't a frequency
 * holding its place. A site named as of unconfirmed LCNs (the handbook keeps
 * those apart) gives none.
 */
export function sitesFileBundle(text: string, fileName: string): Bundle | null {
  const lines = text.replace(/^\uFEFF/, "").split(/\r?\n/).filter((l) => l.trim());
  if (lines.length < 2) return null;
  const head = splitCsvLine(lines[0]).map((h) => h.trim().toLowerCase());
  const col = (...names: string[]) => head.findIndex((h) => names.includes(h));
  const fcol = col("frequencies", "frequency", "freqs");
  if (fcol < 0) return null;
  const [cSite, cRfss, cNac, cName, cLat, cLon] = [col("site dec", "site", "site number"), col("rfss"), col("site nac", "nac"), col("description", "name", "site name"), col("lat", "latitude"), col("lon", "long", "longitude")];
  const sites: Partial<Site>[] = [];
  const locations: ([number, number] | null)[] = [];
  const byPosition: Record<string, number>[] = [];
  const controlGuessed: boolean[] = [];
  for (const line of lines.slice(1)) {
    const f = splitCsvLine(line).map((x) => x.trim());
    const get = (c: number) => (c >= 0 && f[c] ? f[c] : undefined);
    const freqs = f.slice(fcol).flatMap((v, k) => {
      const hz = /^\d+(\.\d+)?[ca]?$/i.test(v) && parseFloat(v) > 1 ? hzOf(parseFloat(v)) : undefined;
      return hz ? [{ hz: Math.round(hz / 50) * 50, control: /[ca]$/i.test(v), at: k + 1 }] : [];
    });
    if (!freqs.length) continue;
    byPosition.push(/unconfirmed/i.test(get(cName) ?? "") ? {} : Object.fromEntries(freqs.filter((x) => x.at <= 25).map((x) => [x.at, x.hz])));
    const { channels, guessed } = siteChannels(freqs);
    controlGuessed.push(guessed);
    const num = (c: number, radix = 10) => (get(c) && !isNaN(parseInt(get(c)!, radix)) ? parseInt(get(c)!, radix) : undefined);
    const expect = Object.fromEntries(Object.entries({ rfss: num(cRfss), site: num(cSite), nac: num(cNac, 16) }).filter(([, v]) => v !== undefined));
    sites.push({
      name: cleanSiteName([get(cSite), get(cName)].filter(Boolean).join(" ")) || undefined,
      ...channels,
      expect,
    });
    const [lat, lon] = [parseFloat(get(cLat) ?? ""), parseFloat(get(cLon) ?? "")];
    locations.push(isFinite(lat) && isFinite(lon) && (lat !== 0 || lon !== 0) ? [lat, lon] : null);
  }
  if (!sites.length) return null;
  const id = fileName.replace(/\.csv$/i, "");
  return { format: "trp-system", v: 1, source: { directory: "", id, rev: 0 }, system: { shortName: id.replace(/^trs_sites_/, "rr-"), sites }, talkgroupsCsv: "", controlGuessed, locations, byPosition };
}

/** Where each kind watches the frequencies a source doesn't mark as control channels: DMR's and NXDN's channels; an EDACS or LTR site's by LCN (Bundle.byPosition). The rest: voice channels. */
const WATCHED: Partial<Record<System["type"], (rest: number[], lcns: Record<string, number>) => Partial<Site>>> = {
  dmr: (rest) => ({ dmrChannelsHz: rest }),
  nxdn: (rest) => ({ nxdnChannelsHz: rest }),
  edacs: (_, lcns) => ({ lcnTableHz: lcns }),
  ltr: (_, lcns) => ({ lcnTableHz: lcns }),
};

/**
 * A site as its source lists it (its control channels, the others as voice channels), its others where a system of kind
 * `type` watches them. One that says which it watches is as it is.
 */
function placed(x: Partial<Site>, type: System["type"], lcns: Record<string, number> = {}): Partial<Site> {
  if (watchedChannels({ type }, x as Site).length) return x;
  const cc = new Set(x.controlChannelsHz ?? []);
  const watched = WATCHED[type]?.((x.voiceChannelsHz ?? []).filter((f) => !cc.has(f)), lcns);
  return watched ? { ...x, ...watched, voiceChannelsHz: [] } : x;
}

/**
 * A bundle's system as `type`, for one whose kind its source said apart from its sites (RadioReference), or not at all
 * (a sites file): its sites keep their site lock only as P25 (its other kinds' numbers aren't what their air says), their
 * other frequencies go where that kind is watched on them (WATCHED), and a SmartNet site gets its band's plan.
 */
export function asType(b: Bundle, type: NonNullable<SystemInput["type"]>): Bundle {
  if (b.system.type || toFind(b)) return b;
  const site = (x: Partial<Site>, k: number): Partial<Site> => {
    if (type === "p25") return x;
    const plan = type === "smartnet" ? smartnetFixedPlan(x.controlChannelsHz ?? [], !!b.bands?.[k]?.rebanded, !!b.bands?.[k]?.splinter) : undefined;
    return { ...placed(x, type, b.byPosition?.[k]), expect: {}, ...(plan ? { bandplan: plan } : {}) };
  };
  return { ...b, system: { ...b.system, type, sites: b.system.sites.map(site) } };
}

/**
 * A system RadioReference gives (radioReferenceSystem) as a bundle: its sites
 * with frequencies, their control channels (none marked: all of them; the rest
 * as voice channels), P25's identity (RFSS, site, NAC; System ID and WACN when
 * it has one), where they are, each frequency's LCN; its talkgroups; and its
 * link to RadioReference. Of the kind it is (asType, and NXDN's type); a kind this recorder doesn't know it by is left for the import to ask.
 */
export function radioReferenceBundle(rr: RadioReferenceSystem): Bundle {
  const one = rr.sysIds.length === 1 ? rr.sysIds[0] : null;
  const rrSites = rr.sites.filter((s) => s.freqs.length);
  const sites: Partial<Site>[] = rrSites.map((s) => {
    const name = cleanSiteName(s.name);
    const expect = Object.fromEntries(Object.entries({ rfss: s.rfss, site: s.site, nac: s.nac, sysId: one?.sysId, wacn: one?.wacn }).filter(([, v]) => v !== null && v !== undefined));
    return { ...(name ? { name } : {}), ...siteChannels(s.freqs).channels, expect };
  });
  const b: Bundle = {
    format: "trp-system",
    v: 1,
    source: { directory: "", id: `rr-${rr.sid}`, rev: 0, url: systemPage(rr.sid), radioReference: rr.sid },
    system: { name: rr.name || undefined, shortName: rr.name || `rr-${rr.sid}`, radioReference: { sid: rr.sid }, ...(rr.nxdnType ? { nxdnType: rr.nxdnType } : {}), sites },
    talkgroupsCsv: "",
    talkgroups: rr.talkgroups,
    ...(rr.rrType ? { kindWords: rr.rrType } : {}),
    controlGuessed: rrSites.map((s) => siteChannels(s.freqs).guessed),
    locations: rrSites.map((s) => (s.lat !== null && s.lon !== null ? [s.lat, s.lon] : null)),
    byPosition: rrSites.map((s) => Object.fromEntries(s.freqs.filter((f) => f.lcn).map((f) => [f.lcn, f.hz]))),
    bands: rrSites.map(({ rebanded, splinter }) => ({ rebanded, splinter })),
  };
  return rr.kind ? asType(b, rr.kind) : b;
}

/** How far apart two places are, miles (haversine). */
export function miles(a: [number, number], b: [number, number]): number {
  const r = Math.PI / 180;
  const h = Math.sin(((b[0] - a[0]) * r) / 2) ** 2 + Math.cos(a[0] * r) * Math.cos(b[0] * r) * Math.sin(((b[1] - a[1]) * r) / 2) ** 2;
  return 2 * 3958.8 * Math.asin(Math.sqrt(h));
}

/** A system known only by its licenses (no one has shared it): no site to follow yet, its licensed frequencies to find it by. */
export const toFind = (b: Bundle) => !b.system.sites.length && Object.keys(b.system.fcc ?? {}).length > 0;

/** The bundle's URL a link asks to import (#import=<the URL>). */
export function importUrl(hash: string): string | null {
  const m = /^#import=([^&]+)/.exec(hash);
  const url = m && decodeURIComponent(m[1]);
  return url && /^https?:\/\//.test(url) ? url : null;
}

/**
 * The system in `c` that is the bundle's (to update, not add again): by its
 * directory record, else by identity (sameSystem: the same WACN and System
 * ID) or a control channel in common, of the same type; else, known only by
 * its licenses, one with its call sign. -1: none.
 */
export function findExisting(c: Config, b: Bundle): number {
  const rr = b.source.radioReference;
  const byLink = c.systems.findIndex((s) => (rr ? s.radioReference?.sid === rr : s.directory?.id === b.source.id));
  if (byLink >= 0) return byLink;
  const ids = b.system.sites.map((s) => s.expect ?? {});
  const ccs = new Set(b.system.sites.flatMap((s) => s.controlChannelsHz ?? []));
  const same = c.systems.findIndex((s) => s.type === b.system.type && s.sites.some((x) => ids.some((id) => sameSystem(x.expect, id)) || x.controlChannelsHz.some((f) => ccs.has(f))));
  if (same >= 0 || !toFind(b)) return same;
  const calls = new Set(Object.values(b.system.fcc ?? {}).map((l) => l.callSign));
  return c.systems.findIndex((s) => Object.values(s.fcc ?? {}).some((l) => calls.has(l.callSign)));
}

/** A short name for the bundle's system none in `c` has, from its own, else its name. */
export const bundleShortName = (c: Config, b: Bundle): string =>
  uniqueShortName(c, (b.system.shortName || b.system.name || "").toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "system");

/** The bundle's talkgroups (its talkgroup file, read). */
const bundleTalkgroups = (b: Bundle): Talkgroup[] => b.talkgroups ?? (b.talkgroupsCsv.trim() ? readTalkgroupFile(b.talkgroupsCsv).talkgroups : []);

/** Where the bundle's names (its talkgroups', its sites') came from: its directory (by its host), else the file it was read from. */
function bundleOrigin(b: Bundle): OriginFrom {
  if (b.source.radioReference) return { kind: "radioReference", name: `RadioReference system ${b.source.radioReference}` };
  if (!b.source.directory) return { kind: "file", name: b.source.id };
  return directoryOrigin(b.source.directory);
}

/**
 * What of a bundle's system an import takes: what describes the system on the air, as the dialog shows it (its name,
 * kind, licenses, directory link; its sites, their channels and identity). A bundle comes from whatever URL a link
 * names (#import=…), so nothing else it carries (plugins' settings, sharing, keys, recording rules, radios, settings
 * this version doesn't know) is added unseen.
 */
const BUNDLE_SYSTEM_KEYS: readonly string[] = ["shortName", "name", "type", "fcc", "directory", "radioReference", "nxdnType", "defaultMode"];
const only = <T extends object>(x: T, keys: readonly string[]): Partial<T> => Object.fromEntries(Object.entries(x).filter(([k]) => keys.includes(k))) as Partial<T>;
/** A bundle's site, its radio description alone. */
export const bundleSite = (x: Partial<Site>): Partial<Site> => only(x, SITE_FIELDS);
/** A bundle's system, its radio description alone (BUNDLE_SYSTEM_KEYS). */
export const bundleSystem = (s: Bundle["system"]): Bundle["system"] => ({ ...only(s, BUNDLE_SYSTEM_KEYS), sites: s.sites.map(bundleSite) });

/**
 * The bundle's site `k` as a new site of `sys` (in `c`, or about to be), named as its source names it (whatever else the
 * bundle says of who did): two may have been given one name, or another system's here.
 */
function newSiteFrom(b: Bundle, k: number, c: Config, sys: System): Site {
  const { name, nameOrigin: _, ...theirs } = bundleSite(b.system.sites[k]);
  const site = normalizeSite(theirs, sys);
  const want = freeSiteName(c, sys, name ?? "");
  if (want) nameSite(site, want, fromNow(bundleOrigin(b)));
  else if (sys.sites.length) nameSite(site, newSiteName(c, sys, theirs.expect), undefined);
  return site;
}

/** Add the bundle's system (these sites of it) as `shortName`, with its talkgroups. */
export function addSystem(b: Bundle, shortName: string, sites: number[], talkgroups: Record<string, Talkgroup[]>): void {
  updateConfig((x) => {
    const sys = normalizeSystem({ ...bundleSystem(b.system), shortName, enabled: true, sites: [] });
    for (const k of b.system.sites.keys()) if (sites.includes(k)) sys.sites.push(newSiteFrom(b, k, x, sys));
    x.systems.push(sys);
  });
  const theirs = bundleTalkgroups(b);
  if (theirs.length) setTalkgroups(shortName, mergeTalkgroups(talkgroups[shortName] ?? [], theirs).talkgroups, bundleOrigin(b));
}

/**
 * Which of system `sys`'s sites, by place, each of the bundle's is (null: one it doesn't have), as the recorder tells
 * (sitesListed), by what its sites say on the air too. A guessed control channel is one of a site's frequencies like the others.
 */
export function sitesHad(sys: System, b: Bundle): (number | null)[] {
  return sitesListed(
    sys,
    heardSites(),
    b.system.sites.map((x, k) => {
      const [marked, guessed] = b.controlGuessed?.[k] ? [[], x.controlChannelsHz ?? []] : [x.controlChannelsHz ?? [], []];
      const others = [...guessed, ...(x.voiceChannelsHz ?? []), ...watchedChannels({ type: sys.type }, x as Site)];
      return { directoryId: x.directoryId ?? "", expect: x.expect ?? {}, controlChannelsHz: marked, unmarkedHz: others };
    }),
  );
}

/**
 * The sites ticked first of a RadioReference system's. It lists every site there is, a whole
 * state's for some: the ones you have, or the only one; the rest are yours to pick.
 */
export function sitesTicked(b: Bundle, c: Config | null): number[] {
  const i = c ? findExisting(c, b) : -1;
  const all = b.system.sites.map((_, k) => k);
  if (all.length === 1 || i < 0) return all.length === 1 ? all : [];
  const had = sitesHad(c!.systems[i], b);
  return all.filter((k) => had[k] !== null);
}

/** Show a RadioReference system's import, its sites to pick (sitesTicked). */
export function openRadioReference(rr: RadioReferenceSystem): void {
  const b = radioReferenceBundle(rr);
  openImport(b, sitesTicked(b, snapshot().config));
}

/**
 * Give site `have` of a `type` system the channels of `n` it lacks: control channels `n`'s source says are, the others
 * as voice channels (radios are placed over them, nothing listens to one). A `guessed` control channel is one of the others.
 */
function addChannels(have: Site, n: Partial<Site>, type: System["type"], guessed: boolean): void {
  const theirs = n.controlChannelsHz ?? [];
  if (!guessed) have.controlChannelsHz = [...new Set([...have.controlChannelsHz, ...theirs])];
  const watched = (x: Partial<Site>) => watchedChannels({ type }, x as Site);
  const had = new Set([...have.controlChannelsHz, ...watched(have)]);
  const others = [...(guessed ? theirs : []), ...(n.voiceChannelsHz ?? []), ...watched(n)].filter((f) => !had.has(f));
  have.voiceChannelsHz = [...new Set([...have.voiceChannelsHz, ...others])];
}

/** Give DMR or NXDN site `have` the channel numbers and colour code of `n` it lacks: not one for a frequency it numbers itself. (EDACS and LTR sites listen to all their table has.) */
function addNumbers(have: Site, n: Partial<Site>, type: System["type"]): void {
  if (type !== "dmr" && type !== "nxdn") return;
  const own = have.lcnTableHz ?? {};
  const numbered = new Set(Object.values(own));
  const more = Object.entries(n.lcnTableHz ?? {}).filter(([k, hz]) => !(k in own) && !numbered.has(hz));
  if (more.length) have.lcnTableHz = { ...own, ...Object.fromEntries(more) };
  if (type === "dmr" && n.colorCode != null) have.colorCode ??= n.colorCode;
}

/**
 * Update system `i` of the config with the bundle's: its directory link,
 * these sites (a site it has: sitesHad, gets the
 * link and any channels and channel numbers it lacks: addChannels, addNumbers; others are added), licenses and talkgroups
 * it lacks. Nothing of the user's is replaced. Returns the talkgroups added; null: they're the recorder's to update
 * (trunk_core's merge_rows, by Update now and Keep updated), the system being linked to this one of RadioReference's already.
 */
export function updateSystem(b: Bundle, i: number, sites: number[], talkgroups: Record<string, Talkgroup[]>): number | null {
  let shortName = "";
  let linked = false;
  updateConfig((x) => {
    const s = x.systems[i];
    shortName = s.shortName;
    if (b.source.directory) s.directory = { id: b.system.directory?.id ?? b.source.id };
    linked = !!b.source.radioReference && s.radioReference?.sid === b.source.radioReference;
    if (b.source.radioReference && !linked) s.radioReference = { sid: b.source.radioReference };
    if (!s.name && b.system.name) s.name = b.system.name;
    const had = sitesHad(s, b);
    for (const k of sites) {
      const n = b.system.sites[k];
      const at = had[k];
      if (at !== null) {
        const have = s.sites[at];
        if (n.directoryId) have.directoryId = n.directoryId;
        addChannels(have, n, s.type, !!b.controlGuessed?.[k]);
        addNumbers(have, n, s.type);
        have.expect = { ...(n.expect ?? {}), ...have.expect };
      } else {
        s.sites.push(newSiteFrom(b, k, x, s));
      }
    }
    for (const [k, v] of Object.entries(b.system.fcc ?? {})) {
      s.fcc ??= {};
      s.fcc[k] ??= v;
    }
  });
  if (linked) return null;
  const m = mergeTalkgroups(talkgroups[shortName] ?? [], bundleTalkgroups(b));
  if (m.added) setTalkgroups(shortName, m.talkgroups, bundleOrigin(b));
  return m.added;
}

// ── what's being imported (one at a time), for the dialog ──────────────────────

type Pending = { state: "loading"; url: string } | { state: "ready"; bundle: Bundle; sites?: number[] } | { state: "failed"; why: string } | null;
let pending: Pending = null;
const listeners = new Set<() => void>();
const setPending = (p: Pending) => ((pending = p), listeners.forEach((f) => f()));

/** Show the bundle's import (`sites`: these of its sites ticked; absent: all). */
export function openImport(bundle: Bundle, sites?: number[]): void {
  setPending({ state: "ready", bundle, sites });
}

/** Fetch a bundle from `url`, then show its import. */
export async function openImportUrl(url: string): Promise<void> {
  setPending({ state: "loading", url });
  try {
    const got = await askTrp<unknown>(url, "The directory lookup failed");
    if (got === null) throw new Error("The directory has no such system.");
    const b = parseBundle(got);
    if (!b) throw new Error("That isn't a system from the directory.");
    setPending({ state: "ready", bundle: b });
  } catch (e) {
    setPending({ state: "failed", why: (e as Error).message });
  }
}

/** The import dialog, when there is one; and a link's import (#import=…), once the config has come. Mounted once, at the app's root. */
export function DirectoryImport() {
  const p = useSyncExternalStore(
    (f) => (listeners.add(f), () => void listeners.delete(f)),
    () => pending,
    () => null,
  );
  const ready = useSelect((s) => !!s.config);
  useEffect(() => {
    if (!ready || typeof location === "undefined") return;
    const url = importUrl(location.hash);
    if (!url) return;
    history.replaceState(null, "", location.pathname + location.search);
    void openImportUrl(url);
  }, [ready]);
  if (!p) return null;
  const close = () => setPending(null);
  if (p.state === "loading")
    return (
      <Modal title="Import from the directory" onClose={close}>
        <p className="muted">Getting it from the directory…</p>
      </Modal>
    );
  if (p.state === "failed")
    return (
      <Modal title="Import from the directory" onClose={close}>
        <div className="banner bad small">{p.why}</div>
        <div className="row">
          <span className="spacer" />
          <button className="btn" onClick={close}>
            Close
          </button>
        </div>
      </Modal>
    );
  return <ImportDialog bundle={p.bundle} sites={p.sites} onClose={close} />;
}

/** FCC licensees are in capitals: "DISTRICT OF COLUMBIA" → "District of Columbia". */
const titleCase = (s: string) => (s !== s.toUpperCase() ? s : s.toLowerCase().replace(/\b([a-z])([a-z']*)/g, (w, a: string, r: string, i: number) => (i > 0 && ["of", "and", "the", "for", "in", "on", "at", "to"].includes(w) ? w : a.toUpperCase() + r)));
/** What a bundle's system is called: its name, else who holds its licenses. */
export const nameOf = (b: Bundle) => b.system.name || (b.source.licensee ? titleCase(b.source.licensee) : "") || b.system.shortName || "a system";

export function ImportDialog(props: { bundle: Bundle; sites?: number[]; onClose: () => void }) {
  const s = useSelect((x) => ({ config: x.config, talkgroups: x.talkgroups }));
  const c = s.config;
  // A sites file doesn't say what kind of system it is.
  const [kind, setKind] = useState<NonNullable<SystemInput["type"]>>(props.bundle.system.type ?? "p25");
  const b = asType(props.bundle, kind);
  const [sites, setSites] = useState<number[]>(() => props.sites ?? b.system.sites.map((_, k) => k));
  const same = c ? findExisting(c, b) : -1;
  const [mode, setMode] = useState<"update" | "add">(same >= 0 ? "update" : "add");
  const [name, setName] = useState(() => (c ? bundleShortName(c, b) : "system"));
  const [done, setDone] = useState<string | null>(null);
  const find = toFind(b);
  if (!c) return null;
  const tgCount = bundleTalkgroups(b).length;
  const licenses = Object.keys(b.system.fcc ?? {}).length;
  const taken = [...c.systems, ...c.conventional].some((x) => x.shortName === name);
  const existing: System | undefined = same >= 0 ? c.systems[same] : undefined;
  const had = existing ? sitesHad(existing, b) : [];
  const rr = props.bundle.source.radioReference;
  // (Linked to it already: its talkgroups are the recorder's to update.)
  const linked = !!rr && existing?.radioReference?.sid === rr;
  const fromFile = !props.bundle.source.directory && !rr;
  const look = (only?: number[]) => {
    const why = findOnAir(lookForBundle(b, nameOf(b), only));
    return why ? setDone(`${why} The survey is in Setup → Systems, looking for it when you scan.`) : props.onClose();
  };
  const go = () => {
    if (find && mode === "add") return look();
    if (mode === "update" && existing) {
      const added = updateSystem(b, same, sites, s.talkgroups);
      setDone(
        added === null
          ? `Updated ${existing.shortName}: the sites it lacked. Its card's Update now takes RadioReference's talkgroups.`
          : `Updated ${existing.shortName}: its ${fromFile ? "" : rr ? "RadioReference link, the " : "directory link, the "}sites and licenses it lacked, and ${added} talkgroup${added === 1 ? "" : "s"} it didn't have.`,
      );
    } else {
      addSystem(b, name, sites, s.talkgroups);
      setDone(`Added ${name}${tgCount ? `, with ${tgCount} talkgroup${tgCount === 1 ? "" : "s"}` : ""}. Setup → Systems has it; the to-do list says if no radio covers its frequencies yet.`);
    }
  };
  // Where it came from, linked only as a web address: a bundle's URL is its own to say.
  const from = webUrl(b.source.url ?? `${b.source.directory}/systems/${b.source.id}`);
  const source = fromFile ? (
    <>{`${props.bundle.source.id}.csv`}</>
  ) : rr && from ? (
    <a href={from} target="_blank" rel="noreferrer">
      RadioReference system {rr} ↗
    </a>
  ) : from ? (
    <a href={from} target="_blank" rel="noreferrer">
      the directory
    </a>
  ) : (
    <>the directory</>
  );
  return (
    <Modal title={`${find ? "Find" : "Import"} ${fromFile ? `${props.bundle.source.id}.csv` : nameOf(b)}`} onClose={props.onClose}>
      {done ? (
        <>
          <p>{done}</p>
          <div className="row">
            <span className="spacer" />
            <button className="btn primary" onClick={props.onClose}>
              Done
            </button>
          </div>
        </>
      ) : (
        <>
          {find ? (
            <>
              <div className="row">
                <Figs inline items={[{ k: "Call sign", v: fccPrimary(b.system.fcc, [])?.callSign || "—" }, { k: "Licensed", v: licenses, u: licenses === 1 ? "frequency" : "frequencies" }]} />
                <span className="small muted">from {source}</span>
              </div>
              <p>
                Not shared yet: the survey finds its control channel{" "}
                <Info>
                  All that's known is its licenses, and they don't say which frequency is its control channel. The survey listens to these frequencies, the signals on
                  them are marked as its own, and the control channel it hears sets it up.
                </Info>
              </p>
            </>
          ) : (
          <div className="row">
            <Figs
              inline
              items={[
                { k: "Type", v: fromFile ? "RadioReference sites" : b.system.type ? kindLabel(b.system.type) : (props.bundle.kindWords ?? "—"), title: props.bundle.kindWords },
                { k: "Sites", v: b.system.sites.length },
                !fromFile && { k: "Talkgroups", v: tgCount, title: "Named talkgroups" },
                licenses > 0 && { k: "FCC licenses", v: licenses },
              ]}
            />
            <span className="small muted">
              from {source}
              {!fromFile && !rr && ` (version ${b.source.rev})`}
            </span>
          </div>
          )}
          {!find && !props.bundle.system.type && (
            <label className="field">
              <span className="field-label">Kind of system</span>
              <select value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}>
                {Object.entries(SYSTEM_KINDS).map(([k, { label }]) => (
                  <option key={k} value={k}>
                    {label}
                  </option>
                ))}
              </select>
              <span className="field-hint">{props.bundle.kindWords ? `RadioReference calls it ${props.bundle.kindWords}` : kind === "edacs" || kind === "ltr" ? "LCNs: each frequency's place in the file — check them against RadioReference" : "As RadioReference lists it"}</span>
            </label>
          )}
          {!find && b.locations?.some(Boolean) && <Near b={b} onPick={setSites} />}
          {!find && (
          <fieldset className="stack">
            <legend className="small">
              Sites <Fig v={`${sites.length}/${b.system.sites.length}`} u="ticked" />
            </legend>
            {b.system.sites.length > 1 && (
              <div className="row">
                <button type="button" className="btn ghost small" onClick={() => setSites(b.system.sites.map((_, k) => k))}>
                  All
                </button>
                <button type="button" className="btn ghost small" onClick={() => setSites([])}>
                  None
                </button>
              </div>
            )}
            {b.system.sites.map((x, k) => (
              <label key={k} className="toggle small">
                <input type="checkbox" checked={sites.includes(k)} onChange={(e) => setSites(e.target.checked ? [...sites, k] : sites.filter((y) => y !== k))} />
                <span>
                  {bundleSiteName(x, k)} · <span className="mono">{(x.controlChannelsHz ?? []).map(mhzCell).join(", ")}</span> MHz
                  {mode === "update" && existing && had[k] !== null && <span className="chip">You have it</span>}
                </span>
              </label>
            ))}
          </fieldset>
          )}
          {existing && (
            <fieldset className="stack">
              <legend className="small">You have it already: {existing.shortName}</legend>
              <label className="toggle small">
                <input type="radio" name="import-mode" checked={mode === "update"} onChange={() => setMode("update")} />
                Update {existing.shortName}{" "}
                <span className="muted">· adds missing {find ? "licenses" : linked ? "sites" : "sites, licenses, talkgroups"}; replaces nothing</span>
              </label>
              <label className="toggle small">
                <input type="radio" name="import-mode" checked={mode === "add"} onChange={() => setMode("add")} />
                {find ? "Find it on the air as another system" : "Add it as another system"}
              </label>
            </fieldset>
          )}
          {mode === "add" && !find && (
            <label className="field">
              <span className="field-label">Short name</span>
              <input className="search" value={name} onChange={(e) => setName(cleanShortName(e.target.value))} />
              <span className="field-hint">{taken ? "Already used: each needs its own" : "Its calls' folder; plugins know it by it"}</span>
            </label>
          )}
          <div className="row">
            <span className="spacer" />
            <button className="btn ghost" onClick={props.onClose}>
              Cancel
            </button>
            {!find && (
              <button className="btn" disabled={!sites.length} onClick={() => look(sites)} title="Not sure which sites reach you? The survey listens to each ticked site's control channels and keeps the ones it hears ticked">
                Check which I can hear
              </button>
            )}
            <button className="btn primary" disabled={!find && (!sites.length || (mode === "add" && (!name || taken)))} onClick={go}>
              {mode === "update" && existing ? `Update ${existing.shortName}` : find ? "Start the survey" : "Add it"}
            </button>
          </div>
        </>
      )}
    </Modal>
  );
}

/** Only the sites within some miles of a place (a city, a ZIP code: the directory's place search). */
function Near(props: { b: Bundle; onPick: (sites: number[]) => void }) {
  const [q, setQ] = useState("");
  const [within, setWithin] = useState(40);
  const [note, setNote] = useState<React.ReactNode>(null);
  const pick = async () => {
    let at: Place | undefined;
    try {
      [at] = await findPlaces(trpBase(snapshot().config), q.trim());
    } catch (e) {
      return setNote((e as Error).message);
    }
    if (!at) return setNote("No such place");
    const locs = props.b.locations ?? [];
    const near = props.b.system.sites.map((_, k) => k).filter((k) => locs[k] && miles([at.lat, at.lon], locs[k]!) <= within);
    props.onPick(near);
    setNote(
      <>
        <Fig v={`${near.length}/${props.b.system.sites.length}`} u="sites" /> within {within} mi of {at.name}, {at.state}
      </>,
    );
  };
  return (
    <div className="stack">
      <div className="row">
        <input className="search" placeholder="Near: a city or ZIP code" value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === "Enter" && void pick()} aria-label="Near" />
        <label className="row small">
          within
          <input type="number" min={1} max={500} value={within} onChange={(e) => setWithin(Math.max(1, Number(e.target.value) || 40))} style={{ width: "5em" }} aria-label="Miles" />
          miles
        </label>
        <button className="btn small" disabled={!q.trim()} onClick={() => void pick()}>
          Tick those
        </button>
      </div>
      {note && <span className="small muted">{note}</span>}
    </div>
  );
}
