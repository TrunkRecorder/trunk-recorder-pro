// Importing a system from the systems directory: its bundle, the link that
// brings it, finding a system the config already has, merging talkgroups
// without replacing anyone's names, and adding or updating. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeSystem } from "./config.ts";
import { snapshot, transport } from "./controller.ts";
import { addSystem, findExisting, freeShortName, ImportDialog, importUrl, parseBundle, updateSystem, type Bundle } from "./directoryImport.tsx";
import type { Config, Talkgroup, ToRecorder } from "./protocol.ts";
import { mergeTalkgroups, readTalkgroupFile, talkgroup } from "./talkgroups.ts";

/** DC Fire and EMS as the directory hands it over (GET /systems/{id}/config). */
const bundle = (): Bundle => ({
  format: "trp-system",
  v: 1,
  source: { directory: "https://trunkrecorder.pro/directory", id: "sys_dcfd", rev: 12, url: "https://trunkrecorder.pro/directory/systems/sys_dcfd" },
  system: {
    shortName: "dc-fire-and-ems", name: "DC Fire and EMS", type: "p25", enabled: true, directory: { id: "sys_dcfd" },
    fcc: { "857987500": { callSign: "WPXT459", from: "air" } },
    sites: [
      { enabled: true, controlChannelsHz: [857_987_500, 855_462_500], modulation: "auto", expect: { nac: 0x443, wacn: 0xbee00, sysId: 0x445, rfss: 1, site: 3 }, voiceChannelsHz: [], directoryId: "site_13" },
      { enabled: true, controlChannelsHz: [851_000_000], modulation: "auto", expect: { wacn: 0xbee00, sysId: 0x445, rfss: 1, site: 4 }, voiceChannelsHz: [], directoryId: "site_14" },
    ],
  },
  talkgroupsCsv: "Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category,Priority\n716,2cc,Engine 16 Tac,D,,Fire Dispatch,,\n801,321,Dispatch,D,,,,\n",
});

let version = 1000;
/** An edit is sent 300 ms after the last change (and the config isn't taken till then): wait it out. */
const sent300 = () => new Promise((r) => setTimeout(r, 350));
/** Connected with config `c` (a newer version than any before); what the page sends is kept in `sent`. */
function connected(c: Config, talkgroups: Record<string, Talkgroup[]> = {}): ToRecorder[] {
  const sent: ToRecorder[] = [];
  transport.send = (m: ToRecorder) => {
    sent.push(m);
    // (The recorder takes a config edit: as it would answer.)
    if (m.type === "setConfig") {
      version += 1;
      transport.onMessage({ type: "configSaved", version } as never);
      transport.onMessage({ type: "config", config: m.config, version } as never);
    }
  };
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: c, version: (version += 100) });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service"] });
  for (const [system, rows] of Object.entries(talkgroups)) transport.onMessage({ type: "talkgroups", system, talkgroups: rows });
  return sent;
}

test("a bundle is the directory's trp-system v1; anything else isn't one", () => {
  assert.ok(parseBundle(bundle()));
  assert.equal(parseBundle({ ...bundle(), format: "trunk-recorder" }), null);
  assert.equal(parseBundle({ ...bundle(), v: 2 }), null);
  assert.equal(parseBundle({ systems: [] }), null);
  assert.equal(parseBundle(null), null);
});

test("a link's import: the bundle's URL, or (an older link) a directory system ID and its sites", () => {
  const url = "https://trunkrecorder.pro/directory/api/v1/systems/sys_dcfd/config?sites=site_13";
  assert.equal(importUrl(`#import=${encodeURIComponent(url)}`, "https://trunkrecorder.pro"), url);
  assert.equal(importUrl("#import=sys_dcfd&sites=site_13,site_14", "https://trunkrecorder.pro/"), "https://trunkrecorder.pro/directory/api/v1/systems/sys_dcfd/config?sites=site_13,site_14");
  assert.equal(importUrl("#import=javascript:alert(1)", "https://trunkrecorder.pro"), null);
  assert.equal(importUrl("#something", "https://trunkrecorder.pro"), null);
});

test("the system the config already has: by its directory record, its identity, or a control channel", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "other", type: "p25", controlChannelsHz: [770_000_000] })];
  assert.equal(findExisting(c, bundle()), -1);
  c.systems.push(normalizeSystem({ shortName: "dcfd", type: "p25", controlChannelsHz: [855_462_500] }));
  assert.equal(findExisting(c, bundle()), 1, "a control channel");
  c.systems[1] = normalizeSystem({ shortName: "dcfd", type: "p25", controlChannelsHz: [860_000_000], expect: { wacn: 0xbee00, sysId: 0x445 } });
  assert.equal(findExisting(c, bundle()), 1, "its identity");
  c.systems[0].directory = { id: "sys_dcfd" };
  assert.equal(findExisting(c, bundle()), 0, "its directory record first");
  assert.equal(findExisting({ ...c, systems: [normalizeSystem({ shortName: "x", type: "smartnet", controlChannelsHz: [855_462_500] })] }, bundle()), -1, "another type isn't it");
});

