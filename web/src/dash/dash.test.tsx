// The dashboard pages as rendered (react-dom/server), from what the recorder
// sends: what a user relies on seeing there stays there. `npm test`.
import "../testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { LivePlayer } from "../../../docs/api/client.js";
import { defaultConfig, newConventional, newSoapy, newSystem, normalizeSystem } from "../config.ts";
import { clearEvents, listEvents, setListen, setSystemEnabled, setUnitIds, setView, snapshot, transport, withEvent } from "../controller.ts";
import { EVENTS_KEPT, HEARD_KINDS } from "../events.gen.ts";
import { clearSeries, feedSeries } from "../series.ts";
import { coverage, dashSystems, highest, pageHealth, problemText, rangesFor, sameProblem, siteHealth, sourceHealth, sourceName, type DetailedSite } from "./data.ts";
import type { AdjacentSite, CallEntry, CallView, Channel, ChannelSnapshot, DroppedCall, ClockInfo, Config, EngineStatus, FreqRow, FromRecorder, MonitorEvent, PlatformInfo, PluginInfo, Problem, ProblemAbout, ProblemEvent, ProblemWhat, SiteIdentity, SiteStatus, Source, SourceStatus, SystemStatus, ToneRow, ToRecorder } from "../protocol.ts";
import { DecodePage, FrequencyTable, SiteIdentityLine } from "./Decode.tsx";
import { WatchedSites } from "./Systems.tsx";
import { Overview } from "./Overview.tsx";
import { EVENT_TYPES, EventFeed, EventsPage, eventAt, eventRows, eventsCsv, eventText, eventType, lasted, problemAt } from "./Events.tsx";
import { CallsList, callsPage, OriginNote, OutOfBand, RadioPage, SitesTable, TalkgroupNamesEditor, Talkgroups } from "./Radio.tsx";
import { NO_PAGES, withPages, type Pages } from "../callPages.ts";
import { ToneTable, tonesShown } from "./Tones.tsx";
import { RfPage } from "./Rf.tsx";
import { PlatformPage } from "./Platform.tsx";
import { FolderCheck } from "../FolderCheck.tsx";
import { PluginHealthPage } from "./PluginHealth.tsx";
import { StorageView, tablesOf } from "./Storage.tsx";
import { axisTicks, TimeSeries } from "../charts.tsx";

// (Ids as the recorder numbers a config's systems and sites: from 1, in order (running() numbers the config's so).
// Keys as it gives them: a system's own; a site named as its system under it, another under `site/`.)
const site = (index: number, name: string, identity: Partial<SiteIdentity>, adjacent: AdjacentSite[] = []): SiteStatus => ({
  index, siteId: index + 1, key: "", name, nowS: 10, controlChannelHz: 851_000_000 + index * 500_000, source: 0,
  identity: { nac: 0x1f1, wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: null, ...identity },
  good: 100, bad: 0, modulation: null, activeCalls: 0, recording: 0, callsConcluded: 0, mismatch: null, adjacent,
});
const system = (index: number, shortName: string, sites: SiteStatus[]): SystemStatus => ({
  index, id: index + 1, key: `sys/${shortName}`, shortName, activeCalls: 0, recording: 0, conventionalOpen: 0, callsConcluded: 0,
  sites: sites.map((x) => ({ ...x, key: x.name === shortName ? `sys/${shortName}` : `sys/${shortName}/site/${x.name}` })),
});

/** The recorder says hello with `c` and is running these systems, these calls on the air. */
function running(c: Config, systems: SystemStatus[], calls: Partial<CallView>[] = []): void {
  let n = 0;
  c.systems.forEach((x, i) => {
    x.id ??= i + 1;
    for (const y of x.sites) y.id ??= ++n;
  });
  c.conventional.forEach((x, i) => void (x.id ??= c.systems.length + i + 1));
  // The greeting: how things are, then hello.
  const greeting: FromRecorder[] = [
    { type: "state", phase: "running", error: null, ended: false, restartNeeded: false },
    { type: "config", config: c, version: 1 },
    { type: "history", entries: [], dropped: [] },
    { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers", "plugins", "interfaces", "host", "keys", "history"] },
  ];
  clearSeries();
  for (const m of greeting) transport.onMessage(m);
  transport.onMessage({ type: "status", status: { systems, recording: 0, systemNames: systems.map((x) => x.shortName), systemIds: systems.map((x) => x.id) } as unknown as EngineStatus, sources: [], load: 0, calls: calls as CallView[] });
}

/** dcfd, a system of two sites (dcfd and south), and another of one. */
/** dcfd (id 1; sites dcfd and south, ids 1 and 2) and other (id 2, its site 3), running; south announcing `adjacent`. */
function twoSites(calls: Partial<CallView>[] = [], adjacent: AdjacentSite[] = []): void {
  const c = defaultConfig();
  const dcfd = newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_000_000] });
  dcfd.sites.push({ ...dcfd.sites[0], name: "south", controlChannelsHz: [851_500_000] });
  const other = newSystem(c, { shortName: "other", controlChannelsHz: [852_000_000] });
  [dcfd.id, dcfd.sites[0].id, dcfd.sites[1].id, other.id, other.sites[0].id] = [1, 1, 2, 2, 3];
  c.systems.push(dcfd, other);
  running(c, twoSitesRunning(adjacent), calls);
}
const twoSitesRunning = (adjacent: AdjacentSite[] = []) => [
  system(0, "dcfd", [site(0, "dcfd", { site: 1 }), site(1, "south", { site: 2 }, adjacent)]),
  system(1, "other", [site(2, "other", { sysId: 0x999, site: 1 })]),
];

/** The recorder's `stats`, these problems judged (and no figures). */
const problems = (...ps: Problem[]) => transport.onMessage({ type: "stats", t: Date.now() / 1000, values: {}, problems: ps });
const problem = (of: ProblemAbout["of"], id: number | string | undefined, level: Problem["level"], what: ProblemWhat): Problem => ({ about: (id === undefined ? { of } : { of, id }) as ProblemAbout, level, what, since: 0 });

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
const titles = (html: string) => [...html.matchAll(/<h3>(.*?)<\/h3>/g)].map((m) => text(m[1]).trim());

test("Overview: a card per system; one of several sites has a row per site", () => {
  twoSites();
  setView("overview");
  const html = renderToString(<Overview />);
  assert.deepEqual(titles(html).filter((x) => ["dcfd", "south", "other"].includes(x)), ["dcfd", "other"], "a site isn't a card of its own");
  const page = text(html);
  assert.match(page, /Control channels .* 2 sites/);
  assert.match(page, /dcfd 851\.0+ .* south 851\.5+/);
  assert.match(page, /other P25 Stop Control channel — msg\/s Decoded … CC 852\.0+ MHz/, "a system of one site, as before, with its Stop");
});

test("Overview: Recorders says the most recording at once in the last 24 h, under Channels open", () => {
  twoSites();
  setView("overview");
  transport.onMessage({ type: "stats", t: Date.now() / 1000, values: { "eng/recording": 2, "eng/recorders": 8, "eng/channels": 3 }, problems: [] });
  // (Before the history answers: now's.)
  assert.match(text(renderToString(<Overview />)), /Recorders 2 \/ 8 .*Channels open 3 Peak, 24 h 2/);
  // The peak is each step's highest, not its average.
  const h = { t0: 0, stepS: 1800, v: [1.5, null, 3.2], lo: [0, null, 1], hi: [4, null, 6], n: [30, 0, 30] };
  assert.equal(highest(h), 6);
  assert.equal(highest(undefined), null);
});

test("Overview: a system's sites are matched to their status by id and read by the keys the recorder gives", () => {
  twoSites();
  const [dcfd] = dashSystems(snapshot());
  assert.deepEqual(dcfd.sites.map((x) => [x.id, x.key, x.status?.name]), [[1, "sys/dcfd", "dcfd"], [2, "sys/dcfd/site/south", "south"]]);
  assert.equal(dcfd.key, "sys/dcfd");
  // Renamed in Setup since Start: still its status, by id, and its series as the recorder keeps them.
  const c = structuredClone(snapshot().config!);
  c.systems[0].sites[1].name = "southside";
  transport.onMessage({ type: "config", config: c, version: 2 });
  const [again] = dashSystems(snapshot());
  assert.deepEqual([again.sites[1].name, again.sites[1].key, again.sites[1].status?.name], ["southside", "sys/dcfd/site/south", "south"]);
  // With no status of it: the keys are the config's, as the recorder gives them (Config::series_keys).
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
  assert.deepEqual(dashSystems(snapshot())[0].sites.map((x) => x.key), ["sys/dcfd", "sys/dcfd/site/southside"]);
});

test("Overview: a system switched off while recording keeps its card, Not recording, with a Start that switches it on", () => {
  const c = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_000_000] }), newSystem(c, { shortName: "other", controlChannelsHz: [852_000_000] }));
  [c.systems[0].id, c.systems[1].id] = [1, 2];
  // Its switch turned off in Setup (or by its Stop): the run still has it, off.
  c.systems[1].enabled = false;
  running(c, [system(0, "dcfd", [site(0, "dcfd", { site: 1 })]), { ...system(1, "other", []), enabled: false }]);
  const xs = dashSystems(snapshot());
  assert.deepEqual(xs.map((x) => [x.name, x.enabled]), [["dcfd", true], ["other", false]]);
  assert.equal(pageHealth(snapshot()).decode.level === "bad", false, "a system switched off is nothing wrong");
  setView("overview");
  const page = text(renderToString(<Overview />));
  assert.match(page, /dcfd P25 Stop /);
  assert.match(page, /other P25 Start Not recording — The other systems record on\. Its radios stay open/);
  // Its Start: the recorder switches it on (setSystemEnabled, by its id), as Setup's Record would.
  const sent: ToRecorder[] = [];
  const send = transport.send.bind(transport);
  transport.send = (m) => void sent.push(m);
  setSystemEnabled(xs[1].id!, true);
  transport.send = send;
  assert.deepEqual(sent, [{ type: "setSystemEnabled", system: 2, enabled: true }]);
  // Not recording: a system switched off has no card.
  transport.onMessage({ type: "state", phase: "idle", error: null, ended: false, restartNeeded: false });
  assert.deepEqual(dashSystems(snapshot()).map((x) => x.name), ["dcfd"]);
});

test("Decode: a card per site; a system's page picks the site", () => {
  twoSites();
  setView("decode");
  assert.deepEqual(titles(renderToString(<DecodePage />)), ["dcfd / dcfd", "dcfd / south", "other"]);
  setView("decode", "dcfd", "south");
  const page = text(renderToString(<DecodePage />));
  assert.match(page, /All systems dcfd south dcfd \/ south .* 851\.50+ MHz/, "the site picker, then south's control channel");
  assert.match(page, /Site 1-2/);
  assert.doesNotMatch(page, /No system called/);
});

/** A channel of `system` as the recorder hears it now. */
const heard = (system: string, siteName: string | null, freqHz: number): ChannelSnapshot => ({
  system, site: siteName, freqHz, source: 0, kind: "voice", powerDb: -60, noiseDb: -80, snrDb: 20, offsetHz: null, quality: null, phaseErrDeg: null, calls: 1,
});
/** Each row of the table under the card titled `title`, its cells' text by its headings. */
function tableUnder(html: string, title: string): Record<string, string>[] {
  const table = html.match(new RegExp(`<h3[^>]*>${title}.*?(<table.*?</table>)`, "s"))![1];
  const cells = (row: string, tag: string) => [...row.matchAll(new RegExp(`<${tag}[ >].*?</${tag}>`, "gs"))].map((m) => text(m[0]).trim());
  const [head, ...rows] = [...table.matchAll(/<tr.*?<\/tr>/gs)].map((m) => m[0]);
  const names = cells(head, "th");
  return rows.map((r) => Object.fromEntries(cells(r, "td").map((c, i) => [names[i], c])));
}

test("RF and Decode: each channel says its site, where its system has several (#514)", () => {
  twoSites();
  const status = { index: 0, id: 1, label: "rtl0", centerHz: 851_500_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: { type: "rtlsdr", serial: "", gainDb: 25, agc: false, biasTee: false, centerHz: 851_500_000, rateHz: 2_400_000, ppm: 0 } } as SourceStatus;
  transport.onMessage({ type: "status", status: { systems: twoSitesRunning(), recording: 0 } as unknown as EngineStatus, sources: [status], load: 0, calls: [] });
  // (Two sites may share a frequency: a row each.)
  const dcfd = [heard("dcfd", "dcfd", 851_250_000), heard("dcfd", "south", 851_250_000)];
  transport.onMessage({ type: "rfDetail", source: 0, profile: [-80, -80], channels: [...dcfd, heard("other", "other", 852_100_000)] });
  setView("rf", 0);
  const rf = renderToString(<RfPage />);
  assert.deepEqual(tableUnder(rf, "Channels on this source").map((r) => [r.System, r.Site]), [["dcfd", "dcfd"], ["dcfd", "south"], ["other", "—"]]);
  assert.match(rf, /Channels on this source.*?class="live-table"/s);
  transport.onMessage({ type: "rfDetail", source: 0, profile: [-80, -80], channels: [] });
  assert.match(text(renderToString(<RfPage />)), /Channels on this source No channels right now. Over time/);
  assert.match(rf, /<title>dcfd\/south voice · 851\.25/, "the plot's hover too");
  transport.onMessage({ type: "decodeDetail", system: "dcfd", channels: dcfd, sites: [], patches: [] });
  setView("decode", "dcfd");
  // A system's page shows one site at a time: its channels only, so none says its site.
  const now = () => tableUnder(renderToString(<DecodePage />), "Channels now");
  transport.onMessage({ type: "decodeDetail", system: "dcfd", channels: [...dcfd, heard("dcfd", "south", 852_300_000)], sites: [], patches: [] });
  assert.deepEqual(now().map((r) => r.MHz.slice(0, 6)), ["851.25"]);
  assert.ok(!("Site" in now()[0]));
  setView("decode", "dcfd", "south");
  assert.deepEqual(now().map((r) => r.MHz.slice(0, 6)), ["851.25", "852.30"]);
  setView("decode", "dcfd");
  transport.onMessage({ type: "decodeDetail", system: "dcfd", channels: [], sites: [], patches: [] });
  assert.match(renderToString(<DecodePage />), /Channels now.*?class="live-table".*?No channels right now.*?Over time/s);
  // A system of one site: no such column.
  transport.onMessage({ type: "decodeDetail", system: "other", channels: [heard("other", "other", 852_100_000)], sites: [], patches: [] });
  setView("decode", "other");
  assert.deepEqual(Object.keys(tableUnder(renderToString(<DecodePage />), "Channels now")[0]), ["MHz", "What", "SNR", "Offset", "Quality", "Calls"]);
});

