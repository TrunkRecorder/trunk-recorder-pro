// The config's number ranges: protocol.ts's `@minimum` / `@maximum`, through
// `npm run schema` (limits.gen.ts). The recorder clamps a value outside one to
// it (crates/trunk-app/src/limits.rs), and /api/schema serves them.

import { LIMITS } from "./limits.gen.ts";

/** A ranged setting, by its definition and path in protocol.ts ("Recording.maxRecorders"). */
export type Limited = keyof typeof LIMITS;

/** `key`'s range, [min, max]. */
export function range(key: Limited): readonly [number, number] {
  return LIMITS[key];
}

/** `v` held to `key`'s range. */
export function within(key: Limited, v: number): number {
  const [min, max] = LIMITS[key];
  return Math.max(min, Math.min(max, v));
}
