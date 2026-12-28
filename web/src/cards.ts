// Card keys: what this page knows a config entry by (a source, system, site,
// conventional system or channel), as edits clone the config and the
// recorder's copy of it comes back. Setup keys its cards (open or not) and a
// channel table its rows by them; what a choice sets aside is kept under them
// (setAside.ts). Kept on the entry, in this browser only: never sent.
//
// It's also how an entry is held on to while time passes: rows ticked in an
// open dialog, a destination picked, what a "Remove?" was asked about. A place
// in a list is only right for the config it was read from (another browser may
// add or remove one meanwhile), so hold the card key, and look it up in the
// config as it is when it's used (placeOf, heldIn, takeOut, putFor).
import { siteNameOf } from "./config.ts";
import type { Channel, Config, Conventional, SignalDef, Site, Source, System } from "./protocol.ts";

/** Where a config entry keeps its card key. */
export const CARD = "_card";

/** The card key `x` has, if it's been given one. */
export const cardOf = (x: object): string | undefined => {
  const k = (x as Record<string, unknown>)[CARD];
  return typeof k === "string" ? k : undefined;
};

/** The keys given in this page: one whose entry is gone isn't another's later (it may still be held). */
const given = new Set<string>();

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
  const taken = (k: string) => given.has(k) || among.some((y) => y !== x && cardOf(y) === k);
  let key = seed;
  for (let n = 2; taken(key); n++) key = `${seed}#${n}`;
  given.add(key);
  setCard(x, key);
  return key;
}
const setCard = (x: object, key: string) => void ((x as Record<string, unknown>)[CARD] = key);

/** Where in `list` the entry with card key `card` is now; -1: gone. */
export const placeOf = (list: readonly object[], card: string): number => list.findIndex((x) => cardOf(x) === card);

/** The entry of `list` with card key `card`, if it's still there. */
export const heldIn = <T extends object>(list: readonly T[], card: string): T | undefined => list[placeOf(list, card)];

/** Take the entry with card key `card` out of `list` (in an updateConfig): it, or undefined when it's gone already. */
export function takeOut<T extends object>(list: T[], card: string): T | undefined {
  const at = placeOf(list, card);
  return at < 0 ? undefined : list.splice(at, 1)[0];
}

/**
 * Put `x` in `list` (in an updateConfig) in place of the entry with card key `card`, as that entry: it keeps the key,
 * however `x` was made (a signal of another kind, a source of another), so what's open on it stays open. Gone
 * already: nothing.
 */
export function putFor<T extends object>(list: T[], card: string, x: T): void {
  const at = placeOf(list, card);
  if (at < 0) return;
  setCard(x, card);
  list[at] = x;
}

/** Each kind of entry's card key, seeded from what it is now; `all`: its list. */
export const srcKey = (x: Source, i: number, all: readonly Source[]) => cardKey(x, `src:${i}`, all);
export const sysKey = (x: System, _i: number, all: readonly System[]) => cardKey(x, `sys:${x.shortName}`, all);
export const siteKey = (sys: System, x: Site) => cardKey(x, `site:${sys.shortName}/${siteNameOf(sys, x)}`, sys.sites);
export const convKey = (x: Conventional, _i: number, all: readonly Conventional[]) => cardKey(x, `conv:${x.shortName}`, all);
export const chanKey = (v: Conventional, x: Channel, i: number) => cardKey(x, `ch:${v.shortName}/${i}`, v.channels);
export const signalKey = (x: SignalDef, i: number, all: readonly SignalDef[]) => cardKey(x, `signal:${i}`, all);

/** A channel row's identity across the recorder's copy: its frequency and what it matches on it. */
const channelId = (ch: Channel) => [ch.freqHz, ch.mode, ch.code ?? "", ch.matchTalkgroup ?? "", ch.slot ?? ""].join(" ");