test("Decode and Radio: a frequency says the sites its calls were on, where its system has several (#514)", () => {
  twoSites();
  const [dcfd, other] = ["dcfd", "other"].map((n) => dashSystems(snapshot()).find((x) => x.name === n)!);
  const row = (sites: string[]): FreqRow => ({ freqHz: 851_250_000, sites, calls: 3, frames: 9, errors: 0, errPerFrame: 0, totalCalls: 3, allErrPerFrame: 0, badPct: 0, allBadPct: 0, snr: 20, freqError: 0, clean: 100, last: 1, hourly: [0] });
  const table = (x: typeof dcfd, sites: string[]) => tableUnder(`<h3>F</h3>${renderToString(<FrequencyTable s={snapshot()} x={x} rows={[row(sites)]} />)}`, "F")[0];
  assert.equal(table(dcfd, ["south", "dcfd"]).Site, "south, dcfd");
  assert.equal(table(dcfd, []).Site, "—", "kept from before the recorder noted it");
  assert.ok(!("Site" in table(other, [])));
  const missed = (x: typeof dcfd, sites: string[]) => tableUnder(renderToString(<OutOfBand s={snapshot()} sys={x} rows={[{ freqHz: 860_000_000, sites, calls: 2, totalCalls: 2, last: 1, hourly: [2] }]} hours={24} focus={false} />), "Out of band")[0];
  assert.equal(missed(dcfd, ["south"]).Site, "south");
  assert.ok(!("Site" in missed(other, [])));
});

test("Decode: each site's card shows its own copies' voice lost, not its system's", () => {
  twoSites();
  feedSeries(Date.now() / 1000, { "sys/dcfd/site/south/voice/imbe/frames": 100, "sys/dcfd/site/south/voice/imbe/bad": 10, "sys/dcfd/voice/ambe/frames": 50, "sys/dcfd/voice/ambe/bad": 0 });
  setView("decode");
  const cards = renderToString(<DecodePage />).split("<section").map(text);
  const voice = (title: string) => cards.find((c) => c.includes(title))?.match(/Voice lost ([—0-9.]+)/)?.[1];
  assert.equal(voice("dcfd / south"), "10.0", "south's own frames");
  assert.equal(voice("dcfd / dcfd"), "0.0", "the first site's, not the system's");
});

test("Decode: a DMR site's page says its colour code, network and site; an NXDN site's its system, site and RAN", () => {
  const c = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "cap", type: "dmr", controlChannelsHz: [452_175_000] }), newSystem(c, { shortName: "nx", type: "nxdn", controlChannelsHz: [451_000_000] }));
  running(c, [
    system(0, "cap", [site(0, "cap", { nac: null, wacn: null, sysId: null, rfss: null, colorCode: 0, network: 1, site: 16 })]),
    system(1, "nx", [site(1, "nx", { nac: null, wacn: null, sysId: 0x123, rfss: null, ran: 5, site: 2 })]),
  ]);
  setView("decode", "cap");
  assert.match(text(renderToString(<DecodePage />)), /CC 0 Network 1 Site 16/);
  setView("decode", "nx");
  assert.match(text(renderToString(<DecodePage />)), /SysID 123 Site 2 RAN 5/);
});

test("Decode: a site's neighbours by address (status); its patches once watched (decodeDetail)", () => {
  twoSites([], [
    { identity: { wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 9 }, freqHz: 853_000_000 },
    { identity: { wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 }, freqHz: 854_000_000 },
    { identity: { wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 1 }, freqHz: 855_000_000 },
  ]);
  setView("decode", "dcfd", "south");
  const before = text(renderToString(<DecodePage />));
  assert.ok(!before.includes("Patches"));
  assert.ok(before.includes("WACN BEE00 · SysID 1A2 · RFSS 1 · Site 9 · 853"), before);
  assert.match(before, /SysID 954 · RFSS 1 · Site 1 · 854\.0+ inter-system/, "a neighbouring system's site, by its address");
  assert.doesNotMatch(before, /SysID 1A2 · RFSS 1 · Site 1 /, "a site running here (dcfd), on another channel");
  assert.match(before, /Not recorded 2 Other systems 1/);
  const tg = (talkgroup: number, alphaTag = "") => ({ talkgroup, alphaTag });
  transport.onMessage({
    type: "decodeDetail", system: "dcfd", channels: [],
    sites: [{ index: 1, name: "south", watched: null }],
    patches: [{ supergroup: tg(60001), members: [tg(100, "Fire Dispatch"), tg(200)] }],
  });
  const page = text(renderToString(<DecodePage />));
  assert.ok(page.includes("SG 60001") && page.includes("Fire Dispatch (100) + 200"), page);
});

test("RF: the control channels of adjacent sites on a source, faint, by address; not those running or off every source", () => {
  transport.onMessage({ type: "state", phase: "starting", error: null, ended: false, restartNeeded: false });
  twoSites();
  const radio = { type: "hackrf" as const, serial: "", centerHz: 852_000_000, rateHz: 4_000_000, lnaDb: 24, vgaDb: 30, amp: false, biasTee: false, ppm: 0 };
  transport.onMessage({ type: "config", config: { ...snapshot().config!, sources: [radio] }, version: 2 });
  const src: SourceStatus = { index: 0, id: 1, label: "RTL", centerHz: 852_000_000, rateHz: 4_000_000, rateMeasured: 4_000_000, dropped: 0, errors: 0, lastError: null, ended: false, clockPpm: null, settings: radio };
  const status = (adjacent: AdjacentSite[]) =>
    transport.onMessage({ type: "status", status: { systems: twoSitesRunning(adjacent), recording: 0 } as unknown as EngineStatus, sources: [src], load: 0, calls: [] });
  status([]);
  setView("rf");
  assert.doesNotMatch(text(renderToString(<RfPage />)), /Adjacent site/, "nothing announced yet");
  status([
    { identity: { wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 1 }, freqHz: 851_000_000 },
    { identity: { wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 }, freqHz: 853_000_000 },
    { identity: { wacn: 1, sysId: 0x97, rfss: 1, site: 1 }, freqHz: 853_500_000 },
    { identity: { wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 8 }, freqHz: 853_950_000 },
    { identity: { wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 7 }, freqHz: 860_000_000 },
  ]);
  const page = text(renderToString(<RfPage />));
  assert.match(page, /SysID 954 · RFSS 1 · Site 1/);
  assert.match(page, /WACN 1 · SysID 97 · RFSS 1 · Site 1/, "another WACN's");
  assert.match(page, /Control channel Adjacent site Recording/, "in the legend");
  assert.doesNotMatch(page, /SysID 1A2 · RFSS 1 · Site 1\b/, "a site running here is drawn as itself");
  assert.doesNotMatch(page, /Site 8/, "in the source's guard band");
  assert.doesNotMatch(page, /Site 7/, "off every source");
});

test("Decode: a DMR site's identity on the one identity line: CC, network, site, then its system code's model and category, calls", () => {
  const st = site(0, "cap", { colorCode: 4, network: 12, site: 4 });
  const sysCode = { code: 0xb013, model: "Large" as const, category: "A+B" as const };
  const html = renderToString(<SiteIdentityLine kind="dmr" st={st} sysCode={sysCode} calls={7} active={1} />).replace(/<!-- -->/g, "");
  for (const want of ['CC <b class="mono">4', 'Network <b class="mono">12', 'Site <b class="mono">4', ">B013<", ">Large<", ">A+B<", "Calls <b>7", "Active <b>1"]) assert.ok(html.includes(want), `${want} in ${html}`);
  // Each said once: the type, rest channel and keyed are the DMR panel's.
  assert.equal(html.match(/CC </g)?.length, 1);
  assert.ok(!html.includes("Tier III"));
  // Before the site detail arrives: the identity and calls, no code.
  const bare = renderToString(<SiteIdentityLine kind="dmr" st={st} sysCode={null} calls={0} active={0} />);
  assert.ok(!bare.includes("Sys code") && bare.includes("Network") && bare.includes("Calls"));
});

test("Decode: a site's identity line has the fields its kind states, hex where the air writes it so", () => {
  const st = site(0, "s", { sysId: 0x2011, site: 3, nac: 0x293 });
  const smartnet = renderToString(<SiteIdentityLine kind="smartnet" st={st} sysCode={null} calls={0} active={0} />).replace(/<!-- -->/g, "");
  assert.ok(smartnet.includes('SysID <b class="mono">2011') && smartnet.includes('Site <b class="mono">3'), smartnet);
  assert.ok(!smartnet.includes("NAC") && !smartnet.includes("WACN"), "not P25's");
  const p25 = renderToString(<SiteIdentityLine kind="p25" st={st} sysCode={null} calls={0} active={0} />).replace(/<!-- -->/g, "");
  assert.ok(p25.includes('NAC <b class="mono">293') && p25.includes("WACN") && !p25.includes("RFSS"), p25);
});

test("Decode: a DMR carrier sending control blocks is the rest channel where the site has one (Capacity Plus, XPT), else control", () => {
  // (The recorder's WatchedDetail says which: a site with a rest channel calls it so.)
  const watched = (role: "rest" | "control", other: string | null) => ({
    kind: "DMR Capacity Plus", facts: [{ label: "CC", value: "1" }, { label: "Rest LSN", value: "3", freqHz: 463_375_000 }], number: "Channel", slots: 2,
    carriers: [{ freqHz: 463_375_000, role, number: 1, learned: true, other, calls: [{ talkgroup: 11, alphaTag: "Ops", source: 5 }, null] }],
    channels: [{ number: 1, freqHz: 463_375_000, configured: false }, { number: 2, freqHz: 463_750_000, configured: true }], unknown: [], sysCode: null,
  });
  const html = (w: ReturnType<typeof watched>) => renderToString(<WatchedSites title="DMR" sites={[{ label: "s", watched: w } as unknown as DetailedSite]} />).replace(/<!-- -->/g, "");
  assert.equal(html(watched("rest", null)).match(/chip ok small">(\w+)</)?.[1], "rest");
  assert.equal(html(watched("control", "CC 3")).match(/chip ok small">(\w+)</)?.[1], "control");
  const page = text(html(watched("rest", "CC 3")));
  for (const want of ["Slot 1", "Slot 2", "CC 1 · Rest LSN 3 (463.37500)", "1 (learned)", "Ops (11) · 5", "CC 3", "2 → 463.75000"]) assert.ok(page.includes(want), `${want} in ${page}`);
});

test("Decode: an LTR site's repeaters, the LCN each is and its call", () => {
  const watched = {
    kind: "LTR Standard",
    facts: [],
    number: "LCN",
    slots: 1,
    channels: [{ number: 1, freqHz: 851_012_500, configured: true }, { number: 2, freqHz: 851_512_500, configured: false }],
    unknown: [7],
    carriers: [
      { freqHz: 851_012_500, role: null, number: 1, learned: false, other: null, calls: [null] },
      { freqHz: 851_512_500, role: "heard", number: 2, learned: true, other: null, calls: [{ talkgroup: 102_033, alphaTag: "Yard", source: 0 }] },
    ],
    sysCode: null,
  };
  const page = text(renderToString(<WatchedSites title="LTR" sites={[{ label: "s", watched } as unknown as DetailedSite]} />));
  assert.ok(page.includes("LTR Standard") && page.includes("LCN"), page);
  assert.ok(page.includes("2 (learned)") && page.includes("Yard"), page);
  assert.ok(page.includes("Not known: 7"), page);
});

test("Decode: a site's FCC call sign, once its control channel has said it", () => {
  const c = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_000_000] }));
  running(c, [system(0, "dcfd", [site(0, "dcfd", { site: 1 })])]);
  setView("decode", "dcfd");
  assert.ok(!text(renderToString(<DecodePage />)).includes("Call sign"));
  running(c, [system(0, "dcfd", [{ ...site(0, "dcfd", { site: 1 }), callsigns: [{ callSign: "KNJA391", freqHz: 859_087_500 }, { callSign: "KNJE616", freqHz: 859_987_500 }] }])]);
  assert.ok(text(renderToString(<DecodePage />)).includes("Call signs KNJA391 859.0875 , KNJE616 859.9875"), text(renderToString(<DecodePage />)));
});

test("Decode: a conventional system's page has its calls, and each channel's mode and names", () => {
  const c = defaultConfig();
  const ch = (freqHz: number, mode: Channel["mode"], name: string) => ({ freqHz, mode, name, code: "", description: "", tag: "", group: "", enabled: true }) as Channel;
  c.conventional.push(newConventional(c, { shortName: "town", channels: [ch(155_200_000, "p25", "Town PD"), ch(155_400_000, "fm", "Town PW")] }));
  running(c, []);
  transport.onMessage({
    type: "status",
    status: { systems: [{ index: 0, id: 1, key: "sys/town", shortName: "town", activeCalls: 1, recording: 0, conventionalOpen: 1, callsConcluded: 7, sites: [] }], recording: 0 } as unknown as EngineStatus,
    sources: [], load: 0, calls: [],
  });
  setView("decode");
  assert.match(text(renderToString(<DecodePage />)), /Calls since start 7 .*On air 1/);
  assert.match(text(renderToString(<Overview />)), /town Conventional .*Calls since start 7 .*Channels 2 Open 1/);
  setView("decode", "town");
  const snap = (freqHz: number, mode: Channel["mode"], names: string[]) => ({
    system: "town", site: null, freqHz, source: 0, kind: "conventional" as const, powerDb: -60, noiseDb: -80, snrDb: 20, offsetHz: null, quality: null, phaseErrDeg: null, calls: 0, mode, names,
  });
  transport.onMessage({ type: "decodeDetail", system: "town", channels: [{ ...snap(155_200_000, "p25", ["Town PD"]), squelchDb: 8, squelchAuto: false }, { ...snap(155_400_000, "fm", ["Town PW"]), squelchDb: 21.4, squelchAuto: true }], sites: [], patches: [] });
  const page = text(renderToString(<DecodePage />));
  assert.match(page, /Calls 7 Active 1/);
  assert.ok(page.includes("P25 · Town PD") && page.includes("FM · Town PW"), page);
  // Each channel's squelch: as set, or learned (auto).
  assert.match(page, /Squelch/);
  assert.match(page, /P25 · Town PD 20 dB 8 dB/);
  assert.match(page, /FM · Town PW 20 dB 21 dB auto/);
});

test("Radio: a system's page has its calls on the air now, saying the site and the others carrying it, and its log; not another's", () => {
  twoSites([
    { id: 7, system: 0, systemName: "dcfd", site: "south", alsoOn: ["dcfd"], talkgroup: 100, alphaTag: "Fire", freqHz: 851_600_000, slot: null, state: "recording", reason: null, sources: [], startS: 1 },
    { id: 8, system: 1, systemName: "other", site: "other", talkgroup: 555, alphaTag: "Elsewhere", freqHz: 852_600_000, slot: null, state: "recording", reason: null, sources: [], startS: 1 },
  ]);
  setView("radio", "dcfd");
  const page = text(renderToString(<RadioPage />));
  assert.match(page, /Active calls 1 Recording only Listen live .*100 Fire · south also on dcfd/);
  assert.doesNotMatch(page, /Elsewhere/, "another system's call isn't here");
  // The log is there to see, not folded away: Play starts it (each line costs the recorder).
  assert.match(page, /Control channel log Unit activity ▶ Play Sites All dcfd south .*▶ Play shows each control message/);
});

