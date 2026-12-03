// The Listen page's scanner (listen.ts): a system's calls heard whichever of
// its sites they were kept from, and talkgroups switched on are heard. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, newSystem } from "./config.ts";
import { snapshot, transport } from "./controller.ts";
import { ListenPage, Talkgroups } from "./dash/Listen.tsx";
import { avoid, readSelection, setAll, setFeed, setTalkgroupsOn, wanted } from "./listen.ts";
import type { CallEntry, EngineStatus, FromRecorder, SiteIdentity, SiteStatus } from "./protocol.ts";
import { readTalkgroupFile } from "./talkgroups.ts";

const CSV = (rows: string) => readTalkgroupFile(`Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category\n${rows}`).talkgroups;
const call = (site: string, talkgroup: number, tag = "", at = Date.now()): CallEntry =>
  ({ path: `dcfd/${talkgroup}-${at}`, record: { short_name: "dcfd", site, talkgroup, talkgroup_tag: tag, start_time_ms: at, call_length_ms: 4000, encrypted: 0 } }) as unknown as CallEntry;

test("readSelection: what this browser kept, or none", () => {
  const kept = { offSystems: ["other"], offTalkgroups: ["dcfd:200", 7], hold: { system: "dcfd", talkgroup: 9 }, avoid: { "dcfd:4": 0 } };
  const sel = readSelection(kept);
  assert.deepEqual(sel, { offSystems: ["other"], offTalkgroups: ["dcfd:200"], hold: { system: "dcfd", talkgroup: 9 }, avoid: { "dcfd:4": 0 } });
  assert.deepEqual(readSelection(null), { offSystems: [], offTalkgroups: [], hold: null, avoid: {} });
  assert.ok(!wanted({ ...sel, hold: null }, call("south", 200)), "kept from either site, the system's choice");
});

