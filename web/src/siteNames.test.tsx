// The names of the sites a system announces (siteNames.ts): whose row is whose, what the directory may
// change, the name a neighbour takes along when it's added, and where they show. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, newSystem, normalizeSystem, startProblem } from "./config.ts";
import { addSite, snapshot, transport } from "./controller.ts";
import { addSystem, type Bundle } from "./directoryImport.tsx";
import { adjacentCcMarks, Neighbours } from "./dash/Systems.tsx";
import { runningSites } from "./dash/data.ts";
import type { Config, EngineStatus, Origin, SiteName, System, SystemStatus } from "./protocol.ts";
import { NeighbourNames } from "./SiteNames.tsx";
import { freeSiteName } from "./rules.ts";
import { askDirectory, forgetSiteName, placeOf, setSiteName, siteNamed, takeDirectoryNames, takeSiteNames } from "./siteNames.ts";

const own = { wacn: 0x92c17, sysId: 0x457, rfss: 1, site: 1 };
const at = (site: number, more = {}) => ({ wacn: 0x92c17, sysId: 0x457, rfss: 1, site, ...more });
const p25 = (siteNames: SiteName[] = [], shortName = "psn"): System => normalizeSystem({ shortName, type: "p25", controlChannelsHz: [851_012_500], expect: own, siteNames });
const by = { shortName: "psn", identity: own };
const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");