test("Radio: Active calls keeps its space with no calls; Lost calls is under the graphs, when there are some", () => {
  twoSites();
  transport.onMessage({ type: "history", entries: [], dropped: [] });
  setView("radio", "dcfd");
  const html = renderToString(<RadioPage />);
  assert.match(html, /Active calls.*?class="live-table tall".*?No calls right now/s);
  assert.doesNotMatch(html, /<h3>Lost calls/);
  transport.onMessage({ type: "callDropped", callNum: 1, system: "dcfd", talkgroup: 100, alphaTag: "Fire", freqHz: 851_600_000, startTime: Date.now() / 1000 - 90, lengthS: 12, stage: "notRecorded", why: "noRecorder" } as DroppedCall & { type: "callDropped" });
  assert.match(renderToString(<RadioPage />), /Active calls.*?Call outcomes.*?<h3>Lost calls.*?class="live-table"/s);
});

test("Overview and Radio: a system's talkgroups on the air have a line, there with none on it too", () => {
  const line = /class="row tg-chips on-air"/g;
  for (const [calls, says] of [[[], /Nothing on the air/], [[{ id: 7, system: 0, systemName: "dcfd", site: "dcfd", talkgroup: 100, alphaTag: "Fire", freqHz: 851_600_000, slot: null, state: "recording", reason: null, sources: [], startS: 1 }], /title="TG 100".*?Fire/s]] as [Partial<CallView>[], RegExp][]) {
    twoSites(calls);
    for (const [view, page] of [["overview", <Overview />], ["radio", <RadioPage />]] as const) {
      setView(view);
      const html = renderToString(page);
      assert.equal(html.match(line)?.length, 2, `${view}: each system's card`);
      assert.match(html, says);
    }
  }
});

test("Decode: Channels now says it's measuring until the recorder answers, and not recording once stopped", () => {
  twoSites();
  transport.onMessage({ type: "state", phase: "starting", error: null, ended: false, restartNeeded: false });
  twoSites();
  setView("decode", "dcfd");
  assert.match(text(renderToString(<DecodePage />)), /Channels now Measuring…/);
  transport.onMessage({ type: "decodeDetail", system: "dcfd", channels: [heard("dcfd", "dcfd", 851_250_000)], sites: [], patches: [] });
  assert.equal(tableUnder(renderToString(<DecodePage />), "Channels now").length, 1);
  transport.onMessage({ type: "state", phase: "idle", error: null, ended: false, restartNeeded: false });
  assert.match(text(renderToString(<DecodePage />)), /Channels now Not recording\./, "not the last run's channels");
});

test("Radio: active calls keep their places, newest first, whether recording or not; the count says how many", () => {
  const call = (id: number, startS: number, state: "recording" | "monitoring"): Partial<CallView> => ({ id, system: 0, systemName: "dcfd", site: "dcfd", alsoOn: [], talkgroup: 100 + id, alphaTag: `TG${id}`, freqHz: 851_600_000, slot: null, state, reason: state === "recording" ? null : "encrypted", sources: [], startS });
  twoSites([call(1, 10, "recording"), call(2, 30, "monitoring"), call(3, 20, "recording")]);
  setView("radio", "dcfd");
  const html = renderToString(<RadioPage />);
  assert.match(text(html), /Active calls 3 Recording only/);
  assert.match(text(html), /TG2 .* TG3 .* TG1/, "by start, not by state: a call changing state doesn't jump");
  assert.match(html, /class="live-table tall"><div class="scroll-fades"><div class="table-wrap"><table class="calls"><thead><tr><th>Talkgroup/, "active calls scroll inside the reserved space");
});

test("Radio: Listen live asks for the system by its id, and another system's page says whose is playing by name", (t) => {
  twoSites([{ id: 7, system: 1, systemName: "other", site: "other", talkgroup: 555, alphaTag: "Elsewhere", freqHz: 852_600_000, slot: null, state: "recording", reason: null, sources: [], startS: 1 }]);
  t.after(() => setListen(false, null, null));
  t.mock.method(LivePlayer.prototype, "resume", async () => {});
  const played: number[] = [];
  t.mock.method(LivePlayer.prototype, "play", (c: { callId: number }) => void played.push(c.callId));
  const sent: ToRecorder[] = [];
  t.mock.method(transport, "send", (m: ToRecorder) => void sent.push(m));
  setListen(true, 2, null);
  assert.deepEqual(sent, [{ type: "listen", on: true, filters: [{ system: 2, talkgroup: null }] }]);
  setView("radio", "other");
  assert.match(text(renderToString(<RadioPage />)), /Waiting for a call…/);
  // (A chunk carries its system's number this run: 1 is the system with id 2.)
  for (const system of [0, 1]) transport.onAudio({ callId: 70 + system, system, talkgroup: 555, samples: new Float32Array(160) });
  assert.deepEqual(played, [71], "only its calls");
  setView("radio", "other");
  assert.match(renderToString(<RadioPage />), /<input type="checkbox" checked=""\/?><span>Listen live/, "its own page: on");
  setView("radio", "dcfd");
  const page = renderToString(<RadioPage />);
  assert.match(text(page), /Listening: other /, "by its name now");
  assert.doesNotMatch(page, /<input type="checkbox" checked=""\/?><span>Listen live/);
  setListen(true, 99, null);
  assert.match(text(renderToString(<RadioPage />)), /Listening: a removed system /);
  setListen(true, null, null);
  assert.match(text(renderToString(<RadioPage />)), /Listening: all systems /);
});

test("Radio: a system's page names why a call on the air isn't recorded, and lists its lost calls, by the recorder's own words", () => {
  twoSites([
    { id: 9, system: 0, systemName: "dcfd", site: "dcfd", alsoOn: [], talkgroup: 100, alphaTag: "Fire", freqHz: 851_600_000, slot: null, state: "monitoring", reason: "noSource", sources: [], startS: 1 },
  ]);
  const lost = (callNum: number, system: string, rest: object) => ({ callNum, system, talkgroup: 100, alphaTag: "Fire", freqHz: 851_600_000, startTime: Date.now() / 1000 - 90, lengthS: 12, ...rest }) as DroppedCall;
  // On connecting (the greeting's history), then as it happens.
  transport.onMessage({ type: "history", entries: [], dropped: [lost(5, "dcfd", { stage: "notRecorded", why: "noRecorder" }), lost(4, "other", { stage: "notSaved", why: "silent" })] });
  transport.onMessage({ type: "callDropped", ...lost(6, "dcfd", { stage: "notSaved", why: "writeFailed", detail: "Disk full" }) });
  setView("radio", "dcfd");
  const html = renderToString(<RadioPage />);
  const page = text(html);
  assert.match(page, /out of band/, "the call on the air: why, as the recorder names it");
  assert.match(page, /Lost calls 2 Sites All dcfd south .*Talkgroup Why Length Lost Fire Write failed 12 s 1 m ago Fire No recorder 12 s 1 m ago/, "newest first, a system's own");
  assert.match(html, /title="Disk full"/, "what the recorder said of the write");
  assert.doesNotMatch(page, /Silent/, "another system's isn't here");
  setView("radio", "other");
  assert.match(text(renderToString(<RadioPage />)), /Lost calls 1 .* Silent/);
});

test("Radio: a named radio's ID is on hover, and beside its name with Radio IDs on (#496); an unnamed one's is all there is", (t) => {
  t.after(() => setUnitIds(false));
  const on = (id: number, unit: number): Partial<CallView> => ({ id, system: 0, systemName: "dcfd", site: "dcfd", alsoOn: [], talkgroup: 100 + id, alphaTag: `TG${id}`, freqHz: 851_600_000, slot: null, state: "recording", reason: null, sources: [unit], startS: 1 });
  twoSites([on(1, 4101), on(2, 4999)]);
  transport.onMessage({ type: "unitAlias", system: "dcfd", unit: 4101, alias: "Engine 1" });
  setView("radio", "dcfd");
  const html = renderToString(<RadioPage />);
  assert.match(html, /title="Unit 4101">Engine 1</);
  assert.doesNotMatch(text(html), /4101/, "off at first: the name alone");
  assert.match(text(html), / 4999 /);
  setUnitIds(true);
  const page = text(renderToString(<RadioPage />));
  assert.match(page, /Engine 1 4101 /);
  assert.equal(page.match(/4999/g)?.length, 1, "not said twice");
});

test("Radio: an MDC1200 radio's ID is shown in hex, as radios are programmed (#167); the same number elsewhere in decimal", () => {
  twoSites([
    { id: 7, system: 0, systemName: "dcfd", site: "dcfd", alsoOn: [], talkgroup: 100, alphaTag: "Fire", freqHz: 851_600_000, slot: null, state: "recording", reason: null, sources: [7187], startS: 1 },
    { id: 8, system: 1, systemName: "other", site: "other", alsoOn: [], talkgroup: 555, alphaTag: "Elsewhere", freqHz: 852_600_000, slot: null, state: "recording", reason: null, sources: [7187], startS: 1 },
  ]);
  transport.onMessage({ type: "mdcUnits", system: "dcfd", units: [7187] });
  setView("radio", "dcfd");
  assert.match(text(renderToString(<RadioPage />)), /100 Fire .* 1C13 /);
  setView("radio", "other");
  const other = text(renderToString(<RadioPage />));
  assert.match(other, /555 Elsewhere .* 7187 /);
  assert.doesNotMatch(other, /1C13/);
});

test("Radio: a talkgroup's names are edited on its page, as its talkgroup file's row, the system's tags offered; and where they came from said", () => {
  twoSites();
  const origin = { kind: "radioReference" as const, at: Math.floor(Date.now() / 1000) - 7200 };
  const row = { number: 100, mode: "D", alphaTag: "Fire", description: "Fire Dispatch", tag: "Fire Dispatch", category: "Fire", priority: 1, preferredNac: 0, preferredSite: "", ignore: false, origin };
  transport.onMessage({ type: "talkgroups", system: "dcfd", talkgroups: [row, { ...row, number: 101, alphaTag: "EMS", tag: "EMS Dispatch", category: "EMS" }] });
  const sys = dashSystems(snapshot()).find((x) => x.name === "dcfd")!;
  const html = renderToString(<TalkgroupNamesEditor sys={sys} tg={100} />);
  for (const [label, value] of [["Alpha tag", "Fire"], ["Description", "Fire Dispatch"], ["Tag", "Fire Dispatch"], ["Category", "Fire"]]) assert.match(html, new RegExp(`aria-label="${label}"[^>]*value="${value}"|value="${value}"[^>]*aria-label="${label}"`), label);
  assert.match(html, /<datalist id="tg-tags-dcfd"><option value="EMS Dispatch"><\/option><option value="Fire Dispatch">/);
  assert.match(text(renderToString(<TalkgroupNamesEditor sys={sys} tg={555} />)), /Alpha tag/, "a talkgroup with no row: blank, to name it");
  assert.equal(text(renderToString(<OriginNote origin={origin} />)).trim(), "Copied from RadioReference, 2 h ago");
  assert.equal(text(renderToString(<OriginNote origin={{ kind: "file", name: "dc.csv", at: 0 }} />)).trim(), "Loaded from dc.csv");
  assert.equal(renderToString(<OriginNote origin={undefined} />), "");
});

test("Radio: a system of several sites says where each talkgroup is most active (#338); one of one site has no such column", () => {
  twoSites();
  const row = { tg: 100, alphaTag: "Fire", known: true, ignore: false, first: 1, last: 2, calls: 5, secs: 60, totalCalls: 9, encPct: 0, ciphers: [], new: false, hourly: [5] };
  const rows = [{ ...row, site: "south", siteCount: 3 }, { ...row, tg: 101, alphaTag: "EMS", site: "dcfd", siteCount: 1 }, { ...row, tg: 102, alphaTag: "Law", site: null, siteCount: 0 }];
  const systems = dashSystems(snapshot());
  const dcfd = renderToString(<Talkgroups sys={systems.find((x) => x.name === "dcfd")!} rows={rows} hours={24} />);
  assert.match(text(dcfd), /Most active site/);
  assert.match(text(dcfd), /Fire .* south \+2 /, "the most active, and how many others heard it");
  assert.match(text(dcfd), /EMS .* dcfd (?!\+)/, "heard on one site: no +");
  assert.match(text(dcfd), /Newest\s*Site/, "sortable by site");
  const busier = rows.map((r) => ({ ...r, secs: r.tg }));
  assert.match(text(renderToString(<Talkgroups sys={systems.find((x) => x.name === "dcfd")!} rows={busier} hours={24} />)), /Law .*EMS .*Fire /, "the most airtime first");
  assert.doesNotMatch(text(renderToString(<Talkgroups sys={systems.find((x) => x.name === "other")!} rows={rows} hours={24} />)), /Most active site/);
  assert.doesNotMatch(text(renderToString(<Talkgroups sys={{ ...systems.find((x) => x.name === "dcfd")!, bySite: false }} rows={rows} hours={24} />)), /Most active site/, "Activity by site off");
  const lowWrite = { ...snapshot(), config: { ...snapshot().config!, storage: { ...snapshot().config!.storage!, lowWrite: true } } };
  assert.equal(dashSystems(snapshot()).find((x) => x.name === "dcfd")!.bySite, true);
  assert.equal(dashSystems(lowWrite).find((x) => x.name === "dcfd")!.bySite, false, "low write keeps no sites, as the recorder's StorageSettings::keeps_sites says");
  const sites = text(renderToString(<SitesTable rows={[
    { site: "West", siteId: 1, calls: 412, secs: 6720, share: 85.2, last: Math.floor(Date.now() / 1000) - 120, affiliated: 14, top: true },
    { site: "East", siteId: 2, calls: 0, secs: 0, share: 0, last: 0, affiliated: 2, top: false },
  ]} />));
  assert.match(sites, /West\s*MOST ACTIVE\s*412\s*1 h 52 m\s*85\.2%\s*14\s*2 m ago/);
  assert.match(sites, /East\s*0\s*0 s\s*0%\s*2\s*—/, "radios there, none heard talking");
  assert.doesNotMatch(sites.split("East")[1], /MOST ACTIVE/);
  assert.match(text(renderToString(<SitesTable rows={[]} />)), /Not heard on any site in this range/);
});

