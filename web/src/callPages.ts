// Paging through the call store: the one way a list of calls (a talkgroup's, a radio's, several
// radios' at once) asks `callsQuery` for its first page and then each older one, keeps where
// each list goes on from, says the store's error, and stops asking a list with no more.

import { callsQuery } from "./controller.ts";
import type { CallEntry, ToRecorder } from "./protocol.ts";

/** What a list of calls is asked by: `callsQuery`'s filter (system, talkgroup, radio, time), without the paging. */
export type CallsFilter = Omit<Extract<ToRecorder, { type: "callsQuery" }>, "type" | "id" | "cursor" | "limit">;

/**
 * Where each list goes on from, by its key: the next page's cursor, or null when it has no more (or
 * the store couldn't look it up and the list doesn't take the recent calls instead). A key not in
 * it hasn't been asked yet.
 */
export type Cursors = Record<string, string | null>;

/** Calls paged in: newest first, where each list goes on from, and the store's last `error` (null: none). */
export interface Pages {
  entries: CallEntry[];
  cursors: Cursors;
  error: string | null;
}

/** Nothing paged in yet. */
export const NO_PAGES: Pages = { entries: [], cursors: {}, error: null };

/** Whether list `key` has an older page to ask for. */
export const hasMore = (cursors: Cursors, key: string) => typeof cursors[key] === "string";

/**
 * A page of each list in `lists` (its key → what it's asked by), `limit` calls each: with `older`,
 * the next page of each with more (by `cursors`); else the first of each not asked yet. Resolves
 * their calls and the cursors of the lists asked ([`withPages`] takes them in); null when there's
 * nothing to ask. When the store couldn't look a list up it answers with `error` and the recent
 * calls instead: `recent` takes them as the list's, paging on through them (a list of its own);
 * without it they're left out and the list asks no more (a list shown beside the recent calls,
 * which has them already).
 */
export function nextPages(lists: Record<string, CallsFilter>, cursors: Cursors, opts: { older: boolean; limit: number; recent: boolean }): Promise<Pages> | null {
  const asks = Object.keys(lists).filter((k) => (opts.older ? hasMore(cursors, k) : !(k in cursors)));
  if (!asks.length) return null;
  const page = (k: string) => {
    const cursor = opts.older ? cursors[k] : null;
    return callsQuery({ ...lists[k], ...(cursor ? { cursor } : {}), limit: opts.limit }).then((m) => [k, m] as const);
  };
  return Promise.all(asks.map(page)).then((got) => {
    const out: Pages = { entries: [], cursors: {}, error: null };
    for (const [k, m] of got) {
      const taken = !m.error || opts.recent;
      if (m.error) out.error = m.error;
      if (taken) out.entries = merge(out.entries, m.entries ?? []);
      out.cursors[k] = taken ? (m.next ?? null) : null;
    }
    return out;
  });
}

/** `was` with the pages `got` taken in: their calls merged by start time (the newest `max`), their lists' cursors, and the store's error once said. */
export function withPages(was: Pages, got: Pages, max = Infinity): Pages {
  return { entries: merge(was.entries, got.entries, max), cursors: { ...was.cursors, ...got.cursors }, error: got.error ?? was.error };
}

/** Calls (newest first) merged in by start time, without doubles: the newest `max`. */
export function merge(calls: CallEntry[], more: CallEntry[], max = Infinity): CallEntry[] {
  const seen = new Set(calls.map((c) => c.path));
  const add = more.filter((c) => !seen.has(c.path));
  if (!add.length) return calls;
  return [...calls, ...add].sort((a, b) => b.record.start_time_ms - a.record.start_time_ms).slice(0, max);
}