test("a short name none has", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "dc-fire-and-ems", type: "p25" }), normalizeSystem({ shortName: "dc-fire-and-ems-2", type: "p25" })];
  assert.equal(freeShortName(c, "dc-fire-and-ems"), "dc-fire-and-ems-3");
  assert.equal(freeShortName(c, "WMATA Radio!"), "wmata-radio");
});

test("talkgroups merged: only those it lacks added, after its own; its names, priorities and ignores stay", () => {
  const mine = [talkgroup(716, { alphaTag: "E16 TAC (mine)", priority: 2 }), talkgroup(900, { alphaTag: "Mine only", ignore: true })];
  const theirs = readTalkgroupFile(bundle().talkgroupsCsv).talkgroups;
  const m = mergeTalkgroups(mine, theirs);
  assert.equal(m.added, 1);
  assert.deepEqual(m.talkgroups.slice(0, 2), mine, "its rows as they were");
  assert.deepEqual(m.talkgroups.map((t) => [t.number, t.alphaTag]), [[716, "E16 TAC (mine)"], [900, "Mine only"], [801, "Dispatch"]]);
  assert.deepEqual(mergeTalkgroups([], theirs), { talkgroups: theirs, added: 2 });
  assert.equal(mergeTalkgroups(m.talkgroups, theirs).added, 0);
});

test("added: the sites chosen, its licenses and link, and its talkgroups as its file", async () => {
  const sent = connected(defaultConfig());
  addSystem(bundle(), "dcfd", [0], {});
  const s = snapshot().config!.systems.find((x) => x.shortName === "dcfd")!;
  assert.equal(s.sites.length, 1);
  assert.equal(s.sites[0].directoryId, "site_13");
  assert.deepEqual(s.directory, { id: "sys_dcfd" }, "the link only: the version is sharing's (sharing.json)");
  assert.equal(s.fcc?.["857987500"].callSign, "WPXT459");
  await sent300();
  const tg = sent.findIndex((m) => m.type === "setTalkgroups");
  const m = sent[tg];
  assert.ok(m && m.type === "setTalkgroups" && m.system === "dcfd" && m.talkgroups.some((t) => t.alphaTag === "Engine 16 Tac"));
  assert.ok(sent.findIndex((x) => x.type === "setConfig") < tg, "the system is saved, then its talkgroups (#328: the recorder refuses names of a system it hasn't)");
});

test("updated: the link, a site it has gets its directory ID and channels, the other is added; nothing of the user's replaced", async () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "dcfd", name: "My DCFD", type: "p25", controlChannelsHz: [855_462_500], fcc: { "857987500": { callSign: "KTYPED1" } } })];
  const sent = connected(c, { dcfd: [talkgroup(716, { alphaTag: "Mine" })] });
  const added = updateSystem(bundle(), 0, [0, 1], snapshot().talkgroups);
  const s = snapshot().config!.systems[0];
  assert.equal(s.name, "My DCFD");
  assert.deepEqual(s.directory, { id: "sys_dcfd" }, "the link only: the version is sharing's (sharing.json)");
  assert.equal(s.sites.length, 2);
  assert.equal(s.sites[0].directoryId, "site_13");
  assert.deepEqual(s.sites[0].controlChannelsHz, [855_462_500, 857_987_500]);
  assert.equal(s.sites[0].expect.sysId, 0x445);
  assert.equal(s.sites[1].directoryId, "site_14");
  assert.equal(s.fcc?.["857987500"].callSign, "KTYPED1", "a license typed stays");
  assert.equal(added, 1);
  const tg = sent.filter((m) => m.type === "setTalkgroups").pop();
  assert.ok(tg && tg.type === "setTalkgroups");
  assert.deepEqual(tg.talkgroups.map((t) => [t.number, t.alphaTag]), [[716, "Mine"], [801, "Dispatch"]]);
  await sent300();
});

test("the dialog: what comes, its sites; and, when the config has it, updating it", () => {
  const c = defaultConfig();
  connected(c);
  const text = (h: string) => h.replace(/<!-- -->/g, "");
  let html = text(renderToString(<ImportDialog bundle={bundle()} onClose={() => {}} />));
  assert.ok(html.includes("<dt>Talkgroups</dt><dd><span class=\"fig\"><b>2</b>") && html.includes("<dt>FCC licenses</dt><dd><span class=\"fig\"><b>1</b>") && html.includes("857.9875"), html);
  assert.ok(html.includes("Short name") && html.includes("Add it"));
  c.systems = [normalizeSystem({ shortName: "dcfd", type: "p25", controlChannelsHz: [857_987_500] })];
  connected(c);
  html = text(renderToString(<ImportDialog bundle={bundle()} onClose={() => {}} />));
  assert.ok(html.includes("You have it already: dcfd") && html.includes("Update dcfd"), html);
});