test("Radio: a radio's Calls card pages back through the store, says its error, and asks no more at the end", async () => {
  twoSites();
  const sys = dashSystems(snapshot()).find((x) => x.name === "dcfd")!;
  const sent: ToRecorder[] = [];
  const send = transport.send;
  transport.send = (m) => void sent.push(m);
  const entry = (at: number) => ({ path: `dcfd/7-${at}`, record: { short_name: "dcfd", talkgroup: 7, talkgroup_tag: "Fire Disp", start_time_ms: at, call_length: 4, encrypted: 0 } }) as unknown as CallEntry;
  /** The recorder answers the last `callsQuery` asked. */
  const answer = async (asked: Promise<Pages> | null, entries: CallEntry[], more: { next?: string; error?: string } = {}) => {
    const q = sent.at(-1) as Extract<ToRecorder, { type: "callsQuery" }>;
    transport.onMessage({ type: "callsResult", id: q.id, entries, ...more });
    return (await asked)!;
  };
  const card = (page: Pages | null) => text(renderToString(<CallsList sys={sys} unit={4242} page={page} older={() => {}} />));
  try {
    const filter = { system: "dcfd", unit: 4242 };
    assert.match(card(null), /Loading…/);
    let page = withPages(NO_PAGES, await answer(callsPage(filter, NO_PAGES.cursors), [entry(2000), entry(1000)], { next: "c1" }));
    assert.deepEqual(sent.map((m) => m.type === "callsQuery" && [m.system, m.unit, m.cursor, m.limit]), [["dcfd", 4242, undefined, 25]]);
    assert.equal((card(page).match(/Fire Disp/g) ?? []).length, 2);
    assert.match(card(page), /Load older/);
    // Load older: on from where it left off, the older calls after the first page's.
    page = withPages(page, await answer(callsPage(filter, page.cursors), [entry(500)]));
    assert.equal((sent.at(-1) as Extract<ToRecorder, { type: "callsQuery" }>).cursor, "c1");
    assert.deepEqual(page.entries.map((c) => c.path), ["dcfd/7-2000", "dcfd/7-1000", "dcfd/7-500"]);
    assert.doesNotMatch(card(page), /Load older/, "no more: nothing offered");
    assert.equal(callsPage(filter, page.cursors), null, "and nothing asked");
    // A store that doesn't index calls by radio says so; its recent calls are the card's, shown with why.
    const why = "the store doesn't index calls by radio (Setup → Data): only the recent calls";
    const recent = withPages(NO_PAGES, await answer(callsPage(filter, {}), [entry(3000)], { error: why }));
    assert.match(card(recent), /index calls by radio/);
    assert.match(card(recent), /Fire Disp/);
  } finally {
    transport.send = send;
  }
});

