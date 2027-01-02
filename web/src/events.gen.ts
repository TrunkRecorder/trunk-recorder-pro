// Written from the recorder's event rings (trunk-app stats/events.rs): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_event_rings_are_these` writes it again.

/** Events kept, as the recorder keeps them: what's heard (`HEARD_KINDS`) apart from the rest, so a new system's thousands of radios can't push out its troubles. */
export const EVENTS_KEPT = { heard: 500, rest: 1000 } as const;
export const HEARD_KINDS: readonly string[] = ["tgFirstSeen", "unitFirstSeen", "tonePattern"];