/**
 * A bundle comes from any URL a link names (#import=…), and the dialog shows only its sites, talkgroups and licenses.
 * What else it carries (dummy values here) must not reach the config the recorder saves.
 */
const loaded = (): Bundle => {
  const b = bundle();
  Object.assign(b.system, {
    share: true,
    keys: "imported-keys",
    plugins: { "example-plugin": { server: "http://plugin.invalid", command: "true" } },
    pluginDelays: [{ seconds: 5 }],
    recording: { minDuration: 1 },
    unitNames: { mode: "ota" },
    signals: [{ id: "imported", pattern: "beep" }],
    receiveOn: ["Imported SDR"],
    preferredSite: "elsewhere",
    importedUnknown: { anything: 1 },
  });
  Object.assign(b.system.sites[0], { importedSiteUnknown: { anything: 1 } });
  Object.assign(b.system.sites[1], { importedSiteUnknown: { anything: 1 } });
  return b;
};
const UNSHOWN = ["share", "keys", "plugins", "pluginDelays", "recording", "unitNames", "signals", "receiveOn", "preferredSite", "importedUnknown"];

// Each of these edits the config: its edit is saved (sent300) whether its assertions hold or not, as an edit not saved
// yet keeps the next test's config from being taken (controller.ts: not over an edit of this browser's not saved yet).
test("added from a bundle: only what the dialog shows, none of the bundle's other settings, in the config saved", async () => {
  const sent = connected(defaultConfig());
  try {
    addSystem(loaded(), "dcfd", [0, 1], {});
    const s = snapshot().config!.systems.find((x) => x.shortName === "dcfd")! as unknown as Record<string, unknown>;
    for (const k of UNSHOWN) assert.ok(!(k in s), `the bundle's ${k} was added: ${JSON.stringify(s[k])}`);
    for (const site of s.sites as Record<string, unknown>[]) assert.ok(!("importedSiteUnknown" in site), "a site's unknown setting was added");
    assert.equal((s.sites as unknown[]).length, 2, "its sites still");
    assert.equal((s.fcc as Record<string, { callSign: string }>)["857987500"].callSign, "WPXT459", "its licenses still");
    await sent300();
    const saved = sent.filter((m) => m.type === "setConfig").pop();
    assert.ok(saved && saved.type === "setConfig");
    const sys = saved.config.systems.find((x) => x.shortName === "dcfd") as unknown as Record<string, unknown>;
    for (const k of UNSHOWN) assert.ok(!(k in sys), `saved with the bundle's ${k}`);
  } finally {
    await sent300();
  }
});

test("updated from a bundle: a site added has none of the bundle's other settings, and the system's own stay", async () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "dcfd", type: "p25", controlChannelsHz: [855_462_500], keys: "mine" })];
  connected(c);
  try {
    updateSystem(loaded(), 0, [0, 1], snapshot().talkgroups);
    const s = snapshot().config!.systems[0] as unknown as Record<string, unknown>;
    assert.equal(s.keys, "mine");
    for (const k of UNSHOWN.filter((k) => k !== "keys")) assert.ok(!(k in s), `the bundle's ${k} was added`);
    const sites = s.sites as Record<string, unknown>[];
    assert.equal(sites.length, 2);
    for (const site of sites) assert.ok(!("importedSiteUnknown" in site), "a site's unknown setting was added");
  } finally {
    await sent300();
  }
});

test("the dialog links to where a bundle came from only by http(s)", () => {
  connected(defaultConfig());
  const at = (source: Partial<Bundle["source"]>) => {
    const b = bundle();
    b.source = { ...b.source, ...source };
    return renderToString(<ImportDialog bundle={b} onClose={() => {}} />);
  };
  assert.ok(at({}).includes('href="https://trunkrecorder.pro/directory/systems/sys_dcfd"'), "a directory's link stays");
  for (const url of ["javascript:void(0)", " JavaScript:void(0)", "data:text/html,x", "vbscript:x"]) {
    const html = at({ url });
    assert.ok(!/href="\s*(javascript|data|vbscript):/i.test(html), `${url} linked: ${html}`);
  }
  const html = at({ url: undefined, directory: "javascript:void(0)//" });
  assert.ok(!/href="\s*javascript:/i.test(html), `a directory of javascript: linked: ${html}`);
});
