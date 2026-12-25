// What the survey looks for: a system from the directory (by its sites, or,
// no one having shared it, only its licenses), a RadioReference sites file,
// or a system set up already. The survey scans just its frequencies, marks
// the signals on its licenses, and judges each of its sites by what its
// frequencies showed (the recorder's trunk_core::sitecheck): which of them
// can be heard here.

import { siteNameOf, SYSTEM_KINDS, watchedChannels } from "./config.ts";
import type { Bundle } from "./directoryImport.tsx";
import type { FccLicenses, Site, SiteIdentity, System } from "./protocol.ts";

/** One site to check: the frequencies it is checked on, and what it says about itself. */
export interface LookSite {
  /** Which of its bundle's (or system's) sites. */
  index: number;
  label: string;
  freqsHz: number[];
  expect: SiteIdentity;
  colorCode?: number;
}

export interface LookingFor {
  /** What it's called. */
  name: string;
  /** Its kind, where that's known (a license's is a guess, so every kind is listened for: null). */
  type: System["type"] | null;
  /** How long each frequency is listened to when no other time is chosen, s. */
  listenS: number;
  /** Its licenses by frequency: the signals on them are marked as its own. Null: none known. */
  fcc: FccLicenses | null;
  /** Its sites (none: known only by its licenses, which are scanned instead). */
  sites: LookSite[];
  /** Where it came from: a bundle to import (the directory's, or a sites file's), or the system set up already (its short name). */
  bundle: Bundle | null;
  system: string | null;
}

/** The frequencies a site is checked on: its control channels; one without (DMR Capacity Plus, EDACS with a channel list only) its channels. */
export function siteChecked(sys: Pick<System, "type">, x: Partial<Site>): number[] {
  const cc = x.controlChannelsHz ?? [];
  return cc.length ? cc : watchedChannels(sys, { dmrChannelsHz: [], nxdnChannelsHz: [], lcnTableHz: {}, ...x } as Site);
}

const lookSite = (sys: Pick<System, "type">, x: Partial<Site>, index: number, label: string): LookSite => ({
  index,
  label,
  freqsHz: siteChecked(sys, x),
  expect: x.expect ?? {},
  ...(x.colorCode != null ? { colorCode: x.colorCode } : {}),
});

/** A bundle's site's name: its own, else its identity's, else its place. */
export const bundleSiteName = (x: Partial<Site>, k: number) => x.name || (x.expect?.rfss != null ? `Site ${x.expect.rfss}-${x.expect.site}` : `Site ${k + 1}`);

/** Looking for a bundle's system: its sites (`only`: these of them), else its licensed frequencies. */
export function lookForBundle(b: Bundle, name: string, only?: number[]): LookingFor {
  const sys = { type: b.system.type ?? "p25" };
  const type = b.system.type ?? null;
  const sites = b.system.sites.map((x, k) => ({ x, k })).filter(({ k }) => !only || only.includes(k));
  return {
    name,
    type,
    listenS: type ? SYSTEM_KINDS[type].listenS : licenseListenS(b.likely),
    fcc: Object.keys(b.system.fcc ?? {}).length ? b.system.fcc! : null,
    sites: sites.map(({ x, k }) => lookSite(sys, x, k, bundleSiteName(x, k))).filter((s) => s.freqsHz.length > 0),
    bundle: b,
    system: null,
  };
}

/** Looking for a system set up already: which of its sites can be heard here. */
export function lookForSystem(sys: System): LookingFor {
  return {
    name: sys.name?.trim() || sys.shortName,
    type: sys.type,
    listenS: SYSTEM_KINDS[sys.type].listenS,
    fcc: Object.keys(sys.fcc ?? {}).length ? sys.fcc! : null,
    sites: sys.sites.map((x, k) => lookSite(sys, x, k, siteNameOf(sys, x))).filter((s) => s.freqsHz.length > 0),
    bundle: null,
    system: sys.shortName,
  };
}

/**
 * How long a licensed frequency is listened to, s, for a system its license makes `likely`: as long as the slowest kind
 * it may be needs. Analog FM alone is SmartNet, EDACS or LTR; a digital one may be any (a license lists more than is used).
 */
function licenseListenS(likely: string | undefined): number {
  const kinds: System["type"][] = likely === "analog" ? ["smartnet", "edacs", "ltr"] : (Object.keys(SYSTEM_KINDS) as System["type"][]);
  return Math.max(...kinds.map((k) => SYSTEM_KINDS[k].listenS));
}

/** What surveyStart says to look for: its sites' frequencies, else its licensed ones. */
export function lookForMessage(l: LookingFor, listenS: number = l.listenS) {
  const licensed = !l.sites.length;
  const freqsHz = !licensed ? [] : Object.keys(l.fcc ?? {}).map(Number);
  const sites = l.sites.map(({ label, freqsHz, expect, colorCode }) => ({ label, freqsHz, expect, ...(colorCode != null ? { colorCode } : {}) }));
  return { freqsHz, sites, ...(l.type ? { type: l.type } : {}), listenS, ...(licensed ? { untilFound: true } : {}) };
}

/** Every frequency it scans. */
export const lookedFreqs = (l: LookingFor) => [...new Set(l.sites.length ? l.sites.flatMap((s) => s.freqsHz) : Object.keys(l.fcc ?? {}).map(Number))];
