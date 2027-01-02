// Sharing a system with the community directory: the switch says what is
// shared (and what isn't), how the last share went, links to the directory,
// and the config keeps the link. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeSystem } from "./config.ts";
import { shareNow, snapshot, transport } from "./controller.ts";
import type { Config, EngineStatus, ShareStatus, System } from "./protocol.ts";
import { directoryUrl, ShareSystem } from "./ShareSystem.tsx";

function connected(systems: System[], share: ShareStatus | null = null): Config {
  transport.send = () => {};
  transport.onConnection(true);
  const config = { ...defaultConfig(), systems };
  transport.onMessage({ type: "config", config, version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] });
  const status = systems.map((s, index) => ({ index, shortName: s.shortName, activeCalls: 0, recording: 0, callsConcluded: 0, share, sites: [] }));
  transport.onMessage({ type: "status", status: { systems: status, recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
  return snapshot().config!;
}

/** A P25 system with an FCC call sign (sharing needs one, for now). */
const p25 = (more: Partial<System> = {}) => normalizeSystem({ shortName: "dcfd", type: "p25", controlChannelsHz: [857_987_500], fcc: { "857987500": { callSign: "WPXT459", from: "air" } }, ...more });

test("Share: the switch is there without an FCC call sign (switching it on asks Identify); on in the file, it says it waits for one", () => {
  const c = connected([p25({ fcc: {} })]);
  const html = renderToString(<ShareSystem c={c} i={0} />);
  assert.ok(html.includes("Share in the Directory"), html);
  assert.ok(!html.includes("checked"));
  const d = connected([p25({ fcc: {}, share: true })]);
  assert.ok(renderToString(<ShareSystem c={d} i={0} />).includes("Needs a call sign"));
});

test("Share: the switch says what goes to the directory, and not radio names or a location", () => {
  const c = connected([p25()]);
  const html = renderToString(<ShareSystem c={c} i={0} />);
  assert.ok(html.includes("Share in the Directory"), html);
  assert.ok(html.includes("your talkgroup list&#x27;s names") || html.includes("your talkgroup list's names"), html);
  assert.ok(html.includes("Not radio names, keys or where you are"));
  assert.ok(!html.includes("checked"), "off until switched on");
});

test("Share: site names go too unless switched off", () => {
  const box = (sys: System) => /<input[^>]*type="checkbox"[^>]*>(?=<span class="toggle-text"><span>Share site names)/.exec(renderToString(<ShareSystem c={connected([sys])} i={0} />).replace(/<!-- -->/g, ""))?.[0];
  assert.equal(box(p25()), undefined, "not asked while it isn't shared");
  assert.ok(box(p25({ share: true }))?.includes("checked"), "on by default");
  const off = box(p25({ share: true, shareSiteNames: false }));
  assert.ok(off && !off.includes("checked"), off);
});

test("Share: talkgroup names go too unless switched off", () => {
  const box = (sys: System) => /<input[^>]*type="checkbox"[^>]*>(?=<span class="toggle-text"><span>Share talkgroup names)/.exec(renderToString(<ShareSystem c={connected([sys])} i={0} />).replace(/<!-- -->/g, ""))?.[0];
  assert.equal(box(p25()), undefined, "not asked while it isn't shared");
  assert.ok(box(p25({ share: true }))?.includes("checked"), "on by default");
  const off = box(p25({ share: true, shareTalkgroups: false }));
  assert.ok(off && !off.includes("checked"), off);
  assert.equal(normalizeSystem({ shortName: "a", shareTalkgroups: false }).shareTalkgroups, false, "kept off in the config");
  assert.equal(normalizeSystem({ shortName: "a", shareTalkgroups: true }).shareTalkgroups, undefined, "on: said by nothing");
});

test("Share: shared, with when and a link to its page in the directory", () => {
  const sys = p25({ share: true, directory: { id: "sys_abc" } });
  const c = connected([sys], { state: "shared", lastShared: Date.now() - 3600_000, error: null });
  const html = renderToString(<ShareSystem c={c} i={0} />);
  assert.ok(html.includes("Shared <span class=\"fig\"><b>1 h ago</b>") || html.includes("Shared <span class=\"fig\"><b>60 m ago</b>"), html);
  assert.ok(html.includes("https://trunkrecorder.pro/directory/systems/sys_abc"));
  assert.equal(directoryUrl({ ...c, server: { ...c.server, trpApi: "http://localhost:8790/" } }, "sys_abc"), "http://localhost:8790/directory/systems/sys_abc");
});

test("Share: its error, and conventional-only protocols can't be shared", () => {
  let c = connected([p25({ share: true })], { state: "error", lastShared: null, error: "Too many shares" });
  const failed = renderToString(<ShareSystem c={c} i={0} />);
  assert.ok(failed.includes("Not shared</span>") && failed.includes("Too many shares"), failed);
  assert.ok(failed.includes("Trying again") && !failed.includes("Try now"), failed);
  c = connected([normalizeSystem({ shortName: "ed", type: "edacs", fcc: { "851012500": { callSign: "WQAA123" } } })]);
  const html = renderToString(<ShareSystem c={c} i={0} />);
  assert.ok(html.includes("Not for EDACS yet"), html);
});

test("Share: one that failed says when it's tried again, and Try now asks for it", () => {
  const c = connected([p25({ id: 4, share: true })], { state: "error", lastShared: null, error: "No answer.", retryS: Date.now() / 1000 + 1200 });
  const html = renderToString(<ShareSystem c={c} i={0} />).replace(/<!-- -->/g, "");
  assert.ok(html.includes('Retry in <span class="fig"><b>20 m</b>') && html.includes("Try now</button>"), html);
  const sent: unknown[] = [];
  transport.send = (m) => void sent.push(m);
  shareNow(4);
  assert.deepEqual(sent, [{ type: "shareNow", system: 4 }]);
});

test("Share: the config keeps the switch and the directory's link", () => {
  const sys = normalizeSystem({ shortName: "dcfd", type: "p25", share: true, directory: { id: "sys_abc", rev: 4, sharedAt: 1 } as never, sites: [{ name: "north", directoryId: "site_n", controlChannelsHz: [1] }] });
  assert.equal(sys.share, true);
  assert.deepEqual(sys.directory, { id: "sys_abc" }, "only its ID: what sharing did is kept beside the config");
  assert.equal(sys.sites[0].directoryId, "site_n");
  assert.equal(normalizeSystem({ shortName: "x", type: "p25", share: false }).share, undefined);
});

