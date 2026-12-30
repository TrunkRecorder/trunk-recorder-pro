// The recorder's update of itself as the page waits it out (update.ts, reload.ts, the controller): the connection closed for
// it, greetings by the old version and the new, and what's kept as the page loads itself again. The panel, the badge and the
// screen it shows meanwhile: updatePanel.test.tsx. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import type { FromRecorder, Phase, PluginInfo, PluginSchema, ToRecorder, UpdateState } from "./protocol.ts";

/** This tab's storage, and how often the page loaded itself again. */
const store = new Map<string, string>();
/** All that was ever put there. */
let wrote = "";
globalThis.sessionStorage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => ((wrote += v), void store.set(k, v)), removeItem: (k: string) => void store.delete(k) } as unknown as Storage;
let loads = 0;
(globalThis.location as { reload: () => void }).reload = () => void loads++;
// What the page before this one kept (another version's, so anything may be in it).
const held = { form: { kind: "settings", plugin: "up", copy: 1 }, name: "Up", values: { server: "https://b" } };
store.set("trp.kept", JSON.stringify({ version: "1.0.0", updated: "1.0.0", held: [held, { form: null }, 7], dropped: ["Pager", "Up · State", null], feed: "what", listen: { system: 0, talkgroup: 5 }, unknown: {} }));
// A browser that plays nothing until it's clicked in.
const node = { gain: {}, pan: {}, connect: (to: unknown) => to, disconnect: () => {} };
globalThis.AudioContext = class {
  state = "suspended";
  destination = { context: this };
  createGain = () => node;
  createStereoPanner = () => node;
  resume = () => new Promise(() => {});
} as unknown as typeof AudioContext;
globalThis.document ??= { addEventListener: () => {}, visibilityState: "hidden" } as unknown as Document;

const { defaultConfig } = await import("./config.ts");
const { dropHeld, holdChange, installUpdate, putUpdateAway, setNotice, snapshot, transport, updateConfig } = await import("./controller.ts");
await import("./listen.ts");
const { badge, greeted, lastSaid, lateAfter, waitingText } = await import("./update.ts");
const { loadAgain } = await import("./reload.ts");

const MIN = 60_000;
const update = (stage: UpdateState["stage"], more: Partial<UpdateState> = {}): FromRecorder => ({ type: "update", stage, version: "2.0.0", ...more });

/** Greeted by a recorder of `version`, saying `said` of an update. */
function greet(version: string, said?: FromRecorder, phase: Phase = "running", startedAt = 1): void {
  transport.onConnection(true);
  const greeting: FromRecorder[] = [
    { type: "state", phase, error: null, ended: false, restartNeeded: false },
    { type: "config", config: defaultConfig(), version: 1 },
    ...(said ? [said] : []),
    { type: "hello", version, platform: "test", startedAt, api: 1, access: "control", surveyBands: [], capabilities: ["update"] },
  ];
  for (const m of greeting) transport.onMessage(m);
}

const text: PluginSchema = { type: "string" };
const secret: PluginSchema = { ...text, "x-secret": true };
const fields = (properties: Record<string, PluginSchema>): PluginSchema => ({ type: "object", properties });
/** The plugins there are, by id: what each says its settings are (null: it can't be asked). */
const plugins = (all: Record<string, { config?: PluginSchema; system_config?: PluginSchema } | null>) =>
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: Object.entries(all).map(([id, m]) => ({ id, manifest: m && { id, name: id, ...m }, runtime: {} }) as unknown as PluginInfo) });

/** Sent to the recorder while `f` runs. */
function sent(f: () => void): ToRecorder["type"][] {
  const out: ToRecorder["type"][] = [];
  const send = transport.send.bind(transport);
  transport.send = (m) => void out.push(m.type);
  try {
    f();
  } finally {
    transport.send = send;
  }
  return out;
}

const first = snapshot();
await new Promise((r) => setTimeout(r, 1100));
const soon = snapshot();

