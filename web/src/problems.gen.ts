// Written from the recorder's thresholds (trunk-app problems.rs, THRESHOLDS): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_thresholds_are_these` writes it again.

/** The levels the recorder judges problems by, for drawing (a meter's zones, a figure's colour): the recorder judges, the page draws. */
export const THRESHOLDS = {
  fullScaleDb: -1,
  diskLowPct: 10,
  diskFullPct: 5,
  spoolLowPct: 25,
  spoolFullPct: 10,
  memLowPct: 90,
  memShortPct: 97,
  cpuPct: 90,
  rateOffPct: 5,
  ppmOff: 2,
  controlPoorPct: 10,
  controlBadPct: 30,
  snrFairDb: 15,
  snrPoorDb: 8,
  voiceLostPct: 2,
  voiceBadPct: 8,
  decodingNearPct: 80,
  decodingFullPct: 95,
  queueNearPct: 50,
  queueFullPct: 100,
  diskSoonDays: 7,
} as const;
