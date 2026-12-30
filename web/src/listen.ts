// The Listen page's scanner: recorded calls played one after another as they
// conclude (the live feed), filtered by the systems and talkgroups chosen,
// with hold, avoid, pause, replay and skip. It all happens in this page: the
// recorder only sends each call as it concludes, and older ones when asked.
// Playback lives here, not in the page, so it goes on in other tabs. A call
// heard on several sites of a system is its system's, whichever site's copy
// was kept; with sites picked, it's heard when one of them heard it.

import { useRef, useSyncExternalStore } from "react";
import { callsQuery, onRecorderMessage, setListen, shallowEqual, snapshot, subscribe, transport } from "./controller.ts";
import { merge, nextPages, withPages, type Cursors } from "./callPages.ts";
import { migrateSelection } from "./migrate.ts";
import { withProduct } from "./products.ts";
import { tell } from "./frame.ts";
import { systemOf, type CallEntry, type Config } from "./protocol.ts";
import { radioKey, type RadioRef } from "./units.ts";
import { keep } from "./reload.ts";

/** What to hear, kept in this browser. Talkgroups are `<system>:<talkgroup>`. */
export interface Selection {
  /** Systems switched off. */
  offSystems: string[];
  /** Talkgroups switched off (any not here is on, new ones too). */
  offTalkgroups: string[];
  /** The sites (by id) picked of a system, by its name: only calls they heard are. A system not here: every site's. */
  onlySites: Record<string, number[]>;
  /** Only this system (talkgroup null), or this talkgroup, for now. */
  hold: { system: string; talkgroup: number | null } | null;
  /** Talkgroups avoided: until when (Unix ms; 0 = until let go). */
  avoid: Record<string, number>;
}

export interface ListenState {
  /** The live feed: each new call that's wanted is queued and played. */
  feed: boolean;
  paused: boolean;
  playing: CallEntry | null;
  /** Its progress (s) and length (s). */
  position: number;
  duration: number;
  queue: CallEntry[];
  /** Played, newest first (the last few). */
  played: CallEntry[];
  /** Calls dropped from a full queue. */
  missed: number;
  /** Every call known, newest first: as they conclude, and older ones loaded. */
  calls: CallEntry[];
  /** Loading older calls; whether there are older ones still (null: not asked yet), and where they go on from. */
  loadingOlder: boolean;
  moreOlder: boolean | null;
  olderCursor: string | null;
  /** Calls of the radios the calls filter names, from the call store (loadRadios), newest first: apart from
   *  `calls`, whose newest CALLS_MAX would push older ones out; where each radio's go on from (radioKey; null: no more). */
  found: CallEntry[];
  radioCursors: Cursors;
  loadingRadios: boolean;
  /** Why the store couldn't look a radio up (its radio index off: Setup → Data), as it said. */
  radioError: string | null;
  sel: Selection;
}

const SEL_KEY = "trp.listen";
const QUEUE_MAX = 50;
const PLAYED_MAX = 5;
const CALLS_MAX = 5000;
export const OLDER_PAGE = 200;

function loadSelection(): Selection {
  try {
    return readSelection(JSON.parse(localStorage.getItem(SEL_KEY) ?? "null"));
  } catch {
    return readSelection(null);
  }
}

/** Sites picked, by system: a system with none picked isn't there (every site's calls are heard). */
const picks = (of: [string, number[]][]): Record<string, number[]> => Object.fromEntries(of.filter(([, ids]) => ids.length));

