// Written from the recorder's table (trunk-app protocol.rs, SPANS): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_spans_are_these` writes it again.

import type { StatsRange } from "./protocol.ts";

/** Each span a chart may show (`statsQuery`'s `range`): what it is called, and how far back it reaches, s. */
export const SPANS: Record<StatsRange, { label: string; s: number }> = {
  "10m": { label: "10 min", s: 600 },
  "1h": { label: "1 h", s: 3600 },
  "6h": { label: "6 h", s: 21600 },
  "24h": { label: "24 h", s: 86400 },
  "7d": { label: "7 days", s: 604800 },
  "30d": { label: "30 days", s: 2592000 },
  "90d": { label: "90 days", s: 7776000 },
  "1y": { label: "1 year", s: 31536000 },
};
