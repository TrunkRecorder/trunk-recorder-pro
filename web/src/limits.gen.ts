// Written from the recorder's table (trunk-app limits.rs, ALL): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_limits_are_these` writes it again.

/** The config's number ranges, [min, max], by type and path in protocol.ts: Setup holds what's typed to them, and `npm run schema` puts them in the schema. */
export const LIMITS = {
  "Recording.callTimeoutS": [1, 30],
  "Recording.minCallS": [0, 60],
  "Recording.maxCallS": [0, 3600],
  "Recording.minTransmissionS": [0, 10],
  "Recording.digitalLevelDb": [-20, 20],
  "Recording.analogLevelDb": [-20, 20],
  "Recording.toneSteadyDb": [6, 20],
  "Recording.quietDb": [0, 40],
  "Recording.prerollS": [0, 3],
  "Recording.maxRecorders": [1, 256],
  "Recording.m4a.bitrateKbps": [8, 320],
  "Recording.ramSpool.sizeMb": [16, 8192],
  "Conventional.squelchDb": [3, 40],
  "Channel.squelchDb": [3, 40],
  "Channel.bandwidthKhz": [4, 20],
  "Recording.denoiseDb": [0, 30],
  "Channel.denoiseDb": [0, 30],
  "Demod.amLowCutHz": [0, 600],
  "Demod.squelchOpenMs": [0, 500],
  "Demod.squelchHangMs": [0, 1000],
  "StorageSettings.commitSeconds": [10, 3600],
} as const;
