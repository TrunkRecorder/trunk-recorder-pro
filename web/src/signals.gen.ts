// Written from the recorder's rule (trunk-core identify.rs, SAME_SIGNAL_HZ): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_same_signal_is_this` writes it again.

/** Two carriers closer than this, Hz, are one signal: ask `sameSignal` (config.ts). */
export const SAME_SIGNAL_HZ = 6000;