beforeEach(() => {
  mock.timers.reset();
  mock.timers.enable({ apis: ["setInterval", "setTimeout", "Date"], now: 1_000_000 });
  store.clear();
  loads = 0;
  wrote = "";
});

test("a page that loaded itself again takes up what the one before it had on, and leaves what isn't that", () => {
  assert.equal(first.notice, "Updated to v1.0.0. Your changes to Pager, Up · State weren't applied, and are gone: passwords and keys aren't kept when this page loads again. Make them again.");
  assert.deepEqual(first.held, [held]);
  assert.deepEqual([first.listen, first.listenSystem, first.listenTalkgroup], [true, 0, 5]);
  assert.equal(soon.listen, false, "not left on with nothing heard");
  assert.match(soon.notice!, /^Updated to v1\.0\.0\. .* The browser stopped live audio/);
  setNotice(null);
});

test("closed for an update: waited for, through the old version's last greeting, and back to normal when it's back", () => {
  greet("1.0.0");
  transport.onMessage(update("restarting"));
  transport.onConnection(false, "update");
  assert.deepEqual({ ...snapshot().updating, lateMs: 0, since: 0 }, { from: "1.0.0", to: "2.0.0", since: 0, lateMs: 0, here: false });
  assert.equal(snapshot().quit, false);
  // A recorder on its way out: closed again before a greeting, or greeted by it all the same.
  transport.onConnection(true);
  transport.onConnection(false, "update");
  greet("1.0.0", update("restarting"));
  assert.equal(snapshot().updating?.to, "2.0.0");
  transport.onConnection(false, "update");
  transport.onConnection(false, "lost");
  assert.equal(snapshot().updating?.since, 1_000_000, "since the first close");
  greet("1.0.0", update("failed", { message: "2.0.0 didn't work here, so 1.0.0 is back: why" }), "running", 2);
  assert.equal(snapshot().updating, null);
  assert.equal(snapshot().update?.stage, "failed");
  mock.timers.tick(MIN);
  assert.equal(loads, 0, "the page is this version's");
});

test("cut short, or a listen-only page that isn't told: the old version's greeting says it's back", () => {
  greet("1.0.0");
  transport.onConnection(false, "update");
  assert.equal(snapshot().updating?.to, null);
  greet("1.0.0");
  assert.equal(snapshot().updating, null);
});

test("a real Quit stays one, in the middle of an update too", () => {
  greet("1.0.0");
  transport.onConnection(false, "update");
  const close = transport.close;
  let closed = 0;
  transport.close = () => void closed++;
  transport.onConnection(false, "quit");
  transport.close = close;
  assert.deepEqual([snapshot().quit, snapshot().updating, closed], [true, null, 1]);
});

test("greeted by the new version: the page loads itself again once that holds, with what was on in it", () => {
  greet("1.0.0");
  holdChange(held as Parameters<typeof holdChange>[0]);
  assert.deepEqual(sent(installUpdate), ["installUpdate"]);
  transport.onMessage(update("restarting"));
  transport.onConnection(false, "update");
  // It answers, and dies at once: nothing is loaded from it.
  greet("2.0.0", undefined, "starting");
  assert.equal(snapshot().updating?.here, true);
  mock.timers.tick(2000);
  transport.onConnection(false, "lost");
  assert.equal(snapshot().updating?.here, false);
  mock.timers.tick(MIN);
  assert.equal(loads, 0);
  // It answers, and its recording takes a while to start.
  greet("2.0.0", undefined, "starting");
  plugins({ up: { config: fields({ server: text }) } });
  mock.timers.tick(5000);
  assert.equal(loads, 0, "still starting");
  transport.onMessage({ type: "state", phase: "running", error: null, ended: false, restartNeeded: false });
  mock.timers.tick(250);
  assert.equal(loads, 1);
  assert.deepEqual(JSON.parse(store.get("trp.kept")!), { version: "2.0.0", updated: "2.0.0", held: [held], dropped: [], listen: false, feed: false });
  mock.timers.tick(MIN);
  assert.equal(loads, 1, "once");
});