/** A selection as this browser kept it (any version's), or none. */
export function readSelection(kept: unknown): Selection {
  const v = kept as (Partial<Selection> & { sites?: unknown }) | null;
  if (!v || typeof v !== "object") return { offSystems: [], offTalkgroups: [], onlySites: {}, hold: null, avoid: {} };
  const { name, key } = migrateSelection(v);
  const strings = (x: unknown) => (Array.isArray(x) ? x.filter((y): y is string => typeof y === "string") : []);
  return {
    offSystems: strings(v.offSystems).map(name),
    offTalkgroups: strings(v.offTalkgroups).map(key),
    onlySites: picks(Object.entries(v.onlySites && typeof v.onlySites === "object" ? v.onlySites : {}).map(([k, ids]) => [k, Array.isArray(ids) ? ids.filter((x) => typeof x === "number") : []])),
    hold: v.hold && typeof v.hold.system === "string" ? { system: name(v.hold.system), talkgroup: typeof v.hold.talkgroup === "number" ? v.hold.talkgroup : null } : null,
    avoid: v.avoid && typeof v.avoid === "object" ? Object.fromEntries(Object.entries(v.avoid).map(([k, t]) => [key(k), t])) : {},
  };
}

let state: ListenState = {
  feed: false,
  paused: false,
  playing: null,
  position: 0,
  duration: 0,
  queue: [],
  played: [],
  missed: 0,
  calls: [],
  loadingOlder: false,
  moreOlder: null,
  olderCursor: null,
  found: [],
  radioCursors: {},
  loadingRadios: false,
  radioError: null,
  sel: loadSelection(),
};

const listeners = new Set<() => void>();
function set(patch: Partial<ListenState>): void {
  state = { ...state, ...patch };
  tell(notifyListen);
}

function notifyListen(): void {
  for (const l of listeners) l();
}

/** One slice of the scanner's state (re-renders when it changes, shallowly). */
export function useListen<T>(pick: (s: ListenState) => T): T {
  const last = useRef<{ s: ListenState; v: T } | null>(null);
  const get = () => {
    const l = last.current;
    if (l?.s === state) return l.v;
    const v = pick(state);
    last.current = { s: state, v: l && shallowEqual(l.v, v) ? l.v : v };
    return last.current.v;
  };
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    get,
    get,
  );
}

// ── which calls ──────────────────────────────────────────────────────────────

export { systemOf };
export const tgKey = (system: string, talkgroup: number) => `${system}:${talkgroup}`;

/** Its talkgroup and any patched with it. */
const talkgroupsOf = (c: CallEntry) => [c.record.talkgroup, ...(c.record.patched_talkgroups ?? [])];

/**
 * The sites (by id) a saved call was heard on: the one it was kept from, and those whose copy it stands for (a
 * duplicate of it, or one not saved). Not a site whose copy was saved as well: that's a call of its own.
 */
export function heardOn(c: CallEntry): number[] {
  const stoodFor = (c.record.copies ?? []).filter((x) => !x.fate || x.fate === "duplicate" || x.not_saved);
  return [c.record.site_id, ...stoodFor.map((x) => x.site_id)].filter((x): x is number => !!x);
}

/** Whether a call can be played at all: it has audio, and it's not encrypted (or was decrypted). */
export const playable = (c: CallEntry) => c.audio !== false && (!c.record.encrypted || !!c.record.decrypted);

export function avoided(sel: Selection, key: string, now = Date.now()): boolean {
  const until = sel.avoid[key];
  return until !== undefined && (until === 0 || until > now);
}

/** Whether the scanner plays this call (it can be played, and is [`selected`]). */
export const wanted = (sel: Selection, c: CallEntry, now = Date.now()): boolean => playable(c) && selected(sel, c, now);

/** Whether a call is of a talkgroup picked to be heard (held, or selected and not avoided), on a site picked: the lists show a data call by it too. */
export function selected(sel: Selection, c: CallEntry, now = Date.now()): boolean {
  const system = systemOf(c);
  // (A hold is of what's heard: the sites picked still count.)
  const sites = sel.onlySites[system];
  if (sites && !heardOn(c).some((x) => sites.includes(x))) return false;
  if (sel.hold) return sel.hold.system === system && (sel.hold.talkgroup === null || talkgroupsOf(c).includes(sel.hold.talkgroup));
  if (sel.offSystems.includes(system)) return false;
  return talkgroupsOf(c).some((tg) => {
    const k = tgKey(system, tg);
    return !sel.offTalkgroups.includes(k) && !avoided(sel, k, now);
  });
}

