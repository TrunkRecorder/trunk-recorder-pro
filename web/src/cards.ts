// Card keys: what this page knows a config entry by (a source, system, site,
// conventional system or channel), as edits clone the config and the
// recorder's copy of it comes back. Setup keys its cards (open or not) and a
// channel table its rows by them; what a choice sets aside is kept under them
// (setAside.ts). Kept on the entry, in this browser only: never sent.
import { siteNameOf } from "./config.ts";
import type { Channel, Config, Conventional, Site, Source, System } from "./protocol.ts";

/** Where a config entry keeps its card key. */
export const CARD = "_card";

/** The card key `x` has, if it's been given one. */
export const cardOf = (x: object): string | undefined => {
  const k = (x as Record<string, unknown>)[CARD];
  return typeof k === "string" ? k : undefined;
};

/**
 * A config entry's card key (one of `among`): Setup's card for it, open or
 * not, stays its own as other entries come and go and as it is renamed. Taken
 * from `seed` (what it is now: a system's short name, a source's position) the
 * first time it's asked for, so a reload finds the same cards open; kept on
 * the entry, which edits copy.
 */
export function cardKey(x: object, seed: string, among: readonly object[]): string {
  const had = cardOf(x);
  if (had !== undefined) return had;
  const taken = (k: string) => among.some((y) => y !== x && cardOf(y) === k);
  let key = seed;
  for (let n = 2; taken(key); n++) key = `${seed}#${n}`;
  (x as Record<string, unknown>)[CARD] = key;
  return key;
}

/** Each kind of entry's card key, seeded from what it is now; `all`: its list. */
export const srcKey = (x: Source, i: number, all: readonly Source[]) => cardKey(x, `src:${i}`, all);
export const sysKey = (x: System, _i: number, all: readonly System[]) => cardKey(x, `sys:${x.shortName}`, all);
export const siteKey = (sys: System, x: Site) => cardKey(x, `site:${sys.shortName}/${siteNameOf(sys, x)}`, sys.sites);
export const convKey = (x: Conventional, _i: number, all: readonly Conventional[]) => cardKey(x, `conv:${x.shortName}`, all);
export const chanKey = (v: Conventional, x: Channel, i: number) => cardKey(x, `ch:${v.shortName}/${i}`, v.channels);

/** A channel row's identity across the recorder's copy: its frequency and what it matches on it. */
const channelId = (ch: Channel) => [ch.freqHz, ch.mode, ch.code ?? "", ch.matchTalkgroup ?? "", ch.slot ?? ""].join(" ");

/**
 * `next` (the recorder's copy of the config, which has no card keys) with
 * the card keys of the entries it replaces in `prev`: a card stays open,
 * or closed, when an edit comes back from the recorder — a system renamed
 * as its short name is typed keeps its card. Entries are matched by short
 * name (sites by name, channels by frequency and match), else by place.
 */
export function keepCards(next: Config, prev: Config | null): Config {
  if (!prev) return next;
  const carry = <T extends object>(to: T[], from: T[], id?: (x: T) => string) => {
    const used = new Set<string>();
    to.forEach((x, i) => {
      const was = [id && from.find((y) => id(y) === id(x)), from[i]].map((y) => (y ? cardOf(y) : undefined)).find((k): k is string => k !== undefined && !used.has(k));
      if (was === undefined) return;
      used.add(was);
      (x as Record<string, unknown>)[CARD] = was;
    });
  };
  carry(next.sources, prev.sources);
  carry(next.systems, prev.systems, (s) => s.shortName);
  next.systems.forEach((s, i) => {
    const was = prev.systems.find((p) => p.shortName === s.shortName) ?? prev.systems[i];
    if (was) carry(s.sites, was.sites, (x) => x.name ?? "");
  });
  carry(next.conventional, prev.conventional, (v) => v.shortName);
  next.conventional.forEach((v, i) => {
    const was = prev.conventional.find((p) => p.shortName === v.shortName) ?? prev.conventional[i];
    if (was) carry(v.channels, was.channels, channelId);
  });
  return next;
}

/** Every card key `c`'s entries have. */
export function cardsIn(c: Config): Set<string> {
  const entries: object[] = [...c.sources, ...c.systems, ...c.systems.flatMap((s) => s.sites), ...c.conventional, ...c.conventional.flatMap((v) => v.channels)];
  return new Set(entries.map(cardOf).filter((k): k is string => k !== undefined));
}

/** `c` as the recorder takes it: without card keys. */
export function bare(c: Config): Config {
  return JSON.parse(JSON.stringify(c, (k, v) => (k === CARD ? undefined : v)));
}