test("Radio: each system's card opens its system from anywhere on it, without an Open link", () => {
  twoSites();
  setView("radio");
  const html = renderToString(<RadioPage />);
  assert.equal((html.match(/class="card[^"]* card-opens sys-section"/g) ?? []).length, 2, "both systems' cards open them");
  assert.doesNotMatch(text(html), /Open dcfd/);
});

test("Radio: a system's page goes back as Decode's does, with the systems beside; a talkgroup's goes back to its system", () => {
  twoSites();
  setView("radio", "dcfd");
  const page = text(renderToString(<RadioPage />));
  assert.match(page, /^ ?← All systems dcfd other dcfd P25/, "the way back first, the systems beside it, then the system");
  setView("radio", "dcfd", "tg", 100);
  const tg = text(renderToString(<RadioPage />));
  assert.match(tg, /^ ?← dcfd dcfd P25/, "back to its system, no picker");
});

test("Radio: calls missed on one of several systems name it, in the navigation's light and on its card", () => {
  twoSites();
  problems(problem("system", 2, "warning", { kind: "outOfBand" }));
  const h = pageHealth(snapshot()).radio;
  assert.equal(h.level, "warn");
  assert.match(h.why, /^other: .*outside every source's band/);
  setView("radio");
  const html = renderToString(<RadioPage />);
  assert.equal((html.match(/class="card card-warn card-opens sys-section"/g) ?? []).length, 1, "only other's card warns");
  assert.match(text(html), /other P25 Missing calls: outside every source/);
  setView("radio", "dcfd");
  assert.match(renderToString(<RadioPage />), /other<span class="light light-warn"/, "the picker marks the other system");
  setView("overview");
  const overview = renderToString(<Overview />);
  assert.match(overview, /<h3><span class="sys-tag">.*?other<\/span><\/h3>/, "the Overview's system card names it by its tag");
  assert.equal((overview.match(/class="card card-warn[^"]*"/g) ?? []).length, 1, "and only other's card warns");
});

test("Radio: a system's Tones card names its signals and goes to them in Setup; heard rows show what the recorder made of them", () => {
  twoSites();
  const c = snapshot().config!;
  c.systems[0].signals = [{ id: "NORWALK_EMS", pattern: "two_tone", tonesHz: [788.5, 879], talkgroups: ["20341"] }];
  transport.onMessage({ type: "config", config: c, version: 2 });
  setView("radio", "dcfd");
  const page = text(renderToString(<RadioPage />));
  assert.match(page, /Tones Signals NORWALK_EMS Signals in Setup/);
  const row = (r: Partial<ToneRow>): ToneRow => ({
    tg: 20341, alphaTag: "Norwalk EMS 1", pattern: "two_tone", tones: [781.25, 875], lengths: [0.98, 2.98], digits: "", knox: false, cycles: 0, format: "Quick Call II",
    text: "two-tone 781.25 → 875 Hz, 0.98 + 2.98 s (Quick Call II)", count: 3, first: 0, last: 0, radios: [{ unit: 7, name: "E7", n: 3 }], frame: true, ids: ["QC2 126/128"], signals: ["NORWALK_EMS"], ...r,
  });
  const rows = [row({ callPath: "dcfd/2026/12/12/20341-1765500000_851012500" }), row({ tg: 20342, alphaTag: "", pattern: "digits", tones: [], digits: "12#", text: "DTMF 12#", ids: [], signals: [] })];
  const html = renderToString(<ToneTable rows={rows} system="dcfd" at={0} />);
  const trs = [...html.matchAll(/<tr>(.*?)<\/tr>/g)].slice(1).map((m) => m[1]);
  const lines = trs.map((x) => text(x).trim());
  assert.match(lines[0], /^Norwalk EMS 1 20341 two-tone 781\.25 → 875 Hz, 0\.98 \+ 2\.98 s \(Quick Call II\) QC2 126\/128 3 .* E7 ▶ NORWALK_EMS$/, "the recorder's text and its signal");
  assert.match(lines[1], /^20342 DTMF 12# — 3 .* ▶ Add$/, "not a signal yet: Add");
  // A signal heard as a beep is listed at once, not only when asked for.
  const beep = row({ pattern: "beep", tones: [1010], lengths: [0.92], text: "1010 Hz, 0.92 s", signals: ["ALERT"] });
  assert.deepEqual(tonesShown([...rows, beep], "heard"), [...rows, beep]);
  assert.deepEqual(tonesShown([...rows, beep], "named"), [rows[0], beep]);
  // ▶ plays the call the recorder kept it heard on, when one was kept; else its tones.
  assert.match(trs[0], /title="Play the newest call it was heard on/);
  assert.match(trs[1], /title="Play it here"/);
  assert.equal(eventText({ type: "monitorEvent", t: 0, level: "info", kind: "tonePattern", system: "dcfd", talkgroup: 20341, text: "two-tone 781.25 → 875 Hz", signals: ["NORWALK_EMS"] }), "dcfd: NORWALK_EMS (two-tone 781.25 → 875 Hz) on talkgroup 20341");
  assert.equal(eventText({ type: "monitorEvent", t: 0, level: "info", kind: "tonePattern", system: "wood", talkgroup: 1, alphaTag: "Fire Dispatch", text: "two-tone 470.5 → 1034.7 Hz", signals: [] }), "wood: two-tone 470.5 → 1034.7 Hz on talkgroup Fire Dispatch", "by its call's name");
  // A plugin's alert: its headline and text; its row opens the talkgroup it's about, else its system, else the plugins.
  const alert = { type: "monitorEvent", t: 0, level: "info", kind: "alert", plugin: "notify", title: "Emergency", text: "TG 1541 Prisons PICC", system: "phila", talkgroup: 1541 } as const;
  assert.equal(eventText(alert), "Emergency · TG 1541 Prisons PICC");
  assert.deepEqual(eventAt(alert), ["radio", "phila", "tg", 1541]);
  assert.deepEqual(eventAt({ ...alert, talkgroup: undefined }), ["radio", "phila"]);
  assert.deepEqual(eventAt({ ...alert, system: undefined, talkgroup: undefined }), ["plugins"]);
});

test("Radio: a warning of calls out of band links to the frequencies, on the Overview and the system's page", () => {
  twoSites();
  problems(problem("system", 2, "warning", { kind: "outOfBand" }));
  setView("overview");
  assert.match(renderToString(<Overview />), /<button class="linkish why-link">Missing calls: outside every source(?:'|&#x27;)s band(?:<!-- -->)? <span aria-hidden="true">→/);
  setView("radio", "other");
  const page = renderToString(<RadioPage />);
  assert.match(page, /why-link/, "Call outcomes links there too");
  assert.doesNotMatch(text(page), /Out of band \(/, "no list until there's one, or it's asked for");
  // Where the link goes: the system's page, with the list (empty until the recorder answers).
  setView("radio", "other", "outOfBand");
  const at = text(renderToString(<RadioPage />));
  assert.match(at, /Out of band 0 .* None in the last 24 h/);
  assert.match(at, /Call outcomes/, "on the system's page, not a page of its own");
});

test("A frequency out of band: the nearest source, and how far past its usable edge", () => {
  twoSites();
  const settings = (centerHz: number): Source => ({ type: "rtlsdr", serial: "", gainDb: 25, agc: false, biasTee: false, centerHz, rateHz: 2_400_000, ppm: 0 });
  const src = (index: number, label: string, centerHz: number): SourceStatus => ({ index, id: index + 1, label, centerHz, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: settings(centerHz) });
  const s = { ...snapshot(), sources: [src(0, "rtl0", 851_000_000), src(1, "rtl1", 855_000_000)] };
  // (2.4 MS/s less the 75 kHz guard each side: 1.125 MHz either side is usable.)
  const inside = coverage(s, 851_200_000)!;
  assert.equal(inside.src.label, "rtl0");
  assert.equal(inside.beyondHz, 0);
  assert.ok(inside.depth > 0.8);
  const past = coverage(s, 853_500_000)!;
  assert.equal(past.src.label, "rtl1", "the nearer edge");
  assert.equal(past.beyondHz, 375_000);
  assert.equal(past.depth, 0);
  assert.equal(coverage({ ...s, sources: [] }, 851_000_000), null);
});

/** The computer as the recorder samples it, its clock as given (the rest as nothing known), and the problems the recorder judges it to have. */
function host(given: Partial<ClockInfo>, disks: PlatformInfo["disks"] = [], folders?: PlatformInfo["folders"], problems: Problem[] = []): void {
  const clock: ClockInfo = { warnMs: 250, os: null, service: null, driftMs: null, radio: [], server: null, measured: null, error: null, problem: null, check: null, ...given };
  const platform: PlatformInfo = {
    os: "Linux", arch: "aarch64", host: "pi", cores: 4, container: null, cpuLimitCores: null, memTotal: 8e9, uptimeS: 3600, disks, probes: [], clock,
    perCore: null, interfaces: null, unavailable: [], folders,
  };
  transport.onMessage({ type: "host", t: Date.now() / 1000, values: {}, platform, problems });
}

const now = () => Date.now() / 1000;
const synced = { synced: true, maxErrorMs: 897 };

test("Platform: the clock as measured and as the OS says, and the light goes by the recorder's verdict", () => {
  twoSites();
  setView("platform");
  host({ os: synced, server: "pool.ntp.org", measured: { offsetMs: 35, delayMs: 20, stratum: 2, at: now() - 60, current: true }, error: null, problem: null, check: null });
  let page = text(renderToString(<PlatformPage />));
  assert.match(page, /Offset, measured 35 ms behind pool\.ntp\.org/);
  assert.match(page, /Operating system synchronized Error bound\s*897 ms/);
  assert.match(page, /Round trip 20 ms Stratum\s*2/);
  assert.notEqual(pageHealth(snapshot()).platform.level, "warn");
  const why = "The clock is 400 ms ahead of pool.ntp.org: call times are off by as much";
  host({ os: synced, server: "pool.ntp.org", measured: { offsetMs: -400, delayMs: 20, stratum: 2, at: now() - 60, current: true }, error: null, problem: { level: "warn", cause: "clock", why }, check: null }, [], undefined, [problem("clock", undefined, "warning", { kind: "clockOff", why })]);
  page = text(renderToString(<PlatformPage />));
  assert.match(page, /Clock .*400 ms ahead of pool\.ntp\.org/);
  assert.deepEqual(pageHealth(snapshot()).platform, { level: "warn", why }, "the navigation's light, in the recorder's words");
  // Nothing measured (UDP 123 blocked), and an OS that doesn't say.
  host({ os: null, server: "pool.ntp.org", measured: null, error: "pool.ntp.org: no answer", problem: null, check: { target: "pool.ntp.org", ok: false, rttMs: null, lastOk: null, lastFail: now(), downSince: now(), tries: 3, fails: 3 } });
  page = text(renderToString(<PlatformPage />));
  assert.match(page, /Offset, measured — pool\.ntp\.org: no answer/);
  assert.match(page, /Unanswered\s*3 of 3 .*UDP port 123/);
});

test("Platform: This recorder, beside This computer, with its name, says when it started and how long it's been up", () => {
  const c = defaultConfig();
  c.server.name = "Scanner Pi";
  running(c, []);
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [], startedAt: now() - 5400 });
  setView("platform");
  host({ os: synced });
  const html = renderToString(<PlatformPage />);
  assert.match(html, /<div class="columns">(?:(?!<div class="columns">).)*This computer(?:(?!<div class="columns">).)*This recorder/s, "side by side");
  const page = text(html);
  assert.match(page, /This recorder\s*Scanner Pi\s*Started .+up 1 h 30 m/);
});

test("Platform → Storage: each table with its rows, its indexes under it, biggest first", () => {
  const sizes = {
    objects: [
      { name: "calls", table: "calls", index: false, bytes: 40e6, rows: 120000 },
      { name: "transmissions_radio", table: "call_transmissions", index: true, bytes: 30e6 },
      { name: "call_transmissions", table: "call_transmissions", index: false, bytes: 25e6, rows: 300000 },
      { name: "calls_start", table: "calls", index: true, bytes: 3e6 },
      { name: "talkgroups", table: "talkgroups", index: false, bytes: 8192, rows: 23 },
    ],
    fileBytes: 98e6, walBytes: 2e6, freeBytes: 1e6,
  };
  assert.deepEqual(tablesOf(sizes).map((t) => [t.name, t.indexes.map((i) => i.name)]), [["call_transmissions", ["transmissions_radio"]], ["calls", ["calls_start"]], ["talkgroups", []]]);
  twoSites();
  let page = text(renderToString(<StorageView store={{ backend: "sqlite", radioIndex: false, sizes, written: { why: "this system doesn't count a thread's writes" } }} />));
  assert.match(page, /Written\s*—\s*not measured\s*this system doesn/);
  page = text(renderToString(<StorageView store={{ backend: "sqlite", radioIndex: false, sizes, written: { bytes: 5e9, of: "store" } }} />));
  assert.match(page, /Since start\s*5\.00 GB/);
  assert.match(page, /Written to disk/);
  const registry = { caps: { talkgroups: 5000, radios: 20000, pairs: 50000, days: 365 }, systems: [{ system: "dcfd", talkgroups: 23, radios: 20000, pairs: 900 }] };
  page = text(renderToString(<StorageView store={{ backend: "sqlite", radioIndex: true, registry, sizes, written: { bytes: 5e9, of: "store" } }} />));
  assert.match(page, /Radio registry\s*System\s*Talkgroups\s*Radios\s*Pairs\s*dcfd\s*23 of 5,?000\s*20,?000 of 20,?000\s*900 of 50,?000/);
  assert.match(page, /Forgotten after\s*365\s*days unheard/);
  const uncapped = { caps: { talkgroups: null, radios: null, pairs: null, days: null }, systems: [{ system: "dcfd", talkgroups: 23, radios: 507, pairs: 900 }] };
  page = text(renderToString(<StorageView store={{ backend: "sqlite", radioIndex: true, registry: uncapped, sizes }} />));
  assert.match(page, /dcfd\s*23\s*507\s*900\s*Kept\s*forever/);
  page = text(renderToString(<StorageView store={{ backend: "sqlite", radioIndex: false, talkgroupIndex: false, sizes, written: { bytes: 5e9, of: "store" } }} />));
  assert.match(page, /Not indexed\s*talkgroup · radio/);
  assert.match(page, /transmissions_radio · the calls a radio talked on, newest first/);
  assert.match(page, /calls_system_tg_start finds a talkgroup\S{1,6}s calls, newest first: the Radio page\S{1,6}s calls when you pick a talkgroup/);
  assert.match(page, /Store\s*100 MB/);
  assert.match(page, /call_transmissions\s*300,?000\s*25(\.0)? MB\s*↳ transmissions_radio[^M]*30(\.0)? MB/);
  assert.match(page, /Not indexed\s*(talkgroup · )?radio/);
  host({ os: synced, server: "pool.ntp.org", measured: null, error: null, problem: null, check: null });
  assert.doesNotMatch(text(renderToString(<PlatformPage />)), /Storage/, "no Storage tab until the store is measured");
});

test("Platform: the span chooser offers what the store keeps", () => {
  twoSites();
  setView("platform");
  host({ os: synced, server: "pool.ntp.org", measured: null, error: null, problem: null, check: null });
  const page = text(renderToString(<PlatformPage />));
  assert.match(page, /7 days\s*30 days\s*90 days\s*1 year/, "a year, by default with the store on");
});

test("Platform: the Network card's Checks switch turns the hosts checked and the time server off (#37)", () => {
  twoSites();
  setView("platform");
  host({ os: synced, server: "pool.ntp.org", measured: null, error: null, problem: null, check: null });
  assert.equal(snapshot().config!.monitor!.networkChecks, true, "on by default");
  assert.match(renderToString(<PlatformPage />), /role="switch" checked=""/);
  const c = snapshot().config!;
  c.monitor!.networkChecks = false;
  transport.onMessage({ type: "config", config: c, version: 2 });
  host({ os: synced, server: null, measured: null, error: null, problem: null, check: null });
  const page = text(renderToString(<PlatformPage />));
  assert.match(page, /Checks off: no hosts, no time server/);
  assert.match(page, /Offset, measured — not asked: checks off/);
});

test("Platform: the daily look for a newer release is on by default, switched on the Network card", () => {
  setView("platform");
  host({ os: synced });
  assert.equal(snapshot().config!.monitor!.checkUpdates, true);
  assert.match(text(renderToString(<PlatformPage />)), /Check for updates.*GitHub, once a day/);
});

test("Platform: the connections are the hosts checked and the plugins' services; none checked by default (#148)", () => {
  uploader("broadcastify");
  setView("platform");
  host({ os: synced });
  assert.deepEqual(snapshot().config!.monitor!.checkHosts, [], "no hosts checked by default");
  let page = text(renderToString(<PlatformPage />));
  assert.match(page, /Connections\s*—\s*nothing to check/);
  assert.match(page, /No hosts to check\s*No history kept/);
  assert.match(page, /Hosts to check/);
  // What the plugin reports is the connection: no host need be checked.
  const p = snapshot().plugins!.plugins[0];
  const reports = (state: "up" | "down", lastError?: string) =>
    transport.onMessage({ type: "plugins", encoderFound: null, plugins: [{ ...p, runtime: { ...p.runtime, metrics: { endpoints: [{ name: "Broadcastify Calls", state, latencyMs: 400, lastError }] } } }] });
  reports("up");
  page = text(renderToString(<PlatformPage />));
  assert.match(page, /Connections\s*Up\s*Broadcastify Calls answers/);
  assert.match(page, /Broadcastify Calls · Broadcastify Calls\s*answers\s*400 ms/);
  assert.match(text(renderToString(<Overview />)), /Connections\s*up/);
  reports("down", "HTTP 503");
  page = text(renderToString(<PlatformPage />));
  assert.match(page, /Connections\s*Down\s*Broadcastify Calls isn(?:'|&#x27;)t answering/);
  assert.match(page, /down: HTTP 503/);
  assert.equal(pageHealth(snapshot()).platform.level, "ok", "a plugin's service down is the plugins' warning, not the computer's");
  // A host that isn't host:port is said so.
  const c = snapshot().config!;
  c.monitor!.checkHosts = ["https://example.internal/health", "10.0.0.1:443", "[fe80::1]:443", "router.lan:80"];
  transport.onMessage({ type: "config", config: c, version: 2 });
  assert.match(text(renderToString(<PlatformPage />)), /Not host:port: https:\/\/example\.internal\/health(?!,)/);
});

test("Platform: the time service, the recording's clock and the radio systems' clocks", () => {
  twoSites();
  setView("platform");
  host({
    os: synced, server: "pool.ntp.org", service: { name: "systemd-timesyncd", server: "2.debian.pool.ntp.org (45.33.53.84)", stratum: 2, lastSync: now() - 120 }, driftMs: 1800, warnMs: 500,
    radio: [{ site: "dcfd", offsetMs: -12, at: now() - 30, sane: true, valid: false }, { site: "other", offsetMs: -4 * 3600e3, at: now() - 30, sane: false, valid: true }],
  });
  const html = renderToString(<PlatformPage />);
  // Call times are corrected for the drift: it's shown, never a warning — no Stop and Start.
  assert.match(html, /<div title="The recording runs on its own clock[^"]*"><dt>Recording(?:'|&#x27;)s own clock/);
  assert.doesNotMatch(html, /Stop and Start/);
  const page = text(html);
  assert.match(page, /Kept by\s*systemd-timesyncd\s*From\s*2\.debian\.pool\.ntp\.org \(45\.33\.53\.84\)\s*Stratum\s*2\s*Last synced\s*2 m/);
  // (driftMs: the wall clock less the recording's: the recording's is behind.)
  assert.match(page, /Recording(?:'|&#x27;)s own clock\s*1\.8 s behind/);
  assert.match(page, /Radio systems(?:'|&#x27;) clocks.*dcfd\s*12 ms\s*behind\s*marked not valid/);
  assert.match(html, /title="The system marks its time not valid: shown, not gone by"/);
  assert.match(page, /other\s*not compared/);
  assert.match(html, /title="Set to another time \(its local time\?\)"/);
  assert.match(page, /Warns at\s*500 ms/);
  assert.equal(pageHealth(snapshot()).platform.level, "ok", "however far the recording's clock has drifted");
});

test("Platform: a RAM spool deleted while running (systemd's RemoveIPC at logout) says how to stop it, not that it's full", () => {
  twoSites();
  setView("platform");
  const spool = { name: "spool", path: "/dev/shm/trunk-pro-1000-abc", mount: "/dev/shm/trunk-pro-1000-abc", kind: "tmpfs", totalBytes: 256 << 20, freeBytes: 250 << 20, overflowed: 0 };
  host({ os: synced }, [{ ...spool, removed: 2, missing: false }], undefined, [problem("disk", "spool", "warning", { kind: "spoolRemoved", times: 2 })]);
  let h = pageHealth(snapshot()).platform;
  assert.equal(h.level, "warn");
  assert.match(h.why, /deleted 2 times while running \(made again\)\. systemd deletes .*loginctl enable-linger .*RemoveIPC=no/);
  assert.match(text(renderToString(<PlatformPage />)), /Deleted\s*2\s*times/);
  // Gone and not made again: calls go to the disk.
  host({ os: synced }, [{ ...spool, totalBytes: 0, freeBytes: 0, removed: 3, missing: true }], undefined, [problem("disk", "spool", "error", { kind: "spoolGone" })]);
  h = pageHealth(snapshot()).platform;
  assert.equal(h.level, "bad");
  assert.match(h.why, /The RAM spool is gone, calls go to the recordings folder\. systemd deletes/);
  assert.doesNotMatch(h.why, /full/);
  assert.match(text(renderToString(<PlatformPage />)), /Gone: calls go to the recordings folder/);
});

test("Platform: a recordings folder the recorder can't write to turns the light red with why, what to do and the files lost", () => {
  twoSites();
  setView("platform");
  const disk = { name: "recordings", path: "/srv/calls", mount: "/srv", totalBytes: 1e12, freeBytes: 5e11 };
  const failing = { name: "recordings", path: "/srv/calls", ok: false, why: "Permission denied", detail: "writing /srv/calls/.trunk-pro-write-check-7: Permission denied (os error 13) — /srv/calls is owned by root (755); the app runs as luke", fix: "Give luke the folder (sudo chown -R luke \"/srv/calls\")", since: now() - 120, lost: 3 };
  const unwritable = problem("folder", "recordings", "error", { kind: "unwritable", why: "Permission denied", lost: 3 });
  host({ os: synced }, [disk], [failing], [unwritable]);
  const h = pageHealth(snapshot()).platform;
  assert.equal(h.level, "bad");
  assert.equal(h.why, "Can't write to the recordings folder: Permission denied · 3 files not saved");
  const page = text(renderToString(<PlatformPage />));
  assert.match(page, /Can&#x27;t write: Permission denied/);
  assert.match(page, /Not saved\s*3\s*files/);
  assert.match(renderToString(<PlatformPage />), /owned by root \(755\); the app runs as luke\. Give luke the folder/, "why and the fix, behind the ⓘ");
  // Its disk not found (a drive gone): said in the card all the same, with its path.
  host({ os: synced }, [], [{ ...failing, why: "Drive not mounted", path: "/Volumes/Calls/rec" }], [unwritable]);
  assert.match(text(renderToString(<PlatformPage />)), /the recordings folder · Can&#x27;t write: Drive not mounted.*Path\s*\/Volumes\/Calls\/rec/);
  // Setup's field: why, for the folder it has now; nothing for one not checked yet (typed, not yet saved).
  host({ os: synced }, [disk], [failing], [unwritable]);
  assert.match(text(renderToString(<FolderCheck name="recordings" path="/srv/calls" />)), /Can&#x27;t write: Permission denied/);
  assert.equal(renderToString(<FolderCheck name="recordings" path="/srv/other" />), "");
  // Fine again: nothing said.
  host({ os: synced }, [disk], [{ name: "recordings", path: "/srv/calls", ok: true }]);
  assert.equal(pageHealth(snapshot()).platform.level, "ok");
  assert.doesNotMatch(text(renderToString(<PlatformPage />)), /Can&#x27;t write/);
  assert.match(renderToString(<FolderCheck name="recordings" path="/srv/calls" />), /Writable/);
  const full = problem("folder", "recordings", "error", { kind: "unwritable", why: "Disk is full", lost: 4 });
  assert.equal(eventText({ type: "monitorEvent", t: now(), level: "error", kind: "problem", problem: full }), "Can't write to the recordings folder: Disk is full · 4 files not saved");
  assert.equal(eventText({ type: "monitorEvent", t: now(), level: "error", kind: "problemGone", problem: full }), "Cleared · Can't write to the recordings folder: Disk is full · 4 files not saved");
});

test("The computer and the plugins: the page shows the problems the recorder reports, and none it doesn't", () => {
  uploader("broadcastify");
  setView("platform");
  const disk = { name: "recordings", path: "/srv/calls", mount: "/srv", totalBytes: 100e9, freeBytes: 1e9 };
  const at = (values: Record<string, number>, problems: Problem[]) => {
    host({ os: synced }, [disk], undefined, problems);
    transport.onMessage({ ...snapshot().host!, type: "host", t: now(), values, problems });
  };
  // Figures the page once drew its own lines through: nothing the recorder judged wrong, so nothing is.
  at({ "plat/cpu": 99, "plat/mem": 99, "plat/temp": 95 }, []);
  let h = pageHealth(snapshot());
  assert.deepEqual([h.platform.level, h.plugins.level], ["ok", "ok"]);
  assert.doesNotMatch(renderToString(<PlatformPage />), /stat-warn|fig-bad/);
  // The recorder's: CPU busy, the recordings disk nearly full, the plugin's service down.
  at({ "plat/cpu": 99, "plat/mem": 99, "plat/temp": 95 }, [
    problem("computer", undefined, "warning", { kind: "cpuBusy", pct: 99 }),
    problem("disk", "recordings", "error", { kind: "diskFull", usedPct: 99 }),
    problem("plugin", "broadcastify", "error", { kind: "serviceDown", name: "Broadcastify Calls", error: "HTTP 503" }),
  ]);
  h = pageHealth(snapshot());
  assert.deepEqual(h.platform, { level: "bad", why: "The recordings disk is 99% full" });
  assert.deepEqual(h.plugins, { level: "bad", why: "Broadcastify Calls isn't answering: HTTP 503" });
  const html = renderToString(<PlatformPage />);
  assert.match(html, /class="stat stat-hero stat-warn"/, "CPU, as the recorder judged it");
  assert.match(html, /<dt>Free<\/dt><dd><span class="fig fig-bad">/, "the disk's room, as the recorder judged it");
  assert.equal(eventText({ type: "monitorEvent", t: now(), level: "warning", kind: "problem", problem: problem("computer", undefined, "warning", { kind: "hot", celsius: 85 }) }), "Running hot: 85 °C");
  // The call store, once only in the log: the computer's light, in the recorder's words.
  at({}, [problem("store", undefined, "error", { kind: "writeFailed", error: "disk I/O error" })]);
  assert.deepEqual(pageHealth(snapshot()).platform, { level: "bad", why: "The call store couldn't write: disk I/O error" });
  assert.equal(eventText({ type: "monitorEvent", t: now(), level: "warning", kind: "problemGone", problem: problem("computer", undefined, "warning", { kind: "throttled" }) }), "Cleared · The Pi is throttled (under-voltage or heat)");
});

/** A plugin that's on and running, with what it said of its work. */
function uploader(id: string): void {
  const c = defaultConfig();
  c.plugins = { [id]: { copies: [{ id: 1, enabled: true }] } };
  const p: PluginInfo = {
    id, path: `/plugins/${id}/${id}`, custom: false, problem: null,
    manifest: { id, name: "Broadcastify Calls", version: "0.1.7", description: "", api: 1, subscribe: ["call.concluded"], audio_formats: [] },
    runtime: { state: "ok", message: "", ok: 30, skipped: 0, declined: 0, failed: 0, lastFailure: "", needs: [], log: [] },
  };
  running(c, []);
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [p] });
}

test("Plugins: a call's age at delivery, and its parts, the same for any plugin", () => {
  uploader("broadcastify");
  setView("plugins");
  // A delivery every 10 s, 2.5 s after the call's end: 0.4 s of it the upload, none held.
  const t = Date.now() / 1000;
  for (let i = 0; i < 5; i++) {
    feedSeries(t - 60 + i * 10, { "plg/broadcastify/delivered": 0.1, "plg/broadcastify/ageMs": 250, "plg/broadcastify/heldMs": 0, "plg/broadcastify/uploads": 0.1, "plg/broadcastify/uploadMs": 40, "plg/broadcastify/waitMs": 210, "plg/broadcastify/age": 2500 });
  }
  const page = text(renderToString(<PluginHealthPage />));
  assert.match(page, /Age at delivery 2\.5 s last 5 min\s*Waiting\s*2\.1 s\s*Upload\s*400 ms/);
  assert.doesNotMatch(page, /held/, "nothing held by a delay rule: not said");
});

test("Plugins: a plugin that doesn't say its upload time gives the age alone", () => {
  uploader("broadcastify");
  setView("plugins");
  feedSeries(Date.now() / 1000, { "plg/broadcastify/delivered": 0.1, "plg/broadcastify/ageMs": 6200, "plg/broadcastify/heldMs": 6000, "plg/broadcastify/uploads": 0, "plg/broadcastify/uploadMs": 0, "plg/broadcastify/waitMs": 0 });
  const html = renderToString(<PluginHealthPage />);
  assert.match(text(html), /Age at delivery 62 s last 5 min\s*Held\s*60 s/);
  assert.match(html, /doesn&#x27;t say its own upload time/);
});

test("Plugins: why calls were skipped and failed, by what the plugin said", () => {
  const c = defaultConfig();
  c.plugins = { broadcastify: { copies: [{ id: 1, enabled: true }] } };
  running(c, []);
  const show = (runtime: Partial<PluginInfo["runtime"]>) => {
    const p: PluginInfo = {
      id: "broadcastify", path: "/plugins/broadcastify/broadcastify", custom: false, problem: null,
      manifest: { id: "broadcastify", name: "Broadcastify Calls", version: "0.2.2", description: "", api: 1, subscribe: ["call.concluded"], audio_formats: [] },
      runtime: { state: "ok", message: "", ok: 0, skipped: 0, declined: 0, failed: 0, lastFailure: "", needs: [], log: [], ...runtime },
    };
    transport.onMessage({ type: "plugins", encoderFound: null, plugins: [p] });
    setView("plugins");
    return text(renderToString(<PluginHealthPage />));
  };
  // A backup node: every call already received.
  const skips = [
    { outcome: "skipped" as const, reason: "already received", calls: 460 },
    { outcome: "skipped" as const, reason: "encrypted", calls: 6 },
  ];
  let page = show({ skipped: 466, reasons: skips });
  assert.match(page, /Why skipped, this run\s*460\s*already received\s*99%\s*6\s*encrypted\s*1\.3%/);
  assert.match(page, /Failed\s*0\s*none failed/, "466 tried and skipped: not \"none tried yet\"");
  assert.doesNotMatch(page, /Why failed/);
  // Failures get their own list, by their own share.
  page = show({ ok: 10, skipped: 466, failed: 4, reasons: [...skips, { outcome: "failed", reason: "gave up after 4 tries: audio upload: HTTP 503", calls: 4 }] });
  assert.match(page, /Why failed, this run\s*4\s*gave up after 4 tries: audio upload: HTTP 503\s*100%/);
  // A plugin that gave no reason, and the reasons past those kept apart, are named by the page.
  page = show({ skipped: 5, reasons: [{ outcome: "skipped", reason: null, calls: 3 }, { outcome: "skipped", reason: null, rest: true, calls: 2 }] });
  assert.match(page, /Why skipped, this run\s*3\s*no reason given\s*60%\s*2\s*other reasons\s*40%/);
  // A service turning calls away as it means to (it has them) is its own count and list, not a skip.
  page = show({ ok: 5, declined: 3, reasons: [{ outcome: "declined", reason: "already have it", calls: 3 }] });
  assert.match(page, /Why declined, this run\s*3\s*already have it\s*100%/);
  assert.match(page, /Declined 3/);
  assert.doesNotMatch(page, /Why skipped/);
  // Nothing skipped, declined or failed: nothing said of it.
  uploader("broadcastify");
  assert.doesNotMatch(text(renderToString(<PluginHealthPage />)), /Why (skipped|declined|failed)/);
});

test("A chart of one line says what it is and in what unit, as one of several does", () => {
  const data = { t0: Date.now() / 1000 - 600, stepS: 60, v: [3, -2, 1, 0, 2, -1, 3, 0, 1, 2], lo: Array(10).fill(null), hi: Array(10).fill(null), n: Array(10).fill(1) };
  const html = renderToString(<TimeSeries lines={[{ label: "This computer's clock against pool.ntp.org, ms (+: behind)", color: "red", data }]} />);
  assert.match(text(html), /This computer(?:'|&#x27;)s clock against pool\.ntp\.org, ms \(\+: behind\)/);
});

test("A chart of one week-long step spans the week, not a few minutes (#389)", () => {
  const week = 7 * 86400;
  const data = { t0: Math.floor(Date.now() / 1000 / week) * week - week, stepS: week, v: [5], lo: [null], hi: [null], n: [60] };
  const html = renderToString(<TimeSeries lines={[{ label: "Calls a minute", color: "red", data }]} />);
  const days = new Set(text(html).match(/\b(Mon|Tue|Wed|Thu|Fri|Sat|Sun)\b/g) ?? []);
  assert.ok(days.size >= 3, `its axis reads across the week's days: ${[...days].join(" ")}`);
});

test("A y axis never has two ticks that read the same", () => {
  const whole = (v: number) => v.toFixed(0);
  // The clock chart's: 36.2 to 36.9 ms under a whole-ms format (it read 37, 37, 36, 36).
  assert.deepEqual(axisTicks(36.2, 36.9, whole), [36, 37]);
  const tenth = (v: number) => (Math.abs(v) >= 100 ? v.toFixed(0) : v.toFixed(1));
  for (const [lo, hi, f] of [[36.2, 36.9, tenth], [-3.3, 0.8, whole], [0, 1500, whole], [99.7, 100.4, tenth], [0, 0.04, tenth], [-2, 2, (v: number) => `${v.toFixed(1)} s`]] as const) {
    const t = axisTicks(lo, hi, f);
    const labels = t.map(f);
    assert.equal(new Set(labels).size, labels.length, `${lo}..${hi}: ${labels.join(", ")}`);
    assert.ok(t.length >= 2 && t[0] <= lo + 1e-9 + (t[1] - t[0]) && t[t.length - 1] >= hi - (t[1] - t[0]) - 1e-9, `${lo}..${hi}: ${t.join(", ")} spans the data`);
  }
});

test("RF: a HackRF's stages, and the sample clock's error once measured", () => {
  const c = defaultConfig();
  c.sources = [{ type: "hackrf", serial: "", centerHz: 851_000_000, rateHz: 8_000_000, lnaDb: 24, vgaDb: 30, amp: true, biasTee: false, ppm: 0 }];
  running(c, []);
  const src = (clockPpm: number | null): SourceStatus => ({ index: 0, id: 1, label: "HackRF", centerHz: 851_000_000, rateHz: 8_000_000, rateMeasured: 8_000_000, dropped: 0, errors: 0, lastError: null, ended: false, clockPpm, settings: c.sources[0] });
  const status = (clockPpm: number | null) =>
    transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [src(clockPpm)], load: 0, calls: [] });
  setView("rf");
  status(null);
  assert.doesNotMatch(text(renderToString(<RfPage />)), /Clock vs PC/, "not until it is measured");
  status(1.234);
  assert.match(text(renderToString(<RfPage />)), /Clock vs PC \+1\.23 ppm/);
  assert.match(text(renderToString(<RfPage />)), /LNA 24 · VGA 30 · amp/);
});

test("RF: a stream that's down says for how long and when it's tried again, not in its error", () => {
  const c = defaultConfig();
  c.sources = [{ id: 1, type: "stream", url: "https://feed.example/county", centerHz: 0, rateHz: 16_000, ppm: 0 }];
  running(c, []);
  const now = Date.now() / 1000;
  const status = (more: Partial<SourceStatus>) =>
    transport.onMessage({
      type: "status",
      status: { systems: [], recording: 0 } as unknown as EngineStatus,
      sources: [{ index: 0, id: 1, label: "feed.example", centerHz: 0, rateHz: 16_000, rateMeasured: 0, dropped: 0, errors: 3, lastError: "the server answered 404 Not Found", ended: false, settings: c.sources[0], ...more }],
      load: 0,
      calls: [],
    });
  setView("rf");
  status({ downS: now - 125, retryS: now + 8 });
  const t = text(renderToString(<RfPage />));
  assert.match(t, /Down 2 m/);
  assert.match(t, /Retry in [78] s/);
  assert.match(t, /the server answered 404 Not Found(?! ;)/);
  status({ downS: now - 125, retryS: null });
  assert.doesNotMatch(text(renderToString(<RfPage />)), /Retry in/, "being opened now");
  status({ downS: null, retryS: null });
  assert.doesNotMatch(text(renderToString(<RfPage />)), /Down \d/, "back");
});

test("RF: a source's rate is marked off when the recorder says so, not by the page's own sum", () => {
  const c = defaultConfig();
  c.sources = [{ id: 1, type: "hackrf", serial: "", centerHz: 851_000_000, rateHz: 8_000_000, lnaDb: 24, vgaDb: 30, amp: false, biasTee: false, ppm: 0 }];
  running(c, []);
  const src: SourceStatus = { index: 0, id: 1, label: "HackRF", centerHz: 851_000_000, rateHz: 8_000_000, rateMeasured: 7_000_000, dropped: 0, errors: 0, lastError: null, ended: false, clockPpm: null, settings: c.sources[0] };
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [src], load: 0, calls: [] });
  setView("rf");
  const rate = () => renderToString(<RfPage />).match(/<dt>Rate<\/dt><dd><span class="([^"]*)"/)?.[1];
  problems();
  assert.equal(rate(), "fig", "an eighth short, and no problem told: not marked");
  problems(problem("source", 1, "warning", { kind: "rateOff", measuredHz: 7_000_000, rateHz: 8_000_000 }));
  assert.equal(rate(), "fig fig-warn");
  assert.match(text(renderToString(<RfPage />)), /Delivering 7\.000 of 8\.000 MS\/s/, "the problem's words on the card");
});

test("RF: where a radio's samples were lost, and how its decoding keeps up", () => {
  const c = defaultConfig();
  c.sources = [{ id: 1, type: "rtlsdr", serial: "1", gainDb: 30, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0 }];
  running(c, []);
  const status = (more: Partial<SourceStatus>) =>
    transport.onMessage({
      type: "status",
      status: { systems: [], recording: 0 } as unknown as EngineStatus,
      sources: [{ index: 0, id: 1, label: "RTL-SDR SN 1", centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[0], ...more }],
      load: 0,
      calls: [],
    });
  setView("rf");
  // Not measured yet: no figures, no split.
  status({});
  let page = text(renderToString(<RfPage />));
  assert.doesNotMatch(page, /Decoding \d|Queue \d|Waited \d|Unreported \d|Queue full \d|Driver \d/);
  // The field report: nobody reported them, while decoding and its queue had room.
  status({ dropped: 30_000_000, lost: { driver: 0, queue: 0, unreported: 30_000_000 }, decodingPct: 41.2, queuePct: 1.2, waitedMs: 9 });
  page = text(renderToString(<RfPage />));
  assert.match(page, /Since start 30\.0M Unreported 30\.0M/);
  assert.doesNotMatch(page, /Queue full \d|Driver \d/);
  assert.match(page, /Decoding 41 % busy Queue 1 % full Waited 9 ms/);
  // Decoding fell behind: its queue overflowed (and the driver lost some too).
  status({ dropped: 90, lost: { driver: 30, queue: 60, unreported: 0 }, decodingPct: 97, queuePct: 100, waitedMs: 2600 });
  const html = renderToString(<RfPage />);
  assert.match(text(html), /Since start 90 Driver 30 Queue full 60/);
  assert.match(text(html), /Decoding 97 % busy Queue 100 % full Waited 2600 ms/);
  assert.match(html, /<dt>Decoding<\/dt><dd><span class="fig fig-bad">/, "busy nearly all the time: bad");
  assert.match(html, /<dt>Queue<\/dt><dd><span class="fig fig-bad">/, "full: bad");
  // Half full, and busy 80 % of the time: warnings.
  status({ dropped: 90, lost: { driver: 30, queue: 60, unreported: 0 }, decodingPct: 80, queuePct: 50, waitedMs: 1300 });
  const warn = renderToString(<RfPage />);
  assert.match(warn, /<dt>Queue<\/dt><dd><span class="fig fig-warn">/);
  assert.match(warn, /<dt>Decoding<\/dt><dd><span class="fig fig-warn">/);
});

test("RF: a radio is released and resumed while recording; its card says what's on it, its site is idle", () => {
  const c = defaultConfig();
  const rtl = (serial: string, centerHz: number): Source => ({ type: "rtlsdr", serial, gainDb: 30, agc: false, biasTee: false, centerHz, rateHz: 2_400_000, ppm: 0 });
  c.sources = [rtl("1", 851_000_000), rtl("2", 852_000_000), { type: "file", path: "x.cu8", centerHz: 853_000_000, rateHz: 2_400_000, realtime: true } as unknown as Source];
  c.systems.push(newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_000_000] }), newSystem(c, { shortName: "other", controlChannelsHz: [852_000_000] }));
  const systems = [system(0, "dcfd", [site(0, "dcfd", { site: 1 })]), system(1, "other", [{ ...site(1, "other", { site: 1 }), source: 1 }])];
  running(c, systems);
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers", "releaseRadio"] });
  const status = (i: number, label: string, more: Partial<SourceStatus> = {}): SourceStatus =>
    ({ index: i, id: i + 1, label, centerHz: c.sources[i].centerHz, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[i], ...more });
  const sources = [status(0, "RTL-SDR SN 1", { voiceChannels: 3 }), status(1, "RTL-SDR SN 2", { released: true }), status(2, "x.cu8")];
  transport.onMessage({ type: "status", status: { systems, recording: 0 } as unknown as EngineStatus, sources, load: 0, calls: [] });
  assert.deepEqual(sourceHealth(snapshot(), sources[1]), { level: "idle", why: "Radio released — Resume opens it again" });
  assert.deepEqual(siteHealth(snapshot(), { name: "other", key: "sys/other", status: systems[1].sites[0] }), { level: "idle", why: "Radio released" }, "not a red light");
  assert.notEqual(siteHealth(snapshot(), { name: "dcfd", key: "sys/dcfd", status: systems[0].sites[0] }).why, "Radio released");
  setView("rf");
  let page = text(renderToString(<RfPage />));
  assert.match(page, /Release On it: dcfd control channel, 3 calls carried this run/);
  assert.match(page, /Released Closed while the others record on.* Resume Was on it: other control channel/);
  assert.equal(page.match(/ Release /g)?.length, 1, "a capture file has no Release");
  // A recorder that can't (the browser build): no buttons, the chip still says so.
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] });
  page = text(renderToString(<RfPage />));
  assert.doesNotMatch(page, / Release | Resume |On it:/);
  assert.match(page, /Released Closed/);
});

test("The dashboard shows the problems the recorder reports, and none it doesn't", () => {
  twoSites();
  const c = snapshot().config!;
  c.sources = [{ id: 1, type: "rtlsdr", serial: "1", gainDb: 40, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0 }];
  const src: SourceStatus = { index: 0, id: 1, key: "src/rtlsdr-1", label: "RTL-SDR SN 1", centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[0] };
  transport.onMessage({ type: "status", status: { systems: twoSitesRunning(), recording: 0 } as unknown as EngineStatus, sources: [src], load: 0, calls: [] });
  // Figures that once made the page warn by its own lines: the recorder judged nothing wrong, so nothing is.
  transport.onMessage({ type: "stats", t: Date.now() / 1000, values: { "src/rtlsdr-1/clipPct": 5, "src/rtlsdr-1/peak": 0, "src/rtlsdr-1/dropped": 1000, "sys/dcfd/site/south/cc/good": 10, "sys/dcfd/site/south/cc/bad": 90 }, problems: [] });
  let h = pageHealth(snapshot());
  assert.deepEqual([h.rf.level, h.decode.level, h.radio.level], ["ok", "ok", "ok"]);
  setView("rf");
  assert.doesNotMatch(text(renderToString(<RfPage />)), /Gain too high|Dropping/);
  // The recorder's: its source clipping, south losing control messages.
  problems(problem("source", 1, "warning", { kind: "clipping", pct: 5 }), problem("site", 2, "error", { kind: "controlPoor", lostPct: 90 }));
  h = pageHealth(snapshot());
  assert.equal(h.rf.level, "warn");
  assert.match(h.rf.why, /^Gain too high · 5\.0% clipping/);
  assert.deepEqual([h.decode.level, h.decode.why], ["bad", "dcfd: south: 90% control lost — weak or distorted signal"], "the site, by its id, named by its system and its own name");
  setView("decode", "dcfd", "south");
  const html = renderToString(<DecodePage />);
  assert.match(html, /class="stat stat-kpi stat-bad"[^>]*title="Control messages not decoded/, "its figure, coloured as the recorder judged it");
  problems();
  assert.doesNotMatch(renderToString(<DecodePage />), /stat-bad/, "and not once it no longer does");
});

test("RF: a source's figures are read by the series key the recorder gave it, none before its radio opens", () => {
  const c = defaultConfig();
  c.sources = [{ id: 3, type: "rtlsdr", serial: "", gainDb: 40, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0 }];
  running(c, []);
  const src: SourceStatus = { index: 0, id: 3, key: null, label: "RTL-SDR (first)", centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[0] };
  const values = { "src/3/peak": -20, "src/3/clipPct": 3, "src/rtlsdr-00000201/peak": -12, "src/rtlsdr-00000201/clipPct": 1.5 };
  const page = (key: string | null) => {
    transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [{ ...src, key }], load: 0, calls: [] });
    transport.onMessage({ type: "stats", t: Date.now() / 1000, values, problems: [] });
    setView("rf");
    return text(renderToString(<RfPage />));
  };
  assert.match(page(null), /Headroom — dB No clipping/, "not opened: no key, none of them");
  assert.match(page("src/rtlsdr-00000201"), /Headroom 12 dB .*Clipping 1\.50 %/, "its radio's, not its number's");
  assert.match(page("src/3"), /Headroom 20 dB .*Clipping 3\.00 %/, "by its number when the recorder says so");
});

test("RF: a radio over the network shows how late its samples came; one on USB doesn't", () => {
  const c = defaultConfig();
  c.sources = [{ id: 1, type: "rtlsdr", serial: "", address: "pi.local", gainDb: 40, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0 }];
  running(c, []);
  const src: SourceStatus = { index: 0, id: 1, key: "src/rtlsdr-pi.local:1234", device: { kind: "rtlsdr", address: "pi.local:1234" }, label: "rtl_tcp pi.local:1234", centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[0] };
  const page = (values: Record<string, number>) => {
    transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [src], load: 0, calls: [] });
    transport.onMessage({ type: "stats", t: Date.now() / 1000, values, problems: [] });
    setView("rf");
    return text(renderToString(<RfPage />));
  };
  assert.match(page({ "src/rtlsdr-pi.local:1234/lateMs": 240 }), /Link delay 240 ms/);
  setView("rf", 0);
  assert.match(text(renderToString(<RfPage />)), /Link delay, ms/, "its history, on its own page");
  assert.doesNotMatch(page({ "src/rtlsdr-pi.local:1234/peak": -20 }), /Link delay/, "the recorder said nothing of it (a radio on USB never does)");
  setView("rf", 0);
  assert.doesNotMatch(text(renderToString(<RfPage />)), /Link delay/, "nor any history of it");
});

test("RF: a source whose gain may be low suggests so (no warning) and offers Tune gain; the tuning's progress, then what it kept", () => {
  const c = defaultConfig();
  c.sources = [{ id: 1, type: "rtlsdr", serial: "1", gainDb: 25.4, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0 }];
  running(c, []);
  const src: SourceStatus = { index: 0, id: 1, label: "RTL-SDR SN 1", centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[0] };
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [src], load: 0, calls: [] });
  // The corpus capture: peaks about −32 dBFS, a minute of them (the recorder's `quiet`): the recorder suggests more gain.
  const low = problem("source", 1, "info", { kind: "gainLow", peakDb: -32 });
  problems(low);
  setView("rf");
  let page = text(renderToString(<RfPage />));
  assert.match(page, /Gain may be low · peaks -32 dBFS — raise it in Setup/, "no tuner here: the fix by hand");
  assert.match(page, /Suggestion Gain may be low/);
  assert.equal(sourceHealth(snapshot(), src).level, "ok", "a suggestion, not a warning (#222)");
  assert.doesNotMatch(page, /Tune gain/);
  // A View user: what's wrong, not what they can't do about it.
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "listen", surveyBands: [], capabilities: ["service", "drivers", "tuneGain"] });
  page = text(renderToString(<RfPage />));
  assert.match(page, /Gain may be low · peaks -32 dBFS(?! —)/);
  assert.doesNotMatch(page, /Tune gain|in Setup/);
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers", "tuneGain"] });
  page = text(renderToString(<RfPage />));
  assert.match(page, /Gain may be low · peaks -32 dBFS — Tune gain/);
  assert.match(renderToString(<RfPage />), /<button class="btn primary small"[^>]*>Tune gain<\/button>/, "the button, standing out");
  const report = { source: 1, radio: "Source 1", plan: [], scored: ["dcfd"], watched: [], start: [["gain", 25.4]] as [string, number][], estimateS: 1482, applied: false };
  transport.onMessage({ type: "tune", ...report, phase: "running", tried: [], now: [["gain", 33.8]], elapsedS: 60 });
  page = text(renderToString(<RfPage />));
  assert.match(page, /Tuning Elapsed 1 m of ~25 m Tried 0 Trying 33\.8 dB Stop/);
  transport.onMessage({ type: "tune", ...report, phase: "done", tried: [], best: [["gain", 33.8]], applied: true, elapsedS: 600 });
  page = text(renderToString(<RfPage />));
  assert.match(page, /Tune gain Kept 33\.8 dB Tried 0 Took 10 m/);
  // Tuned and none better (the live WMATA RTL: its control channel decoded in full at every gain): the recorder suggests nothing.
  const tried = [{ candidate: [["gain", 33.8]] as [string, number][], against: report.start, kept: false, systems: [], clipPct: 0, cmp: { diff: 0, se: 0.2, incumbent: 99.8, candidate: 99.8 } }];
  transport.onMessage({ type: "tune", ...report, phase: "done", tried, elapsedS: 600 });
  problems();
  page = text(renderToString(<RfPage />));
  assert.doesNotMatch(page, /Gain may be low/, "the tuner's word wins");
  assert.match(page, /Tune gain Best as it is Tried 1/);
  // Setup changed the radio since: the recorder suggests it again.
  transport.onMessage({ type: "tune", ...report, phase: "done", tried, elapsedS: 600, outdated: true });
  problems(low);
  page = text(renderToString(<RfPage />));
  assert.match(page, /Gain may be low · peaks -32 dBFS — Tune gain/);
  assert.match(page, /Best changed since/);
  assert.equal(eventText({ type: "monitorEvent", t: 0, level: "info", kind: "problem", problem: problem("source", 1, "info", { kind: "gainLow", peakDb: -32 }), title: "Source 1" }), "Source 1: Gain may be low · peaks -32 dBFS — Tune gain");
});

test("RF: each source card shows the serial its radio opened, and says so when the source names none (first free)", () => {
  const c = defaultConfig();
  const rtl = (serial: string): Source => ({ type: "rtlsdr", serial, gainDb: 30, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0 });
  c.sources = [rtl("00000201"), rtl(""), rtl("")];
  running(c, []);
  const st = (i: number, label: string, opened?: SourceStatus["opened"]): SourceStatus => ({ index: i, id: i + 1, label, centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[i], opened });
  const sources = [st(0, "RTL-SDR 00000201", { serial: "00000201", model: "Blog V4" }), st(1, "RTL-SDR (first)", { serial: "00000091", model: "RTL2838UHIDIR" }), st(2, "RTL-SDR (first)")];
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources, load: 0, calls: [] });
  setView("rf");
  const html = renderToString(<RfPage />);
  const page = text(html);
  assert.match(page, /SN 00000201(?! · first free)/, "named in Setup: the serial alone");
  assert.match(page, /SN 00000091 · first free/, "named none: which one it took");
  assert.equal(page.match(/SN \d+/g)?.length, 2, "not opened yet: no serial to show");
  assert.match(html, /title="RTL-SDR \(first\) — opened RTL2838UHIDIR · SN 00000091"/, "the hover names the radio too");
});