function connected(systems: System[], adjacent = [{ identity: at(7), freqHz: 852_137_500 }], access: "control" | "listen" = "control"): Config {
  transport.send = () => {};
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: { ...defaultConfig(), systems }, version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access, surveyBands: [], capabilities: [] } as never);
  const st = systems.map((s, index) => ({
    index, id: s.id, shortName: s.shortName, activeCalls: 0, recording: 0, callsConcluded: 0, share: null,
    sites: index ? [] : [{ index: 0, siteId: 1, key: "sys/psn", name: s.shortName, nowS: 1, controlChannelHz: 851_012_500, source: 0, identity: own, good: 9, bad: 0, modulation: null, activeCalls: 0, recording: 0, callsConcluded: 0, mismatch: null, adjacent }],
  })) as unknown as SystemStatus[];
  transport.onMessage({ type: "status", status: { systems: st, recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
  return snapshot().config!;
}

test("a row names the site at its address; a network it leaves out is the announcing system's", () => {
  const c = { ...defaultConfig(), systems: [p25([{ site: { rfss: 1, site: 7 }, name: "North Tower" }, { site: at(7, { sysId: 0x954 }), name: "Next county" }])] };
  const named = (id: object) => siteNamed(c, "p25", id, by)?.name;
  assert.equal(named(at(7)), "North Tower");
  assert.equal(named(at(7, { sysId: 0x954 })), "Next county", "another system's site of the same number");
  assert.equal(named(at(7, { sysId: 0x111 })), undefined);
  assert.equal(named(at(7, { rfss: 2 })), undefined);
  assert.equal(named(at(8)), undefined);
  // Asked by a system that has no row for it: another's row counts only if it says the whole network.
  assert.equal(siteNamed(c, "p25", at(7, { sysId: 0x954 }), { shortName: "other", identity: {} })?.name, "Next county");
  assert.equal(siteNamed(c, "p25", at(7), { shortName: "other", identity: {} }), undefined);
  assert.equal(siteNamed(c, "nxdn", at(7)), undefined, "of another kind");
});

test("the user's name is never replaced by the directory's; the directory's own is", () => {
  const sys = p25();
  const dir: Origin = { kind: "directory", name: "d", at: 5 };
  const edited = () => sys.siteNames!.map((r) => r.origin?.kind);
  setSiteName(sys, at(7), " North Tower ", own);
  takeDirectoryNames(sys, [{ site: at(7), name: "TWR 7", near: "Huntington, WV", origin: dir }, { site: at(8), name: "Old", origin: dir }, { site: at(9), near: "Wyoming County, WV" }], own);
  assert.deepEqual(edited(), ["edited", "directory", undefined]);
  assert.deepEqual(sys.siteNames, [
    { site: at(7), name: "North Tower", near: "Huntington, WV", origin: sys.siteNames![0].origin },
    { site: at(8), name: "Old", origin: dir },
    { site: at(9), near: "Wyoming County, WV" },
  ]);
  takeDirectoryNames(sys, [{ site: at(8), name: "New", origin: dir }], own);
  assert.equal(sys.siteNames![1].name, "New");
  setSiteName(sys, at(8), "Mine", own);
  assert.equal(edited()[1], "edited");
  takeDirectoryNames(sys, [{ site: at(8), name: "New", origin: dir }], own);
  assert.equal(sys.siteNames![1].name, "Mine", "renamed by hand: yours from then on");
  // Cleared: where it is stays; with nothing left, the row goes, then the key.
  setSiteName(sys, at(7), "", own);
  assert.deepEqual(sys.siteNames![0], { site: at(7), near: "Huntington, WV" });
  for (const n of [7, 8, 9]) forgetSiteName(sys, at(n), own);
  assert.ok(!("siteNames" in sys));
  const joined = p25([{ site: at(7), name: "Mine" }]);
  takeSiteNames(joined, [{ site: at(7), name: "Theirs" }, { site: at(8), name: "Eight" }]);
  assert.deepEqual(joined.siteNames!.map((r) => r.name), ["Mine", "Eight"], "a system made part of this one brings its names");
});

test("Decode, RF and Setup show them; a listen-only page can't change them", () => {
  const names: SiteName[] = [{ site: at(7), name: "North Tower", near: "Huntington, WV", origin: { kind: "directory", at: 5 } }];
  const c = connected([p25(names)]);
  const s = snapshot();
  const page = () => text(renderToString(<Neighbours s={snapshot()} sites={runningSites(s.status!.systems)} />));
  assert.match(page(), /North Tower near Huntington, WV .*RFSS 1 · Site 7 · 852\.1375.* Rename Add .*Look up names/);
  const setup = renderToString(<NeighbourNames c={c} i={0} foldKey="x" />);
  assert.ok(setup.includes('value="North Tower"') && text(setup).includes("directory") && text(setup).includes("Add a name"), setup);
  const radio = { type: "hackrf" as const, serial: "", centerHz: 852_000_000, rateHz: 4_000_000, lnaDb: 24, vgaDb: 30, amp: false, biasTee: false, ppm: 0 };
  const marks = adjacentCcMarks({ ...s, sources: [{ rateHz: 4_000_000, centerHz: 852_000_000, settings: radio } as never] });
  assert.deepEqual(marks.map((m) => m.label), ["North Tower"]);
  connected([p25(names)], undefined, "listen");
  assert.match(page(), /North Tower/);
  assert.doesNotMatch(page(), /Rename|Add|Look up/);
});

test("a neighbour that's added takes its name along, one Start takes", () => {
  const c0 = defaultConfig();
  const sys = p25([{ site: at(7), name: "North Tower" }, { site: at(8), name: "town" }, { site: at(9, { sysId: 0x954 }), name: "Next county" }, { site: at(5), near: "Huntington, WV" }]);
  const town = newSystem(c0, { shortName: "town", controlChannelsHz: [855_000_000] });
  connected([sys, town]);
  const add = (id: object, hz: number, same = true) => addSite([hz], id, "p25", { shortName: "psn", same });
  add(at(7), 852_137_500);
  add(at(8), 852_500_000);
  add(at(5), 852_600_000);
  add(at(9, { sysId: 0x954 }), 853_000_000, false);
  const c = snapshot().config!;
  assert.deepEqual(c.systems[0].sites.slice(1).map((x) => x.name), ["North Tower", "town 2", "psn-1-5"], "never another system's short name; a town isn't a name");
  assert.equal(c.systems.at(-1)!.sites[0].name, "Next county");
  assert.deepEqual(c.systems[0].siteNames, [{ site: at(5), near: "Huntington, WV" }], "the site has the name now");
  assert.ok(!/named/.test(startProblem(c) ?? ""), startProblem(c) ?? "");
  assert.equal(freeSiteName(c, c.systems[0], "North Tower"), "North Tower 2");
});

test("an imported system's sites given one name in the directory each get their own", async () => {
  // (The last test's edit is kept 300 ms after it, and a config sent meanwhile is set aside.)
  await new Promise((r) => setTimeout(r, 400));
  transport.onMessage({ type: "configSaved", version: 2 } as never);
  connected([p25([], "main")]);
  const site = (n: number, name: string) => ({ name, controlChannelsHz: [851_000_000 + n * 1e5], expect: at(n) });
  addSystem({ format: "trp-system", v: 1, source: { directory: "https://trunkrecorder.pro/directory", id: "sys_1", rev: 1, url: "" }, system: { shortName: "x", type: "p25", sites: [site(1, "Main"), site(2, "Main"), site(3, "main")] }, talkgroupsCsv: "" } as unknown as Bundle, "x", [0, 1, 2], {});
  assert.deepEqual(snapshot().config!.systems[1].sites.map((x) => x.name), ["Main", "Main 2", "main 2"]);
});

/** A directory of these answers, by path; what was asked of it. */
function directory(answers: Record<string, unknown>) {
  const asked: string[] = [];
  const get = (async (url: string) => {
    const path = url.replace("https://d/directory/api/v1", "");
    asked.push(path);
    return path in answers ? new Response(JSON.stringify(answers[path])) : new Response("{}", { status: 404 });
  }) as unknown as typeof fetch;
  return { asked, get };
}
const tx = (site: string, placeName: string, countyName = "Cabell County", state = "WV") => ({ site, state, county: "1", place: "2", countyName, placeName });
const site = (id: string, n: number, name: string, hz: number) => ({ id, name, rfss: 1, site: n, controlChannelsHz: [hz] });

test("the directory is asked by WACN and System ID, and says names and towns", async () => {
  const d = directory({
    "/identify?claim=p25%3A92c17.457": { matches: [{ kind: "site", id: "site_x" }, { kind: "system", id: "sys_1" }, { kind: "system", id: "sys_1" }] },
    "/systems/sys_1": { id: "sys_1", wacn: 0x92c17, sysId: 0x457, sites: [site("s7", 7, "North Tower", 1), site("s8", 8, "", 1), site("s9", 9, "", 1)] },
    "/systems/sys_1/where": { transmitters: [tx("s7", "Huntington city"), tx("s8", "")] },
  });
  const found = await askDirectory("https://d", [7, 8, 9, 10].map((n) => ({ identity: at(n), freqHz: 852e6 })), undefined, d.get);
  assert.deepEqual(found, [
    { site: at(7), name: "North Tower", near: "Huntington, WV", origin: { kind: "directory", name: "d", at: found[0].origin?.at } },
    { site: at(8), near: "Cabell County, WV" },
  ]);
  assert.deepEqual(d.asked, ["/identify?claim=p25%3A92c17.457", "/systems/sys_1", "/systems/sys_1/where"], "no site, frequency or place of ours in it");
  await assert.rejects(askDirectory("https://d", [{ identity: at(7) }], undefined, (async () => new Response("", { status: 429 })) as never), /^Error: The directory lookup failed: too many requests/);
});

test("under the WACN everyone uses, a site is the one on the frequency announced, or the linked system's", async () => {
  const id = { wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 7 };
  const sys = (n: string, name: string, hz: number) => ({ id: n, wacn: 0xbee00, sysId: 0x1a2, sites: [site(`s${n}`, 7, name, hz)] });
  const answers = {
    "/identify?claim=p25%3Abee00.1a2": { matches: [{ kind: "system", id: "sys_far" }, { kind: "system", id: "sys_near" }] },
    "/systems/sys_far": sys("sys_far", "Oregon", 851_000_000), "/systems/sys_near": sys("sys_near", "Here", 852_137_500),
    "/systems/sys_far/where": { transmitters: [] }, "/systems/sys_near/where": { transmitters: [] },
  };
  const names = async (freqHz: number, linked?: string) => (await askDirectory("https://d", [{ identity: id, freqHz }], linked, directory(answers).get)).map((r) => r.name);
  assert.deepEqual(await names(852_137_500), ["Here"]);
  assert.deepEqual(await names(860_000_000), [], "neither: not guessed");
  assert.deepEqual(await names(860_000_000, "sys_near"), ["Here"]);
});

test("where a site is: its one city, else its one county, else not said", () => {
  assert.equal(placeOf([tx("a", "Indianapolis city (balance)", "Marion County", "IN")]), "Indianapolis, IN");
  assert.equal(placeOf([tx("a", "Huntington city"), tx("a", "Barboursville village")]), "Cabell County, WV", "simulcast over a county");
  assert.equal(placeOf([tx("a", "", "Cabell County"), tx("a", "", "Wayne County")]), undefined);
  assert.equal(placeOf([]), undefined);
});