/** The recorder says hello with dcfd, a system of two sites, and is running them. */
function twoSites(): void {
  const c = defaultConfig();
  const dcfd = newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_000_000] });
  dcfd.sites.push({ ...dcfd.sites[0], name: "south", controlChannelsHz: [851_500_000] });
  c.systems.push(dcfd);
  transport.onConnection(true);
  // The greeting: how things are, then hello.
  const greeting: FromRecorder[] = [
    { type: "state", phase: "running", error: null, ended: false, restartNeeded: false },
    { type: "config", config: c, version: 1 },
    { type: "history", entries: [], dropped: [] },
    { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers", "plugins", "interfaces", "host", "keys"] },
  ];
  for (const m of greeting) transport.onMessage(m);
  transport.onMessage({ type: "talkgroups", system: "dcfd", talkgroups: CSV("100,64,Fire Dispatch,D,Fire,,\n200,c8,EMS,D,EMS,,\n300,12c,Tac 3,D,Tac,,") });
  const id = (site: number): SiteIdentity => ({ nac: null, wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site });
  const site = (index: number, name: string): SiteStatus =>
    ({ index, name, nowS: 1, controlChannelHz: 851_000_000 + index * 500_000, source: 0, identity: id(index + 1), good: 1, bad: 0, modulation: null, activeCalls: 0, recording: 0, callsConcluded: 0, mismatch: null, adjacent: [] });
  const systems = [{ index: 0, shortName: "dcfd", activeCalls: 0, recording: 0, callsConcluded: 0, sites: [site(0, "dcfd"), site(1, "south")] }];
  transport.onMessage({ type: "status", status: { systems, recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
}
const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
// (The page's own tab, with what the page selects of the store: not the whole store.)
const tgList = () => text(renderToString(<ListenPage tab="talkgroups" />));
const concluded = (c: CallEntry) => transport.onMessage({ type: "concluded", entry: c });
const showing = () => text(renderToString(<ListenPage />));

test("Listen: a system of sites has one talkgroup list, and a talkgroup switched on plays from either site", () => {
  twoSites();
  const list = tgList();
  assert.match(list, /dcfd 2 sites 3 of 3 talkgroups/);
  assert.equal(list.match(/of \d+ talkgroups/g)?.length, 1, "one system, not one per site");

  // Everything off, then only Fire Dispatch on.
  const known = ["dcfd:100", "dcfd:200", "dcfd:300"];
  setAll(false, ["dcfd"], known);
  setTalkgroupsOn(["dcfd:100"], true, known);
  setFeed(true);
  concluded(call("south", 200, "EMS", 1));
  assert.match(showing(), /Scanning…/, "EMS is off");
  concluded(call("south", 100, "Fire Dispatch", 2));
  assert.match(showing(), /Fire Dispatch .*TGID 100/, "kept from south, plays");

  // Avoided, it doesn't play; switched on again, it does.
  avoid(0);
  concluded(call("dcfd", 100, "Fire Dispatch", 3));
  assert.match(showing(), /Scanning…/);
  setTalkgroupsOn(["dcfd:100"], true, known);
  concluded(call("dcfd", 100, "Fire Dispatch", 4));
  assert.match(showing(), /Fire Dispatch .*TGID 100/);
  setFeed(false);
});

test("Listen: a system whose audio isn't kept has no talkgroups to pick, and says why", () => {
  twoSites();
  const c = structuredClone(snapshot().config!);
  const wmata = newSystem(c, { shortName: "wmata", controlChannelsHz: [489_000_000] });
  wmata.recording = { archiveWav: false, archiveM4a: false };
  c.systems.push(wmata);
  transport.onMessage({ type: "config", config: c, version: 2 });
  transport.onMessage({ type: "talkgroups", system: "wmata", talkgroups: CSV("32784,8010,Red Line,D,Rail,,") });
  concluded({ ...call("wmata", 32784, "Red Line"), path: "wmata/32784-1", record: { ...call("wmata", 32784).record, short_name: "wmata" }, audio: false } as CallEntry);
  const list = tgList();
  assert.doesNotMatch(list, /Red Line/, "none of its talkgroups");
  assert.match(list, /dcfd 2 sites/, "the others still are");
  assert.match(showing(), /wmata.*no audio kept.*Its calls&#x27; audio is deleted/);
  // Kept again, it's back and the card goes.
  wmata.recording = {};
  transport.onMessage({ type: "config", config: c, version: 3 });
  assert.match(tgList(), /Red Line/);
  assert.doesNotMatch(showing(), /isn&#x27;t here/);
});

test("Listen: a data call is listed for what was decoded from it, as it comes", () => {
  twoSites();
  setAll(true, ["dcfd", "pagers"], ["dcfd:100", "dcfd:200", "dcfd:300", "pagers:1"]);
  const page = { ...call("pagers", 1, "Fire paging", 9), path: "pagers/1-9", audio: false } as CallEntry;
  page.record = { ...page.record, short_name: "pagers", transmission_id: "pagers-1-0-1700000009000" };
  concluded(page);
  assert.doesNotMatch(showing(), /Fire paging/, "no audio and nothing decoded yet: not listed");
  transport.onMessage({ type: "product", transmission_id: "pagers-1-0-1700000009000", by: "pager", time: 1_700_000_009.5, kind: "page", data: { protocol: "pocsag", baud: 1200, address: 1234567, function: 3, format: "alpha", text: "ENGINE 4 RESPOND 12 MAIN ST" } });
  assert.match(showing(), /Fire paging .*POCSAG 1234567 F3 ENGINE 4 RESPOND 12 MAIN ST/);
  // A transcript of a voice call, under it.
  const fire = { ...call("dcfd", 100, "Fire Dispatch", 10), products: [{ transmission_id: "t", by: "whisper", time: 1, kind: "transcript", data: { text: "Engine 4 on scene" } }] } as CallEntry;
  concluded(fire);
  assert.match(showing(), /Fire Dispatch .*Text Engine 4 on scene/);
});

test("Listen: a call heard on two sites shows each site's copy, and why the one kept was kept", () => {
  twoSites();
  setAll(true, ["dcfd"], ["dcfd:100", "dcfd:200", "dcfd:300"]);
  const c = call("dcfd", 300, "Fire Ops", 11);
  c.record = {
    ...c.record,
    clean_voice_pct: 95.3,
    signal: -62.4,
    snr: 21,
    end_reason: "terminator",
    copies: [
      { site_id: 1, site: "dcfd", source: 0, fate: "mostAudio", audio_ms: 4300, clean_ms: 4100, frames: 215, bad_frames: 10, error_count: 12, signal: -62.4, snr: 21 },
      { site_id: 2, site: "south", source: 1, fate: "duplicate", preferred: true, audio_ms: 4300, clean_ms: 2700, frames: 215, bad_frames: 80, error_count: 300, signal: -79, snr: 6 },
    ],
  };
  concluded(c);
  const page = showing();
  assert.match(page, /Fire Ops .*95 % clean 2 sites Kept · Most clean audio/);
  assert.match(page, /Signal -62 dB SNR 21 dB Ended Terminator/);
  assert.match(page, /dcfd .*4\.1 s 12 -62 21 Kept · Most clean audio south Preferred .*2\.7 s 300 -79 6 Duplicate/);
  // One site: how clean, and no table of sites.
  concluded({ ...call("dcfd", 300, "Fire Ops 2", 12), record: { ...call("dcfd", 300, "Fire Ops 2", 12).record, clean_voice_pct: 60, copies: [{ site: "dcfd", source: 0, fate: "only", audio_ms: 1000, clean_ms: 600, frames: 50, bad_frames: 20, error_count: 9, signal: null, snr: null }] } });
  assert.match(showing(), /Fire Ops 2 .*60 % clean Signal/);
});
