// The Listen page's scanner (listen.ts): a system's calls heard whichever of
// its sites they were kept from, and talkgroups switched on are heard. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, newSystem, sourceTitle } from "./config.ts";
import { snapshot, transport } from "./controller.ts";
import { RADIO_GONE } from "./dash/CallQuality.tsx";
import { callMatches, ListenPage, Talkgroups } from "./dash/Listen.tsx";
import { avoid, clearFound, loadRadios, playNow, readSelection, setAll, setFeed, setSites, setTalkgroupsOn, useListen, wanted } from "./listen.ts";
import type { CallEntry, EngineStatus, FromRecorder, SiteIdentity, SiteStatus, ToRecorder } from "./protocol.ts";
import { radiosNamed } from "./units.ts";
import { readTalkgroupFile } from "./talkgroups.ts";

const CSV = (rows: string) => readTalkgroupFile(`Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category\n${rows}`).talkgroups;
const call = (site: string, talkgroup: number, tag = "", at = Date.now()): CallEntry =>
  ({ path: `dcfd/${talkgroup}-${at}`, record: { short_name: "dcfd", site, talkgroup, talkgroup_tag: tag, start_time_ms: at, call_length_ms: 4000, encrypted: 0 } }) as unknown as CallEntry;

test("readSelection: what this browser kept, or none", () => {
  const kept = { offSystems: ["other"], offTalkgroups: ["dcfd:200", 7], hold: { system: "dcfd", talkgroup: 9 }, avoid: { "dcfd:4": 0 } };
  const sel = readSelection(kept);
  assert.deepEqual(sel, { offSystems: ["other"], offTalkgroups: ["dcfd:200"], onlySites: {}, hold: { system: "dcfd", talkgroup: 9 }, avoid: { "dcfd:4": 0 } });
  assert.deepEqual(readSelection({ onlySites: { dcfd: [2, "x"], other: [], bad: 7 } }).onlySites, { dcfd: [2] }, "a system with no site picked isn't kept");
  assert.deepEqual(readSelection(null), { offSystems: [], offTalkgroups: [], onlySites: {}, hold: null, avoid: {} });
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
    ({ index, siteId: index + 1, key: index ? `sys/dcfd/site/${name}` : "sys/dcfd", name, nowS: 1, controlChannelHz: 851_000_000 + index * 500_000, source: 0, identity: id(index + 1), good: 1, bad: 0, modulation: null, activeCalls: 0, recording: 0, callsConcluded: 0, mismatch: null, adjacent: [] });
  const systems = [{ index: 0, id: 1, key: "sys/dcfd", shortName: "dcfd", activeCalls: 0, recording: 0, callsConcluded: 0, sites: [site(0, "dcfd"), site(1, "south")] }];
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

test("Listen: with a site picked, the calls it heard play, whichever site's copy was kept (#524)", () => {
  twoSites();
  const c = structuredClone(snapshot().config!);
  c.systems[0].sites.forEach((x, i) => (x.id = i + 1));
  const configIs = (config: typeof c, version: number) => transport.onMessage({ type: "config", config, version });
  configIs(c, 2);
  setAll(true, [], []);
  const sel = () => {
    let at!: ReturnType<typeof readSelection>;
    const Read = () => ((at = useListen((x) => x.sel)), null);
    renderToString(<Read />);
    return at;
  };
  type Copies = NonNullable<CallEntry["record"]["copies"]>;
  const kept = (site_id: number, copies: Partial<Copies[number]>[] = []) => {
    const e = call(site_id === 1 ? "dcfd" : "south", 100, "Fire Dispatch", 20);
    return { ...e, record: { ...e.record, site_id, copies: copies as Copies } };
  };
  const both = kept(1, [{ site_id: 1, fate: "mostAudio" }, { site_id: 2, fate: "duplicate" }]);
  const short = kept(1, [{ site_id: 1, fate: "only" }, { site_id: 2, fate: "ownAudio", not_saved: "short" }]);
  const apart = [{ site_id: 1, fate: "mostAudio" }, { site_id: 2, fate: "ownAudio" }] as const;
  assert.ok(wanted(sel(), kept(1)) && wanted(sel(), kept(2)), "every site's, none picked");
  assert.match(renderToString(<ListenPage tab="talkgroups" />), /aria-pressed="true">All<.*aria-pressed="false">south</);

  setSites("dcfd", [2]);
  assert.match(renderToString(<ListenPage tab="talkgroups" />), /aria-pressed="false">All<.*aria-pressed="true">south</);
  assert.match(tgList(), /some off/);
  assert.ok(wanted(sel(), kept(2)) && !wanted(sel(), kept(1)), "only south's");
  assert.ok(wanted(sel(), both), "south heard it too: the best copy, dcfd's, plays");
  assert.ok(wanted(sel(), short), "south's copy wasn't saved: dcfd's stands for it");
  assert.ok(!wanted(sel(), kept(1, [...apart])) && wanted(sel(), kept(2, [...apart])), "both copies saved: south's own plays, once");
  assert.ok(!wanted({ ...sel(), hold: { system: "dcfd", talkgroup: 100 } }, kept(1)), "a hold is of the sites picked");
  const elsewhere = { ...kept(1), record: { ...kept(1).record, short_name: "other" } };
  assert.ok(wanted(sel(), elsewhere), "another system's calls aren't touched");

  // The site renamed, it's still picked; gone from Setup, every site's calls are heard again.
  c.systems[0].sites[1].name = "southside";
  configIs(structuredClone(c), 3);
  assert.deepEqual(sel().onlySites, { dcfd: [2] });
  c.systems[0].sites[1] = { ...c.systems[0].sites[1], id: 3, name: "west" };
  configIs(structuredClone(c), 4);
  assert.deepEqual(sel().onlySites, {});
  // All on: every site's too.
  setSites("dcfd", [3]);
  setAll(true, [], []);
  assert.deepEqual(sel().onlySites, {});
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
  // Each copy names its radio by id: one in Setup, one removed since.
  const cfg = snapshot().config!;
  const radio = cfg.sources[0].id;
  const c = call("dcfd", 300, "Fire Ops", 11);
  c.record = {
    ...c.record,
    clean_voice_pct: 95.3,
    signal: -62.4,
    snr: 21,
    end_reason: "terminator",
    copies: [
      { site_id: 1, site: "dcfd", source_id: radio, fate: "mostAudio", audio_ms: 4300, clean_ms: 4100, frames: 215, bad_frames: 10, error_count: 12, signal: -62.4, snr: 21 },
      { site_id: 2, site: "south", source_id: 99, fate: "duplicate", preferred: true, audio_ms: 4300, clean_ms: 2700, frames: 215, bad_frames: 80, error_count: 300, signal: -79, snr: 6 },
    ],
  };
  concluded(c);
  const page = showing();
  assert.match(page, /Fire Ops .*95 % clean 2 sites Kept · Most clean audio/);
  assert.match(page, /Signal -62 dB SNR 21 dB Ended Terminator/);
  assert.match(page, /dcfd .*4\.1 s 12 -62 21 Kept · Most clean audio south Preferred .*2\.7 s 300 -79 6 Duplicate/);
  assert.ok(page.includes(`dcfd ${sourceTitle(cfg, 0)} `) && page.includes(`south Preferred ${RADIO_GONE} `), "each copy's radio by its id, a radio no longer in Setup said so");
  // One site: how clean, and no table of sites.
  concluded({ ...call("dcfd", 300, "Fire Ops 2", 12), record: { ...call("dcfd", 300, "Fire Ops 2", 12).record, clean_voice_pct: 60, copies: [{ site: "dcfd", fate: "only", audio_ms: 1000, clean_ms: 600, frames: 50, bad_frames: 20, error_count: 9, signal: null, snr: null }] } });
  assert.match(showing(), /Fire Ops 2 .*60 % clean Signal/);
});

test("Listen: the calls filter finds a call by a radio that talked on it, its ID as shown or its name (#180)", () => {
  const s = { config: null, units: {}, mdcUnits: { dcfd: { 7187: true as const } }, unitNames: { dcfd: [{ unit: "4242", name: "Engine 5" }] } };
  const c = call("dcfd", 100, "Fire Dispatch");
  const src = (id: number, tag = "", ota = "") => ({ src: id, time: 0, pos: 0, emergency: 0, signal_system: "", tag, tag_ota: ota });
  c.record = { ...c.record, srcList: [src(0), src(1013), src(4242), src(7187), src(55, "MEDIC 9"), src(66, "", "LADDER 2")] };
  const finds = (f: string) => callMatches(s, c, f);
  assert.ok(finds("1013"), "a radio's decimal ID, any radio on the call, not only the first");
  assert.ok(finds("engine 5"), "a radio named in the system's unit names");
  assert.ok(finds("1c13") && finds("0x1c13"), "an MDC1200 radio by the hex it's shown in");
  assert.ok(finds("medic"), "a talker alias heard on the call");
  assert.ok(finds("ladder"), "a talker alias heard over the air only (tag_ota)");
  assert.ok(finds("fire") && finds("100"), "the talkgroup, as before");
  assert.ok(!finds("9999") && !finds("truck"), "nothing else");
  // The same radio numbers on another system: that system's names and ID format, not dcfd's.
  const other = { ...c, path: "other/100-1", record: { ...c.record, short_name: "other" } };
  assert.ok(callMatches(s, other, "4242") && !callMatches(s, other, "engine 5"), "dcfd's name for 4242 isn't another system's");
  assert.ok(callMatches(s, other, "7187") && !callMatches(s, other, "1c13"), "an MDC1200 radio of dcfd's is in decimal elsewhere");
  const tac = call("dcfd", 3, "Tac");
  tac.record = { ...tac.record, srcList: [src(0)] };
  assert.ok(!callMatches(s, tac, "0"), "a talker not known (0) isn't a radio");
  // The box says so.
  assert.match(renderToString(<ListenPage />), /placeholder="Filter talkgroup, radio or text…"/);
});

test("Listen: the radios a filter names, to look up in the stored calls: an ID typed whole, or their names (#180)", () => {
  const names = { dcfd: [{ unit: "4242", name: "Engine 5" }, { unit: "/^1(\\d{3})$/", name: "Engine $1" }], wmata: [{ unit: "40745", name: "Rail Super 5" }] };
  const aliases = { dcfd: { 55: "MEDIC 9", 66: "RESCUE 5" } };
  const mdc = { dcfd: { 7187: true as const } };
  const named = (f: string, max?: number) => radiosNamed(f, names, aliases, mdc, max);
  assert.deepEqual(named("4242").radios, [{ unit: 4242 }], "an ID typed whole: on any system");
  assert.deepEqual(named("1c13").radios, [{ system: "dcfd", unit: 7187 }], "an MDC1200 radio by the hex it's shown in");
  assert.deepEqual(named("0x1c13").radios, [{ system: "dcfd", unit: 7187 }]);
  assert.deepEqual(named("engine").radios, [{ system: "dcfd", unit: 4242 }], "its own name; a pattern names too many to list");
  assert.deepEqual(named("super 5").radios, [{ system: "wmata", unit: 40745 }], "on its own system");
  assert.deepEqual(named("medic").radios, [{ system: "dcfd", unit: 55 }], "a talker alias heard");
  assert.deepEqual(named("me").radios, [], "names from 3 letters");
  assert.deepEqual(named("fire").radios, [], "no radio");
  assert.deepEqual(named("e 5", 1), { radios: [], over: 2 }, "too many: none, and how many");
});

test("Listen: a radio's stored calls are asked for a page at a time, apart from the calls loaded, and go when it's no longer named (#180)", async () => {
  const sent: ToRecorder[] = [];
  const send = transport.send;
  transport.send = (m) => void sent.push(m);
  const Found = () => <i>{useListen((x) => x.found.map((c) => c.path).join(" "))}</i>;
  const found = () => text(renderToString(<Found />)).trim();
  const answer = async (entries: CallEntry[], next?: string) => {
    const q = sent.at(-1) as Extract<ToRecorder, { type: "callsQuery" }>;
    transport.onMessage({ type: "callsResult", id: q.id, entries, ...(next ? { next } : {}) });
    await new Promise((r) => setTimeout(r, 0));
  };
  try {
    const radio = { system: "dcfd", unit: 4242 };
    loadRadios([radio]);
    assert.deepEqual(sent.map((m) => m.type === "callsQuery" && [m.system, m.unit, m.cursor, m.limit]), [["dcfd", 4242, undefined, 200]], "as a radio's page asks: by unit");
    await answer([call("dcfd", 7, "", 2000), call("dcfd", 8, "", 1000)], "c1");
    assert.equal(found(), "dcfd/7-2000 dcfd/8-1000");
    loadRadios([radio]);
    assert.equal(sent.length, 1, "asked once, however often the filter changes");
    loadRadios([radio], true);
    assert.deepEqual(sent.map((m) => m.type === "callsQuery" && m.cursor), [undefined, "c1"], "Load older: on from where it left off");
    await answer([call("dcfd", 9, "", 500)]);
    assert.equal(found(), "dcfd/7-2000 dcfd/8-1000 dcfd/9-500");
    loadRadios([radio], true);
    assert.equal(sent.length, 2, "no more of it");
    clearFound();
    assert.equal(found(), "");
    // A store that doesn't index calls by radio says so; its answer, the recent calls, isn't taken as the radio's.
    const Error = () => <i>{useListen((x) => x.radioError ?? "")}</i>;
    loadRadios([{ unit: 77 }]);
    const q = sent.at(-1) as Extract<ToRecorder, { type: "callsQuery" }>;
    transport.onMessage({ type: "callsResult", id: q.id, entries: [call("dcfd", 1)], error: "the store doesn't index calls by radio (Setup → Data): only the recent calls" });
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(found(), "");
    assert.match(text(renderToString(<Error />)), /index calls by radio/);
    loadRadios([{ unit: 77 }], true);
    assert.equal(sent.length, 3, "nothing more to ask");
    clearFound();
  } finally {
    transport.send = send;
  }
});

test("Listen: a call that carried a system's signals shows them by name, on its row and on the display, and is found by them (#289)", () => {
  twoSites();
  setAll(true, [], []);
  assert.doesNotMatch(showing(), /Signals only/, "no system has signals: no toggle");
  const c = structuredClone(snapshot().config!);
  c.systems[0].signals = [
    { id: "STA_4", name: "Station 4", pattern: "two_tone", tonesHz: [788.5, 879] },
    { id: "ALERT", pattern: "long", tonesHz: [1000] },
  ];
  transport.onMessage({ type: "config", config: c, version: 2 });
  // Heard in this order; OLD_PAGE is a signal dcfd had when the call was recorded, and has no longer.
  const paged = call("dcfd", 300, "Tac 3", 30);
  paged.record = { ...paged.record, signals: ["STA_4", "ALERT", "OLD_PAGE"] };
  const plain = call("dcfd", 300, "Tac 3", 31);
  concluded(paged);
  concluded(plain);
  playNow(paged);
  const html = renderToString(<ListenPage />);
  const badges = (h: string) => [...h.matchAll(/class="chip ok signal" title="([^"]*)">([^<]*)</g)].map((m) => `${m[2]} (${m[1]})`);
  const display = html.slice(html.indexOf('class="scan-display"'), html.indexOf('class="scan-controls"'));
  const rows = html.slice(html.indexOf('class="listen-calls"'));
  const all = ["Station 4 (dcfd:STA_4)", "ALERT (dcfd:ALERT)", "OLD_PAGE (dcfd:OLD_PAGE)"];
  assert.deepEqual(badges(display), all, "the display: each signal by its name, else its id, as heard");
  assert.deepEqual(badges(rows), all, "its row too, and no other call's");
  assert.match(text(html), /Signals only/, "a system has signals: the toggle");

  // The filter box finds it by a signal's name or id; not the call without.
  const s = { config: snapshot().config, units: {}, mdcUnits: {}, unitNames: {} };
  assert.ok(callMatches(s, paged, "station 4") && callMatches(s, paged, "sta_4"), "by a signal's name, or its id");
  assert.ok(callMatches(s, paged, "alert") && callMatches(s, paged, "old_page"), "an unnamed one, or one no longer the system's, by its id");
  assert.ok(!callMatches(s, plain, "station") && !callMatches(s, paged, "4 sta"), "nothing else");
  assert.ok(callMatches(s, plain, "tac 3"), "the talkgroup, as before");
  // Another system's STA_4 is its own: dcfd's name isn't it.
  const other = { ...paged, path: "other/300-30", record: { ...paged.record, short_name: "other" } };
  assert.ok(callMatches(s, other, "sta_4") && !callMatches(s, other, "station 4"), "dcfd's name for STA_4 isn't another system's");
});