test("RF: a source nothing needs says it can probably go; one in use doesn't", () => {
  const c = defaultConfig();
  const rtl = (serial: string, centerHz: number): Source => ({ id: Number(serial), type: "rtlsdr", serial, gainDb: 25, agc: false, biasTee: false, centerHz, rateHz: 2_400_000, ppm: 0 });
  c.sources = [rtl("1", 851_000_000), rtl("2", 853_000_000)];
  running(c, []);
  const src = (i: number, unused: boolean): SourceStatus => ({ index: i, id: i + 1, label: `RTL-SDR SN ${i + 1}`, centerHz: c.sources[i].centerHz, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: c.sources[i], voiceChannels: 0, unused });
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [src(0, false), src(1, true)], load: 0, calls: [] });
  setView("rf");
  const page = text(renderToString(<RfPage />));
  assert.equal(page.split("You can probably remove it").length - 1, 1, "on the spare's card only");
  assert.match(page, /Source 2 · RTL-SDR .*Unused Probably removable The other sources reach every channel the config lists, and no call has used this one/);
});

test("RF: a source's card is called as Setup calls it, and its kind, a new name at once; its radio's label on hover", () => {
  const c = defaultConfig();
  const rtl = (serial: string, name?: string): Source => ({ id: Number(serial), type: "rtlsdr", serial, gainDb: 25, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0, ...(name ? { name } : {}) });
  c.sources = [rtl("1"), rtl("2", "Whip")];
  running(c, []);
  const st = (i: number): SourceStatus => ({ index: i, id: i + 1, label: `RTL-SDR SN ${i + 1}`, centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: rtl(String(i + 1)) });
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [st(0), st(1)], load: 0, calls: [] });
  setView("rf");
  let html = renderToString(<RfPage />);
  assert.match(html, /<span title="RTL-SDR SN 1">Source 1 · RTL-SDR<\/span>/);
  assert.match(html, /<span title="RTL-SDR SN 2">Source 2 \(Whip\) · RTL-SDR<\/span>/);
  assert.ok(titles(html).length >= 4 && titles(html).every((t) => !/RTL-SDR SN/.test(t)), "the radio's label only on hover");
  assert.match(html, /<span title="RTL-SDR SN 2">Waterfall · <!-- -->Source 2 \(Whip\) · RTL-SDR<\/span>/);
  // Renamed (and moved first) while recording: the card follows its radio and its new name.
  transport.onMessage({ type: "config", config: { ...c, sources: [rtl("2", "Roof"), rtl("1")] }, version: 2 });
  html = renderToString(<RfPage />);
  assert.match(html, /<span title="RTL-SDR SN 2">Source 1 \(Roof\) · RTL-SDR<\/span>/);
  assert.match(html, /<span title="RTL-SDR SN 1">Source 2 · RTL-SDR<\/span>/);
});