test("a plugin change not applied yet that can have a secret in it isn't kept, by name alone; the others are, whole", () => {
  // (This page is 2.0.0's by now.)
  type Held = Parameters<typeof holdChange>[0];
  const own = (plugin: string, values: Held["values"], copy = 1): Held => ({ form: { kind: "settings", plugin, copy }, name: plugin, values });
  for (const h of snapshot().held) dropHeld(h.form);
  const kept = [
    own("up", { server: "https://b", apiKey: "" }),
    own("list", { to: [{ name: "Home", on: true }] }),
    { form: { kind: "copy", plugin: "up", system: 0, copy: 1 }, name: "up", values: { systemId: 5 } } as Held,
  ];
  const lost = [
    own("up", { server: "https://b", apiKey: "hunter2" }, 2),
    // A second one of the same plugin's: named once.
    { form: { kind: "override", plugin: "up", system: 0, copy: 1 }, name: "up", values: { apiKey: "hunter2" } } as Held,
    own("list", { to: [{ name: "Home", on: true }, { login: { password: "hunter2" } }] }, 2),
    { form: { kind: "site", plugin: "site", system: 0, copy: 1, site: 7 }, name: "site", values: { key: "hunter2" } } as Held,
    // One it says nothing of (left by another version of the plugin), one that can't be asked, one that's gone.
    own("old", { token: "hunter2" }),
    own("broken", { server: "hunter2" }),
    own("gone", { server: "hunter2" }),
  ];
  for (const h of [...kept, ...lost]) holdChange(h);
  transport.onConnection(false, "update");
  greet("1.0.0");
  plugins({
    up: { config: fields({ server: text, apiKey: secret }), system_config: fields({ systemId: { type: "integer" } }) },
    list: { config: fields({ to: { type: "array", items: fields({ name: text, on: { type: "boolean" }, login: fields({ password: secret }) }) } }) },
    site: { config: fields({ key: text }), system_config: fields({ key: secret }) },
    old: { config: fields({ server: text }) },
    broken: null,
  });
  mock.timers.tick(3000);
  assert.equal(loads, 1);
  const went = JSON.parse(store.get("trp.kept")!);
  assert.deepEqual(went.held, kept);
  assert.deepEqual(went.dropped, ["up", "list", "site", "old", "broken", "gone"]);
  assert.doesNotMatch(wrote, /hunter2/);
  for (const h of snapshot().held) dropHeld(h.form);
});

test("any other version's greeting does it, a connection just lost too, and not for ever", () => {
  // (This page is 1.0.0's again by now.)
  store.clear();
  for (const [i, v] of ["2.0.0", "1.0.0", "2.0.0", "1.0.0"].entries()) {
    transport.onConnection(false, "lost");
    greet(v);
    assert.equal(snapshot().updating?.to, v);
    mock.timers.tick(3000);
    assert.equal(loads, i + 1);
  }
  transport.onConnection(false, "lost");
  greet("2.0.0");
  mock.timers.tick(3000);
  assert.equal(loads, 4, "two recorders in turn at one address: enough");
  assert.equal(snapshot().updating, null);
  assert.equal(snapshot().notice, "The recorder is v2.0.0 now. Reload this page.");
  setNotice(null);
});

test("a tab without storage loads itself again all the same", () => {
  const was = globalThis.sessionStorage;
  Object.defineProperty(globalThis, "sessionStorage", { configurable: true, get: () => { throw new Error("denied"); } });
  assert.equal(loadAgain(), true);
  Object.defineProperty(globalThis, "sessionStorage", { configurable: true, writable: true, value: was });
  assert.equal(loads, 1);
});

