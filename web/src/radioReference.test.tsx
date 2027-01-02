// RadioReference (#138): signing in from the web page (the login goes to the recorder, never
// back), linking any kind of trunked system by its page or the System ID heard, a conventional
// system by its subcategories, and what an update did. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeConventional, normalizeSystem } from "./config.ts";
import { lookupCallSigns, lookupLicenses, radioReferenceChannels, radioReferenceFind, radioReferenceSignIn, radioReferenceUpdate, snapshot, transport } from "./controller.ts";
import type { Conventional, EngineStatus, RadioReferenceStatus, System, ToRecorder } from "./protocol.ts";
import { RadioReferenceConventional, RadioReferenceTrunked, updatedLine } from "./RadioReference.tsx";
import { rrNumber, rrNumbers } from "./rrLinks.ts";

/** Connected, with `systems` and `conventional`, RadioReference as `rr` says (none: not told, as a View user or the browser build). */
function connected(systems: System[], rr: RadioReferenceStatus | null, conventional: Conventional[] = [], sysId: number | null = null): ToRecorder[] {
  const sent: ToRecorder[] = [];
  transport.send = (m: ToRecorder) => void sent.push(m);
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: { ...defaultConfig(), systems, conventional }, version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] });
  const sites = sysId === null ? [] : [{ identity: { sysId } }];
  const status = systems.map((s, index) => ({ index, shortName: s.shortName, activeCalls: 0, recording: 0, callsConcluded: 0, sites }));
  transport.onMessage({ type: "status", status: { systems: status, recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
  if (rr) transport.onMessage({ type: "radioReference", ...rr });
  return sent;
}

const page = (el: React.ReactElement) => renderToString(el).replace(/<!-- -->/g, "");
const kinds = ["p25", "smartnet", "dmr", "nxdn", "edacs", "ltr", "tetra"] as const;
const sys = (type: System["type"], more: Partial<System> = {}) => normalizeSystem({ id: 4, shortName: "dcfd", type, controlChannelsHz: [857_987_500], ...more });
const signedOut: RadioReferenceStatus = { appKey: true, updates: {} };
const signedIn: RadioReferenceStatus = { appKey: true, account: { username: "luke", premiumUntil: "12-31-2027" }, updates: {} };

test("RadioReference: numbers from a page's address or typed", () => {
  assert.equal(rrNumber("6999", "sid"), 6999);
  assert.equal(rrNumber("https://www.radioreference.com/db/sid/6999", "sid"), 6999);
  assert.equal(rrNumber("https://www.radioreference.com/apps/db/?sid=6999", "sid"), 6999);
  assert.equal(rrNumber("https://www.radioreference.com/db/subcat/12345", "subcat"), 12345);
  assert.equal(rrNumber("https://www.radioreference.com/db/browse/ctid/1", "sid"), null, "a county page isn't a system");
  assert.deepEqual(rrNumbers("123, https://www.radioreference.com/db/subcat/456\n123", "subcat"), [123, 456]);
});

test("RadioReference: not shown where the recorder doesn't say (a View user, the browser build)", () => {
  connected([sys("p25")], null);
  assert.equal(page(<RadioReferenceTrunked sys={snapshot().config!.systems[0]} i={0} />), "");
});

test("RadioReference: signed out, every system kind offers a sign-in, its password sent only to the recorder", async () => {
  for (const kind of kinds) {
    connected([sys(kind)], signedOut);
    const html = page(<RadioReferenceTrunked sys={snapshot().config!.systems[0]} i={0} />);
    assert.match(html, /Sign in to RadioReference/, kind);
    assert.match(html, /type="password"/, kind);
    assert.ok(!html.includes("App key"), "this build has one");
  }
  connected([sys("p25")], { ...signedOut, appKey: false });
  assert.match(page(<RadioReferenceTrunked sys={snapshot().config!.systems[0]} i={0} />), /App key/, "a build without one asks for it");
  const sent = connected([sys("p25")], signedOut);
  const done = radioReferenceSignIn("luke", "hunter2");
  const m = sent.find((x) => x.type === "radioReferenceSignIn") as Extract<ToRecorder, { type: "radioReferenceSignIn" }>;
  assert.deepEqual([m.username, m.password, "appKey" in m], ["luke", "hunter2", false]);
  transport.onMessage({ type: "radioReferenceDone", id: m.id, error: null });
  assert.equal(await done, null);
});

test("RadioReference: signed in, any trunked kind links by its page; P25 and SmartNet also by the System ID heard", () => {
  for (const kind of kinds) {
    connected([sys(kind)], signedIn, [], kind === "p25" || kind === "smartnet" ? 0x3a9 : null);
    const html = page(<RadioReferenceTrunked sys={snapshot().config!.systems[0]} i={0} />);
    assert.match(html, /luke.*premium until 12-31-2027.*Sign out/, kind);
    assert.match(html, /Its RadioReference page, or sid/, kind);
    assert.match(html, /Take talkgroups/, kind);
    assert.equal(html.includes("Find System ID 3A9"), kind === "p25" || kind === "smartnet", kind);
  }
});

test("RadioReference: a linked system says how its last update went, with Update now and Keep updated", async () => {
  const at = Date.now() / 1000 - 7200;
  const updates = { 4: { sid: 6999, at, succeededAt: at, merged: { added: 212, updated: 3, kept: 2, removed: 1 }, sitesNamed: 2 } };
  const sent = connected([sys("p25", { radioReference: { sid: 6999, keepUpdated: true } })], { ...signedIn, updates });
  const html = page(<RadioReferenceTrunked sys={snapshot().config!.systems[0]} i={0} />);
  assert.match(html, /RadioReference system 6999 ↗/);
  assert.match(html, /https:\/\/www.radioreference.com\/db\/sid\/6999/);
  assert.match(html, /Updated 2 h ago: 212 added · 3 renamed · 2 yours kept · 1 removed · 2 sites named/);
  assert.match(html, /Update now/);
  assert.match(html, /<input[^>]*checked[^>]*><span class="toggle-text"><span>Keep updated/);
  const done = radioReferenceUpdate(4, 6999);
  const m = sent.find((x) => x.type === "radioReferenceUpdate")!;
  assert.deepEqual(m, { type: "radioReferenceUpdate", id: (m as { id: number }).id, system: 4, sid: 6999 });
  transport.onMessage({ type: "radioReferenceDone", id: (m as { id: number }).id, error: "RadioReference didn't take the login: expired" });
  assert.equal(await done, "RadioReference didn't take the login: expired");
  assert.equal(updatedLine({ sid: 1, at: 0, succeededAt: 0, merged: { added: 0, updated: 0, kept: 0, removed: 0 }, sitesNamed: 0 }, "talkgroups"), "No talkgroups changed");
});

test("RadioReference: a rename not saved yet keeps a system's status, and a failed update says when it was last taken", () => {
  const now = Date.now() / 1000;
  const updates = { 4: { sid: 6999, at: now - 60, succeededAt: now - 3 * 86400, merged: { added: 5, updated: 0, kept: 0, removed: 0 }, sitesNamed: 0, error: "RadioReference didn't take the login: expired" } };
  connected([sys("p25", { radioReference: { sid: 6999, keepUpdated: true } })], { ...signedIn, updates });
  const html = page(<RadioReferenceTrunked sys={{ ...snapshot().config!.systems[0], shortName: "renamed" }} i={0} />);
  assert.match(html, /Not updated 1 m ago: RadioReference didn(&#x27;|')t take the login: expired · last taken 3 d ago/);
});

test("Every question to the recorder is answered once, by its id, or says there was no answer", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const sent = connected([sys("p25")], signedIn);
  const [a, b] = [radioReferenceFind(0x3a9), lookupCallSigns(["KNJA391"])];
  const [ia, ib] = sent.slice(-2).map((m) => (m as { id: number }).id);
  assert.notEqual(ia, ib, "one count of ids for them all");
  transport.onMessage({ type: "callSignResult", id: ib, results: [], error: "HTTP 500" });
  assert.deepEqual(await b, { results: [], error: "HTTP 500" });
  t.mock.timers.tick(120_000);
  assert.deepEqual(await a, { systems: [], error: "No answer from the recorder." });
  const c = lookupLicenses(38, -77, 1000, []);
  t.mock.timers.tick(30_000);
  assert.deepEqual(await c, { results: [], error: "No answer from the license lookup." });
});

test("RadioReference: a conventional system takes the channels of the subcategories given", async () => {
  const conv = normalizeConventional({ id: 5, shortName: "county", channels: [] });
  const sent = connected([], signedIn, [conv]);
  let html = page(<RadioReferenceConventional v={snapshot().config!.conventional[0]} k={0} />);
  assert.match(html, /Subcategory pages or numbers/);
  assert.match(html, /Take channels/);
  const done = radioReferenceChannels(5, [123, 456]);
  const m = sent.find((x) => x.type === "radioReferenceChannels") as Extract<ToRecorder, { type: "radioReferenceChannels" }>;
  assert.deepEqual([m.system, m.subcats], [5, [123, 456]]);
  transport.onMessage({ type: "radioReferenceDone", id: m.id, error: null });
  assert.equal(await done, null);
  // Linked: its subcategories' pages; a channel file's channels aren't taken over.
  connected([], { ...signedIn, updates: { 5: { sid: 0, subcats: [123], at: Date.now() / 1000, succeededAt: Date.now() / 1000, merged: { added: 14, updated: 0, kept: 2, removed: 0 }, sitesNamed: 0 } } }, [{ ...conv, radioReference: { subcats: [123] } }]);
  html = page(<RadioReferenceConventional v={snapshot().config!.conventional[0]} k={0} />);
  assert.match(html, /db\/subcat\/123/);
  assert.match(html, /Updated just now: 14 added · 2 yours kept/);
  connected([], signedIn, [{ ...conv, channelFile: "county.csv" }]);
  assert.match(page(<RadioReferenceConventional v={snapshot().config!.conventional[0]} k={0} />), /channel file/);
});

test("RadioReference: the config keeps a system's link and who named a site", () => {
  const s = normalizeSystem({ shortName: "a", type: "dmr", radioReference: { sid: 12, keepUpdated: false }, sites: [{ name: "North", nameOrigin: { kind: "radioReference", at: 5 }, controlChannelsHz: [1] }] } as unknown as Partial<System>);
  assert.deepEqual(s.radioReference, { sid: 12 });
  assert.equal(s.sites[0].nameOrigin?.kind, "radioReference");
  assert.equal(normalizeSystem({ shortName: "a", radioReference: { sid: 0 } } as Partial<System>).radioReference, undefined);
});