test("A running source is called by its title and kind, not its label; one the config no longer has, by its label", () => {
  const c = defaultConfig();
  const rtl = (serial: string, name?: string): Source => ({ id: Number(serial) + 1, type: "rtlsdr", serial, gainDb: 25, agc: false, biasTee: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0, ...(name ? { name } : {}) });
  const args = "driver=remote,remote=tcp://radio.example:55132,remote:driver=airspy";
  const soapy: Source = { id: 1, type: "soapy", args, agc: false, gainDb: null, gains: {}, antenna: "", settings: "", centerHz: 771_000_000, rateHz: 2_500_000, ppm: 0, name: "700-band" };
  c.sources = [soapy, rtl("1"), rtl("2", "roof")];
  const st = (i: number, label: string, settings: Source): SourceStatus => ({ index: i, id: i + 1, label, centerHz: 851_000_000, rateHz: 2_400_000, rateMeasured: 2_400_000, dropped: 0, errors: 0, lastError: null, ended: false, settings: { ...settings, name: undefined } });
  const sources = [st(0, `SoapySDR ${args}`, soapy), st(1, "RTL-SDR SN 1", rtl("1")), st(2, "RTL-SDR SN 2", rtl("2"))];
  assert.deepEqual(sources.map((x) => sourceName({ sources, config: c }, x)), ["Source 1 (700-band) · SoapySDR", "Source 2 · RTL-SDR", "Source 3 (roof) · RTL-SDR"]);
  // Removed from the config since Start (or no config yet): what the recorder calls its radio.
  assert.equal(sourceName({ sources, config: { ...c, sources: [soapy, rtl("1")] } }, sources[2]), "RTL-SDR SN 2");
  assert.equal(sourceName({ sources, config: null }, sources[0]), `SoapySDR ${args}`);
});