function setSelection(sel: Selection): void {
  try {
    localStorage.setItem(SEL_KEY, JSON.stringify(sel));
  } catch {
    /* not kept; still used this session */
  }
  // What's queued follows the selection.
  set({ sel, queue: state.queue.filter((c) => wanted(sel, c)) });
}

/** Switch a system on or off. */
export function setSystemOn(system: string, on: boolean): void {
  const off = state.sel.offSystems.filter((x) => x !== system);
  setSelection({ ...state.sel, offSystems: on ? off : [...off, system] });
}

/** Hear only the calls these sites (by id) of a system heard; none: every site's. */
export function setSites(system: string, ids: number[]): void {
  setSelection({ ...state.sel, onlySites: picks(Object.entries({ ...state.sel.onlySites, [system]: ids })) });
}

/** Sites picked that a system no longer has go (with none left, or one site in all, every call of it is heard again: there's nothing to pick by). */
function dropGoneSites(c: Config): void {
  const was = state.sel.onlySites;
  const now = picks(
    Object.entries(was).map(([name, ids]) => {
      const sites = c.systems.find((x) => x.shortName === name)?.sites;
      return [name, !sites ? ids : sites.length < 2 ? [] : ids.filter((id) => sites.some((x) => x.id === id))];
    }),
  );
  if (JSON.stringify(now) !== JSON.stringify(was)) setSelection({ ...state.sel, onlySites: now });
}

/** A talkgroup key's system. */
const systemOfKey = (key: string) => key.slice(0, key.lastIndexOf(":"));

/**
 * Switch talkgroups (keys) on or off, together. Switched on in a system
 * that's off, the system comes on with only them (of `known`, every
 * talkgroup there is): none of its others played, and none start to.
 */
export function setTalkgroupsOn(keys: string[], on: boolean, known: string[] = []): void {
  const drop = new Set(keys);
  let off = state.sel.offTalkgroups.filter((x) => !drop.has(x));
  if (!on) return setSelection({ ...state.sel, offTalkgroups: [...off, ...keys] });
  const waking = new Set(keys.map(systemOfKey).filter((x) => state.sel.offSystems.includes(x)));
  const others = known.filter((k) => !drop.has(k) && waking.has(systemOfKey(k)));
  off = [...new Set([...off, ...others])];
  // Switched on is heard: an avoid on it goes too.
  const avoid = Object.fromEntries(Object.entries(state.sel.avoid).filter(([k]) => !drop.has(k)));
  setSelection({ ...state.sel, offSystems: state.sel.offSystems.filter((x) => !waking.has(x)), offTalkgroups: off, avoid });
}

/** Everything on, every site's (or every listed system and talkgroup off). */
export function setAll(on: boolean, systems: string[], keys: string[]): void {
  setSelection({ ...state.sel, offSystems: on ? [] : systems, offTalkgroups: on ? [] : keys, ...(on ? { onlySites: {} } : {}) });
}

/** The call the buttons act on: the one playing, else the last played. */
export const subject = (s: ListenState): CallEntry | null => s.playing ?? s.played[0] ?? null;

export function holdSystem(): void {
  const c = subject(state);
  const h = state.sel.hold;
  if (h && h.talkgroup === null) return setSelection({ ...state.sel, hold: null });
  if (c) setSelection({ ...state.sel, hold: { system: systemOf(c), talkgroup: null } });
}

export function holdTalkgroup(): void {
  const c = subject(state);
  const h = state.sel.hold;
  if (h && h.talkgroup !== null) return setSelection({ ...state.sel, hold: null });
  if (c) setSelection({ ...state.sel, hold: { system: systemOf(c), talkgroup: c.record.talkgroup } });
}

