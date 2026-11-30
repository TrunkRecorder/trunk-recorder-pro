// Written from the recorder's thresholds (trunk-app problems.rs, THRESHOLDS): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_thresholds_are_these` writes it again.

/** The levels the recorder judges problems by, for drawing (a meter's zones, a figure's colour): the recorder judges, the page draws. */
export const THRESHOLDS = {
  fullScaleDb: -1,
} as const;