/** Both have the number the recorder gave them, and not the same: two entries, whatever else is alike. */
const apart = (x: { id?: unknown }, y: { id?: unknown }) => typeof x.id === "number" && typeof y.id === "number" && x.id !== y.id;

/**
 * Which entry of `from` each of `to` is, as far as can be told, with its card key: by the first of `ids` (surest
 * first) that finds it, every entry's before the next is tried, so none takes what is another's. The rest by place
 * when none were added or removed (one edited in what it's told by); else they're new.
 */
function carry<T extends { id?: unknown }>(to: T[], from: T[], ...ids: ((x: T) => string | number | undefined)[]): [T, T][] {
  const was = new Map<T, T>();
  const left = new Set(from);
  const same = (x: T, y: T | undefined) => {
    if (!y || was.has(x) || !left.has(y) || apart(x, y)) return;
    was.set(x, y);
    left.delete(y);
    const card = cardOf(y);
    if (card !== undefined) setCard(x, card);
  };
  for (const id of ids) {
    const by = new Map<string | number, T[]>();
    for (const y of left) {
      const k = id(y);
      if (k !== undefined) by.set(k, [...(by.get(k) ?? []), y]);
    }
    for (const x of to) {
      const k = was.has(x) ? undefined : id(x);
      if (k !== undefined) same(x, by.get(k)?.find((y) => left.has(y) && !apart(x, y)));
    }
  }
  if (to.length === from.length) to.forEach((x, i) => same(x, from[i]));
  return [...was];
}

/**
 * `next` (the recorder's copy of the config, which has no card keys) with
 * the card keys of the entries it replaces in `prev`: a card stays open,
 * or closed, when an edit comes back from the recorder — a system renamed
 * as its short name is typed keeps its card — and stays its entry's when
 * another browser adds or removes one before it. Entries are matched by the
 * number the recorder gave them, else by name (channels by what they record).
 */
export function keepCards(next: Config, prev: Config | null): Config {
  if (!prev) return next;
  const id = (x: { id?: number }) => x.id || undefined;
  const signals = (x: System | Conventional, was: System | Conventional) => carry<SignalDef>(x.signals ?? [], was.signals ?? [], (d) => d.id);
  carry(next.sources, prev.sources, id);
  for (const [s, was] of carry(next.systems, prev.systems, id, (x) => x.shortName)) {
    carry(s.sites, was.sites, id, (x) => x.name ?? "");
    signals(s, was);
  }
  for (const [v, was] of carry(next.conventional, prev.conventional, id, (x) => x.shortName)) {
    // (Rows may record the same: the one that's the same in everything first.)
    carry<Channel & { id?: unknown }>(v.channels, was.channels, (x) => JSON.stringify(x, uncarded), channelId);
    signals(v, was);
  }
  return next;
}

/** The place of the conventional system held as `at` (its card key, or "new"), as the rules take it; undefined: none held, or it's gone, or takes no channels now (they're read from a file). */
export function conventionalHeld(c: Config, at: string | undefined): number | "new" | undefined {
  if (at === undefined || at === "new") return at;
  const k = placeOf(c.conventional, at);
  return k < 0 || c.conventional[k].channelFile ? undefined : k;
}

/** Every card key `c`'s entries have. */
export function cardsIn(c: Config): Set<string> {
  const entries: object[] = [...c.sources, ...c.systems, ...c.systems.flatMap((s) => s.sites), ...c.conventional, ...c.conventional.flatMap((v) => v.channels), ...[...c.systems, ...c.conventional].flatMap((x) => x.signals ?? [])];
  return new Set(entries.map(cardOf).filter((k): k is string => k !== undefined));
}

/** For JSON.stringify: without card keys. */
const uncarded = (k: string, v: unknown) => (k === CARD ? undefined : v);

/** `c` as the recorder takes it: without card keys. */
export function bare(c: Config): Config {
  return JSON.parse(JSON.stringify(c, uncarded));
}