/** Avoid the current talkgroup for `minutes` (0: until let go, and again: let it go). */
export function avoid(minutes: number): void {
  const c = subject(state);
  if (!c) return;
  const k = tgKey(systemOf(c), c.record.talkgroup);
  const now = Date.now();
  const { [k]: _, ...rest } = state.sel.avoid;
  // Expired avoids go too.
  for (const [key, until] of Object.entries(rest)) if (until && until <= now) delete rest[key];
  // AVOID again lets it go; a timed one (again) starts its time over.
  const again = minutes === 0 && avoided(state.sel, k, now);
  setSelection({ ...state.sel, avoid: again ? rest : { ...rest, [k]: minutes ? now + minutes * 60_000 : 0 } });
  if (!again && state.playing && tgKey(systemOf(state.playing), state.playing.record.talkgroup) === k) skip();
}

export function letGo(key: string): void {
  const { [key]: _, ...rest } = state.sel.avoid;
  setSelection({ ...state.sel, avoid: rest });
}

// ── playback ─────────────────────────────────────────────────────────────────

const audio = typeof Audio === "undefined" ? null : new Audio();
let token = 0;

async function play(c: CallEntry): Promise<void> {
  if (!audio) return;
  const mine = ++token;
  const was = state.playing;
  set({ playing: c, position: 0, duration: c.record.call_length_ms / 1000, played: was && was !== c ? [was, ...state.played.filter((x) => x !== was)].slice(0, PLAYED_MAX) : state.played });
  let url: string;
  try {
    url = await transport.callUrl(c.path, "m4a");
  } catch {
    if (mine === token) next();
    return;
  }
  if (mine !== token) return;
  audio.src = url;
  if (state.paused) return;
  audio.play().catch((e: unknown) => {
    // The browser wants a click first: wait for one (Resume).
    if (mine === token && e instanceof DOMException && e.name === "NotAllowedError") set({ paused: true });
  });
}

/** The current call is done: the next queued one, if the feed is on. */
function next(): void {
  const was = state.playing;
  const played = was ? [was, ...state.played.filter((x) => x !== was)].slice(0, PLAYED_MAX) : state.played;
  if (state.feed && !state.paused && state.queue.length) {
    const [c, ...queue] = state.queue;
    set({ queue, played, playing: null });
    void play(c);
  } else {
    token++;
    set({ playing: null, played, position: 0, duration: 0 });
  }
}

if (audio) {
  audio.onended = next;
  audio.onerror = () => {
    if (state.playing) next();
  };
  audio.ontimeupdate = () => set({ position: audio.currentTime });
  audio.ondurationchange = () => Number.isFinite(audio.duration) && set({ duration: audio.duration });
}

export function setFeed(on: boolean): void {
  if (on === state.feed) return;
  if (!on) {
    token++;
    audio?.pause();
    const was = state.playing;
    set({ feed: false, queue: [], missed: 0, playing: null, paused: false, played: was ? [was, ...state.played].slice(0, PLAYED_MAX) : state.played });
    return;
  }
  // One sound at a time: a Radio system page's live audio stops.
  if (snapshot().listen) setListen(false);
  // (A click: the browser now lets audio play.)
  audio?.play().catch(() => {});
  audio?.pause();
  set({ feed: true, paused: false, missed: 0 });
}

export function togglePause(): void {
  if (!audio) return;
  if (state.paused) {
    set({ paused: false });
    if (state.playing) audio.play().catch(() => set({ paused: true }));
    else if (state.feed && state.queue.length) next();
  } else {
    set({ paused: true });
    audio.pause();
  }
}

export function skip(): void {
  audio?.pause();
  next();
}

/** Play the current call again from the start, else the last one played. */
export function replay(): void {
  if (!audio) return;
  if (state.playing) {
    audio.currentTime = 0;
    if (state.paused) togglePause();
    return;
  }
  const c = state.played[0];
  if (c) {
    set({ paused: false, played: state.played.slice(1) });
    void play(c);
  }
}