test("Events: a trouble coming and going is one row, counted; its start replaces the episode's, its end its end", () => {
  const mem = problem("computer", undefined, "warning", { kind: "memoryShort", usedPct: 58 });
  const ev = (t: number, kind: "problem" | "problemGone", more: Partial<ProblemEvent> = {}): MonitorEvent => ({ type: "monitorEvent", t, level: "warning", kind, problem: mem, episode: 1, sinceS: 100, ...more });
  let events: MonitorEvent[] = [];
  for (const e of [
    ev(100, "problem"),
    ev(300, "problemGone", { ends: true }),
    ev(900, "problem", { times: 2 }),
    { type: "monitorEvent", t: 1000, level: "info", kind: "tgFirstSeen", system: "dcfd", talkgroup: 5, alphaTag: "" } as const,
    ev(1100, "problemGone", { times: 2, ends: true }),
  ])
    events = withEvent(events, e);
  assert.deepEqual(events.map((e) => e.t), [900, 1000, 1100], "the episode's start and end, once each");
  const rows = eventRows(events);
  assert.deepEqual(rows.map((r) => [r.e.kind, r.end?.kind, r.at]), [["problem", "problemGone", 1100], ["tgFirstSeen", undefined, 1000]], "latest first");
  const s = snapshot();
  assert.equal(lasted(s, rows[0]), "×2 over 17 m");
  assert.equal(lasted(s, rows[1]), null, "a one-off");
  const csv = eventsCsv(eventRows([ev(1_800_000_000, "problem", { problem: problem("plugin", "openmhz", "warning", { kind: "pluginState", message: 'retrying, "reset"' }), episode: 9, sinceS: 1_800_000_000 }), ev(1_800_000_010, "problemGone", { problem: problem("plugin", "openmhz", "warning", { kind: "pluginState", message: 'retrying, "reset"' }), episode: 9, sinceS: 1_800_000_000, ends: true })]));
  assert.equal(csv, `start,end,level,page,system,event,lasted_s,times\n2027-01-15T08:00:00.000Z,2027-01-15T08:00:10.000Z,warning,Plugins,,"openmhz: retrying, ""reset""",10,1\n`);
});

test("Events: a control channel lost and regained is one row with how long it lasted", () => {
  transport.onConnection(true);
  twoSites();
  host({});
  problems();
  const now = Date.now() / 1000;
  const lost = problem("site", 2, "error", { kind: "controlLost", hz: 851_500_000 });
  const at = { system: "dcfd", site: "south" };
  transport.onMessage({ type: "monitorEvent", t: now - 200, level: "error", kind: "problem", problem: lost, ...at, episode: 3, sinceS: now - 200 });
  transport.onMessage({ type: "monitorEvent", t: now - 20, level: "error", kind: "problemGone", problem: lost, ...at, episode: 3, sinceS: now - 200, ends: true });
  const rows = eventRows(snapshot().events);
  assert.equal(rows.length, 1, "one row");
  assert.equal(lasted(snapshot(), rows[0]), "3 m");
  const feed = text(renderToString(<EventFeed events={snapshot().events} />));
  assert.match(feed, /dcfd site south: Control channel lost, hunting · 851\.50* MHz .* 3 m/);
  assert.doesNotMatch(feed, /Going on/, "it ended: nothing going on");
  assert.deepEqual(eventAt(rows[0].e), ["decode", "dcfd"], "its site's system, by id");
});

test("Events: a type turned off isn't listed anywhere, a gain maybe low until asked for; Clear leaves what's going on (#509)", () => {
  const now = Date.now() / 1000;
  transport.onConnection(true);
  twoSites();
  host({});
  const low = problem("source", 1, "info", { kind: "gainLow", peakDb: -32 });
  const lost = problem("site", 1, "error", { kind: "controlLost", hz: null });
  for (const e of [
    { t: now - 50, level: "error", kind: "problem", problem: lost, system: "dcfd", episode: 90, sinceS: now - 50 },
    { t: now - 45, level: "info", kind: "problem", problem: low, title: "Source 1", episode: 91, sinceS: now - 45 },
    { t: now - 40, level: "info", kind: "tgFirstSeen", system: "dcfd", talkgroup: 78, alphaTag: "Ladder" },
  ] as MonitorEvent[])
    transport.onMessage({ ...e, type: "monitorEvent" } as MonitorEvent);
  problems(lost, low);
  setView("events");
  const page = () => text(renderToString(<EventsPage />));
  const feed = () => text(renderToString(<EventFeed events={snapshot().events} />));
  assert.doesNotMatch(page() + feed(), /Gain may be low/);
  assert.match(page(), /Types · 1 off/, "and says so");
  listEvents(["gainLow"], true);
  assert.match(page(), /Source 1: Gain may be low/);
  assert.match(feed(), /Source 1: Gain may be low/);
  listEvents(["tgFirstSeen", "controlLost"], false);
  assert.doesNotMatch(page() + feed(), /Ladder|Control channel lost|Going on/);
  assert.match(page(), /Types · 2 off/);
  listEvents(["tgFirstSeen", "controlLost"], true);
  clearEvents(true);
  assert.doesNotMatch(page() + feed(), /Ladder/);
  assert.match(page(), /Control channel lost.*going on/, "still going on");
  assert.match(page(), /Show cleared/);
  transport.onMessage({ type: "monitorEvent", t: now, level: "info", kind: "tgFirstSeen", system: "dcfd", talkgroup: 79, alphaTag: "Engine" });
  assert.match(feed(), /Engine/, "what comes after is listed");
  clearEvents(false);
  assert.match(page(), /Ladder/);
  listEvents(["gainLow"], false);
});

test("Events: each type is under the page its events open", () => {
  const c = snapshot().config;
  const types = EVENT_TYPES as Record<string, [string, string]>;
  assert.equal(eventType({ type: "monitorEvent", t: 0, level: "info", kind: "problemGone", problem: problem("source", 1, "info", { kind: "gainLow", peakDb: -32 }) }), "gainLow", "an end is its problem's type");
  const about = { rf: ["source", 1], plugins: ["plugin", "openmhz"], platform: ["computer", undefined] } as const;
  for (const [kind, [page]] of Object.entries(types)) {
    if (["tgFirstSeen", "unitFirstSeen", "tonePattern", "alert", "clockStep", "spoolFull"].includes(kind)) continue;
    const [of, id] = page === "decode" ? (["site", 1] as const) : page === "radio" ? (["system", 1] as const) : about[page as keyof typeof about];
    assert.equal(problemAt(c, problem(of, id, "warning", { kind } as never))[0], page, kind);
  }
});

test("Events: the page lists every event kept, by system and kind, and Lately and a system's page show the latest", () => {
  const now = Date.now() / 1000;
  transport.onConnection(true);
  twoSites();
  host({});
  const lost = problem("site", 1, "error", { kind: "controlLost", hz: null });
  const hosts = problem("computer", undefined, "warning", { kind: "hostsDown", upPct: 0, down: ["openmhz.com"] });
  for (const e of [
    // Named as it was called then ("old"): the page finds its system by the site's id.
    { t: now - 50, level: "error", kind: "problem", problem: lost, system: "old", episode: 70, sinceS: now - 50 },
    { t: now - 40, level: "info", kind: "tgFirstSeen", system: "other", talkgroup: 77, alphaTag: "Elsewhere" },
    { t: now - 30, level: "warning", kind: "problem", problem: hosts, episode: 71, sinceS: now - 30 },
  ] as MonitorEvent[])
    transport.onMessage({ ...e, type: "monitorEvent" } as MonitorEvent);
  // The recorder's list says what's going on: the site's control channel; the hosts are fine again (their end not yet in the feed).
  problems(lost);
  setView("events");
  const all = text(renderToString(<EventsPage />));
  assert.match(all, /No host checked answers: openmhz\.com .* other: new talkgroup Elsewhere .* old: Control channel lost, hunting .* going on/, "the latest first");
  assert.doesNotMatch(all, /openmhz\.com going on/, "not on the list: not going on");
  assert.match(all, /Every system/);
  setView("events", "dcfd");
  const one = text(renderToString(<EventsPage />));
  assert.match(one, /old: Control channel lost/);
  assert.doesNotMatch(one, /Elsewhere|openmhz/, "another system's, and the computer's, aren't");
  assert.match(text(renderToString(<EventFeed events={snapshot().events} />)), /Lately Going on 1 Kept/, "the list's troubles");
  problems(lost, problem("source", 7, "warning", { kind: "dropping", perS: 3 }), problem("source", 8, "info", { kind: "gainLow", peakDb: -30 }));
  assert.match(text(renderToString(<EventFeed events={snapshot().events} />)), /Lately Going on 2 Kept/, "a suggestion isn't trouble");
  setView("radio", "dcfd");
  const page = text(renderToString(<RadioPage />));
  assert.match(page, /Events 1 .*old: Control channel lost/, "its own problems, by the site's id");
  assert.doesNotMatch(page, /Elsewhere/);
  setView("radio", "other");
  assert.doesNotMatch(text(renderToString(<RadioPage />)), /Control channel lost/, "not another system's");
});

test("Events: an update from a service that keeps failing is listed, and turns no light", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ id: 1, shortName: "dcfd", type: "p25", controlChannelsHz: [855e6] })];
  running(c, []);
  const failing = (service: "directory" | "radioReference") => problem("system", 1, "info", { kind: "updateFailing", service, error: "HTTP 500" });
  problems();
  const light = pageHealth(snapshot()).radio.level;
  problems(failing("directory"), failing("radioReference"));
  assert.equal(pageHealth(snapshot()).radio.level, light, "a suggestion, not a warning");
  assert.ok(!sameProblem(failing("directory"), failing("radioReference")), "each service's is its own");
  assert.ok(sameProblem(failing("directory"), failing("directory")));
  const told = eventText({ type: "monitorEvent", t: 0, level: "info", kind: "problem", problem: failing("radioReference"), system: "dcfd" });
  assert.equal(told, "dcfd: Updates from RadioReference keep failing: HTTP 500");
  assert.equal(problemText(snapshot(), failing("directory")), "Sharing with the directory keeps failing: HTTP 500");
});

test("Events: the browser keeps the newest of the heard and of the rest, each as many as the recorder", () => {
  let events: MonitorEvent[] = [];
  const kept = { heard: 2, rest: 3 };
  for (let t = 0; t < 10; t++) events = withEvent(events, t % 2 ? { type: "monitorEvent", t, level: "info", kind: "tgFirstSeen", system: "dcfd", talkgroup: t, alphaTag: "" } : { type: "monitorEvent", t, level: "warning", kind: "clockStep", byMs: 5000 }, kept);
  assert.deepEqual(events.map((e) => e.t), [4, 6, 7, 8, 9], "new radios don't push out the rest");
  assert.deepEqual([EVENTS_KEPT.heard, EVENTS_KEPT.rest, HEARD_KINDS], [500, 1000, ["tgFirstSeen", "unitFirstSeen", "tonePattern"]]);
});

test("Lately: a source event says what the source was called then, its radio only on hover", () => {
  const radio = "SoapySDR driver=remote,remote=tcp://radio.example:55132,remote:driver=airspy,remote:prot=tcp";
  const src: SourceStatus = { index: 0, id: 7, label: radio, centerHz: 0, rateHz: 0, rateMeasured: 0, dropped: 0, errors: 0, lastError: null, ended: false, settings: newSoapy() };
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [src], load: 0, calls: [] });
  const ev = (kind: "problem" | "problemGone", what: ProblemWhat): MonitorEvent => ({ type: "monitorEvent", t: Date.now() / 1000, level: "warning", kind, problem: problem("source", 7, "warning", what), title: "Source 2 (700-band)" });
  const html = renderToString(<EventFeed events={[ev("problem", { kind: "dropping", perS: 3 }), ev("problem", { kind: "clipping", pct: 2 }), ev("problemGone", { kind: "dropping", perS: 3 })]} />);
  const shown = text(html);
  assert.doesNotMatch(shown, /driver=|radio\.example/, "no device arguments in the line");
  assert.match(shown, /Source 2 \(700-band\): Dropping samples/);
  assert.match(shown, /Source 2 \(700-band\): Gain too high · 2\.0% clipping/);
  assert.match(shown, /Source 2 \(700-band\): Cleared · Dropping samples/);
  assert.equal(html.split(`title="${radio}"`).length - 1, 3, "the radio on hover");
});

test("History spans: a week from memory or files; further as the store keeps the dashboard's history", () => {
  const spans = (st: Parameters<typeof rangesFor>[0], history = true) => rangesFor(st, history).map((r) => r.v).join(" ");
  const store = { backend: "sqlite" as const, retentionDays: 120, commitSeconds: 300 };
  assert.equal(spans(store, false), "1h 24h 7d", "no store (the browser build, or one that didn't open)");
  assert.equal(spans(store), "1h 24h 7d 30d 90d 1y", "a year by default");
  assert.equal(spans({ ...store, backend: "postgres", statsDays: 90 }), "1h 24h 7d 30d 90d");
  assert.equal(spans({ ...store, statsDays: 0 }), "1h 24h 7d 30d 90d 1y", "0: all of it");
  // Past a week, only the spans the history reaches into: each shows more than the one before (#389).
  const now = 1_800_000_000;
  const kept = (days: number) => rangesFor(store, true, now - days * 86400, now).map((r) => r.v).join(" ");
  assert.equal(kept(2), "1h 24h 7d", "two days of history: a week's chart shows all of it");
  assert.equal(kept(9), "1h 24h 7d 30d", "nine days: 30 days shows the nine");
  assert.equal(kept(40), "1h 24h 7d 30d 90d");
  assert.equal(kept(120), "1h 24h 7d 30d 90d 1y");
  assert.equal(rangesFor(store, true, null, now).map((r) => r.v).join(" "), "1h 24h 7d 30d 90d 1y", "not known yet: all");
});
