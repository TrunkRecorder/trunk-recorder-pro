// Written from the recorder's table (trunk-core dsp/inband/pattern.rs, pattern::info): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_pattern_kinds_are_these` writes it again.

/** Each kind of tone pattern: the lengths ▶ plays where a signal gives none, s (each tone in turn, the last for any after). */
export const PATTERN_KINDS = {
  two_tone: { usualS: [1, 3] },
  long: { usualS: [3] },
  hi_low: { usualS: [0.25] },
  pulsed: { usualS: [0.3, 0.2] },
  digits: { usualS: [0.1] },
  morse: { usualS: [0.06] },
  sequence: { usualS: [0.07] },
  beep: { usualS: [0.2] },
  other: { usualS: [] },
} as const;
