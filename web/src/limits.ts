// The config's number ranges: the recorder's table (crates/trunk-app/src/limits.rs),
// written to limits.gen.ts. The recorder holds a config that comes in to them
// too, and /api/schema states them (`npm run schema` puts them there).

import { LIMITS } from "./limits.gen.ts";

/** A ranged setting, by its type and path in protocol.ts ("Recording.maxRecorders"). */
export type Limited = keyof typeof LIMITS;

/** `key`'s range, [min, max]. */
export function range(key: Limited): readonly [number, number] {
  return LIMITS[key];
}

/** `v` held to `key`'s range. */
export function within(key: Limited, v: number): number {
  const [min, max] = range(key);
  return Math.max(min, Math.min(max, v));
}

/** `key`'s range as a hint says it: "3–40". */
export function rangeText(key: Limited): string {
  const [min, max] = range(key);
  return `${min}–${max}`;
}