/** Play this call now (from the list); the feed goes on after it. */
export function playNow(c: CallEntry): void {
  set({ paused: false, queue: state.queue.filter((x) => x !== c) });
  void play(c);
}

export function seek(s: number): void {
  if (audio && Number.isFinite(s)) audio.currentTime = s;
}

// ── calls from the recorder ──────────────────────────────────────────────────

function arrived(c: CallEntry): void {
  if (state.calls.some((x) => x.path === c.path)) return;
  // (In start order: a long call ends after shorter ones that began later.)
  set({ calls: merge(state.calls, [c], CALLS_MAX) });
  if (!state.feed || !wanted(state.sel, c)) return;
  let queue = [...state.queue, c];
  let missed = state.missed;
  if (queue.length > QUEUE_MAX) {
    missed += queue.length - QUEUE_MAX;
    queue = queue.slice(-QUEUE_MAX);
  }
  set({ queue, missed });
  if (!state.playing && !state.paused) next();
}

/** Ask for older calls, from where the history (or the last page) left off: a page of `callsQuery`, as every list of calls asks. */
export function loadOlder(): void {
  if (state.loadingOlder) return;
  set({ loadingOlder: true });
  void callsQuery({ ...(state.olderCursor ? { cursor: state.olderCursor } : {}), limit: OLDER_PAGE }).then((m) => {
    set({ calls: merge(state.calls, m.entries ?? [], CALLS_MAX), loadingOlder: false, moreOlder: !!m.next, olderCursor: m.next ?? null });
  });
}

/**
 * Radios `radios`' calls from the call store (by unit, as a radio's page asks: [`nextPages`]), into `found`: the first
 * page of each not asked yet, or (`older`) the next page of each with more. A radio the store can't look up (its
 * radio index off) says why and asks no more: its answer, the recent calls, is loaded already.
 */
export function loadRadios(radios: RadioRef[], older = false): void {
  if (state.loadingRadios) return;
  const lists = Object.fromEntries(radios.map((r) => [radioKey(r), { ...(r.system ? { system: r.system } : {}), unit: r.unit }]));
  const asked = nextPages(lists, state.radioCursors, { older, limit: OLDER_PAGE, recent: false });
  if (!asked) return;
  set({ loadingRadios: true });
  void asked.then(
    (got) => {
      const p = withPages({ entries: state.found, cursors: state.radioCursors, error: state.radioError }, got, CALLS_MAX);
      set({ found: p.entries, radioCursors: p.cursors, radioError: p.error, loadingRadios: false });
    },
    () => set({ loadingRadios: false }),
  );
}

/** The filter names no radio now: what was found for it goes. */
export function clearFound(): void {
  if (state.found.length || Object.keys(state.radioCursors).length || state.radioError) set({ found: [], radioCursors: {}, radioError: null });
}

onRecorderMessage((m) => {
  switch (m.type) {
    case "config":
      dropGoneSites(m.config);
      break;
    case "history":
      set({ calls: merge(state.calls, m.entries, CALLS_MAX), olderCursor: m.next ?? null, ...(m.next ? {} : { moreOlder: false }) });
      break;
    case "concluded":
      arrived(m.entry);
      break;
    case "callFiles": {
      const fix = (c: CallEntry) => (c.path === m.path ? { ...c, audio: m.audio, json: m.json } : c);
      set({ calls: state.calls.map(fix), found: state.found.map(fix), queue: state.queue.map(fix).filter(playable) });
      break;
    }
    case "product":
      set({ calls: withProduct(state.calls, m), found: withProduct(state.found, m) });
      break;
  }
});

// Live audio switched on on a Radio system page: the feed stops (one sound at a time).
subscribe(() => {
  if (snapshot().listen && state.feed) setFeed(false);
});

// The feed goes on in a page that loaded itself again. (Paused at its first call, if the browser wants a click first.)
keep("feed", () => state.feed && !state.paused, (was) => void (was === true && setFeed(true)));