test("an edit is saved before the recorder goes: the one waiting to be sent, and those made till then", () => {
  transport.onConnection(false, "lost");
  greet("1.0.0");
  updateConfig((c) => void (c.recording.minCallS = 7));
  assert.deepEqual(sent(() => transport.onMessage(update("trying"))), [], "recording goes on: no hurry");
  assert.deepEqual(sent(() => transport.onMessage(update("stopping"))), ["setConfig"]);
  transport.onMessage({ type: "configSaved", version: 2 });
  assert.deepEqual(sent(() => { updateConfig((c) => void (c.recording.minCallS = 8)); mock.timers.tick(1); }), ["setConfig"]);
  transport.onMessage({ type: "configSaved", version: 3 });
});

test("how one failed is put away for good, and said again if it fails again", () => {
  const failed = update("failed", { message: "no" });
  transport.onConnection(false, "lost");
  greet("1.0.0", failed);
  assert.equal(snapshot().updateSeen, null);
  putUpdateAway();
  const seen = snapshot().updateSeen;
  assert.ok(seen);
  transport.onConnection(false, "lost");
  greet("1.0.0", failed);
  assert.equal(snapshot().updateSeen, seen, "the same one, at each greeting");
  transport.onMessage(update("finding"));
  transport.onMessage(failed);
  assert.equal(snapshot().updateSeen, null, "another try that failed the same way");
  // (While one is under way there's nothing to put away.)
  transport.onMessage(update("downloading"));
  putUpdateAway();
  assert.equal(snapshot().updateSeen, null);
});

test("what a greeting means", () => {
  const said = (stage: UpdateState["stage"]): UpdateState => ({ stage, version: "2.0.0" });
  assert.equal(greeted("1.0.0", null, false, null), "on", "the first greeting: the page's own");
  assert.equal(greeted("1.0.0", "1.0.0", false, null), "on");
  assert.equal(greeted("2.0.0", "1.0.0", false, null), "load");
  assert.equal(greeted("2.0.0", "1.0.0", true, null), "load");
  assert.equal(greeted("1.0.0", "1.0.0", true, said("restarting")), "wait");
  assert.equal(greeted("1.0.0", "1.0.0", true, said("failed")), "on");
  assert.equal(greeted("1.0.0", "1.0.0", true, null), "on");
  assert.equal(greeted("1.0.0", "1.0.0", true, said("finding")), "on", "another try, begun since");
});

test("the badge, and a failure that's old news", () => {
  const newer = { version: "2.0.0", url: "https://example.com" };
  const failed: UpdateState = { stage: "failed", version: "2.0.0" };
  assert.equal(badge(null, null), null);
  assert.equal(badge(newer, null), "v2.0.0 available");
  assert.equal(badge(newer, failed), "v2.0.0 available");
  assert.equal(badge(null, failed), null);
  assert.equal(badge(null, { stage: "finding" }), "Updating…", "one that wasn't asked for from a page, with the check for updates off");
  assert.equal(badge(newer, { stage: "ready", version: "2.0.1" }), "v2.0.1 ready");
  assert.equal(lastSaid({ ...newer, version: "2.0.1" }, failed), null, "a newer release than the one that failed");
  assert.equal(lastSaid(newer, failed), failed);
  assert.equal(lastSaid(null, failed), failed);
});

test("how long the recorder may be gone, and what's said meanwhile", () => {
  assert.equal(lateAfter(null), 5 * MIN);
  assert.equal(lateAfter(0), 15 * MIN);
  assert.equal(lateAfter(1 << 30), (15 + 21) * MIN, "a big store, copied and brought up to date");
  const u = { from: "1.0.0", to: "2.0.0", since: 0, lateMs: 5 * MIN, here: false };
  assert.match(waitingText(u, 1000), /comes back by itself/);
  assert.match(waitingText(u, 2 * MIN), /a few minutes\. If v2\.0\.0 doesn't work here, v1\.0\.0 comes back/);
  assert.match(waitingText({ ...u, to: null }, 2 * MIN), /If the new version doesn't/);
  assert.match(waitingText(u, 5 * MIN + 1), /hasn't come back yet\..*start Trunk Recorder Pro.*keeps trying/);
  assert.match(waitingText({ ...u, here: true }, 6 * MIN), /loads again/);
});
