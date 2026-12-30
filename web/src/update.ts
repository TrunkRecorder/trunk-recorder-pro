// The recorder's update of itself, as this page goes by it: rules alone, no state (the controller has that, and
// UpdatePanel.tsx shows it). The recorder does the work and says each stage (`update`, UpdateState); the page asks for it,
// shows it, and waits out the restart between two versions.

import type { PlatformInfo, UpdateState } from "./protocol.ts";

/** A newer release than the one running, as the recorder last found it. */
export type Newer = NonNullable<PlatformInfo["update"]>;

/** The recorder is starting again on another version of itself, and this page waits for it. */
export interface Updating {
  /** The version that was running, and the one it's to (null: this connection isn't told). */
  from: string;
  to: string | null;
  /** When the wait began, and how long it can take before something is wrong (`lateAfter`), ms. */
  since: number;
  lateMs: number;
  /** Another version has greeted this page, which loads itself again in a moment. */
  here: boolean;
}

/** Whether it's under way at `stage`: not waiting for a yes, nor over. */
export const going = (stage: UpdateState["stage"]): boolean => stage !== "ready" && stage !== "failed";

/** Whether the recording is stopped for it by then, and the recorder ends in a moment. */
export const leaving = (u: UpdateState | null): boolean => !!u && ["stopping", "copying", "installing", "restarting"].includes(u.stage);

/** What the recorder last said of an update, `said`, where that's still worth showing: not how one failed once there's a newer release than that. */
export function lastSaid(newer: Newer | null, said: UpdateState | null): UpdateState | null {
  return said?.stage === "failed" && newer && said.version && newer.version !== said.version ? null : said;
}

/** What the badge beside the version says; null: there's none. */
export function badge(newer: Newer | null, said: UpdateState | null): string | null {
  const u = lastSaid(newer, said);
  if (u && going(u.stage)) return "Updating…";
  if (u?.stage === "ready") return `v${u.version ?? newer?.version} ready`;
  return newer ? `v${newer.version} available` : null;
}

/** Which word of the recorder's `u` is, for one put away in this browser not to come back: `startedAt` is the recorder's start, as going back from the same version twice is two failures. */
export const wordKey = (startedAt: number | null, u: UpdateState): string => JSON.stringify([startedAt, u.stage, u.version, u.message, u.findings]);

/**
 * What a greeting by `version` means to a page of version `page` (null: the first greeting it gets), `waiting` for an
 * update's restart or not; `said`: the update's stage in that greeting.
 * - `load`: another version's: the page loads itself again, as its own code is the version's before
 * - `wait`: the old version still, on its way out
 * - `on`: nothing changed, or the old version is back (`failed` says why), or the update was cut short
 */
export function greeted(version: string, page: string | null, waiting: boolean, said: UpdateState | null): "load" | "wait" | "on" {
  if (page !== null && page !== version) return "load";
  return waiting && said?.stage === "restarting" ? "wait" : "on";
}

const MIN = 60_000;
/**
 * How long the recorder may be gone before something is wrong, ms. A new version that never gets well goes back after 3
 * minutes (ready.rs `wait_s`), and each start may wait a minute for the port; one that changes the call store
 * (`storeBytes`: how big it is; null: it doesn't) has 10 minutes more, and one for each 50 MB.
 */
export const lateAfter = (storeBytes: number | null): number => 5 * MIN + (storeBytes === null ? 0 : 10 * MIN + Math.ceil(storeBytes / (50 << 20)) * MIN);

/** What there is to say while the recorder is gone, at `now`. */
export function waitingText(u: Updating, now: number): string {
  if (u.here) return "This page loads again in a moment.";
  if (now - u.since > u.lateMs)
    return "It hasn't come back yet. On the recorder's computer, start Trunk Recorder Pro if it isn't running: its log says what happened. If its address or HTTPS was changed since it last started, open it there. This page keeps trying.";
  if (now - u.since > MIN) return `This can take a few minutes. If ${u.to ? `v${u.to}` : "the new version"} doesn't work here, ${u.from ? `v${u.from}` : "the one before"} comes back.`;
  return "Calls in progress were saved. This page comes back by itself once the new version has started.";
}
