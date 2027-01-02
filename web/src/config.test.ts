// Systems with sites (config.ts): the sites recorded, their names, and
// systems set up apart that are one on the air. `npm test`.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { filenameProblem, kindLabel, siteLockFields, systemType, activeSites, airspyGains, defaultConfig, desktopOnly, desktopOnlyWhy, hasBiasT, highestRate, kindDesktopOnly, kindNeedsDriver, networkAddress, numberSource, radioInUse, radiosOf, sourceCaps, onNetwork, detectRadios, pickable, foundRadio, idForm, deviceId, nameDongle, DRIVER_KINDS, importTrunkRecorderConfig, nameProblem, newHydrasdr, newSiteName, newSystem, normalizeSystem, placeSources, radioName, rateFor, rateOk, ratesText, resolvedCenters, roaming, usableHalfWidth, sameOnTheAir, sameSignal, sameSite, siteAddress, siteNameOf, sourceAdvice, sourceIndex, SOURCE_KINDS, sourceFor, sourceKey, startProblem } from "./config.ts";
import type { Config, FoundRadio, SiteIdentity, SiteStatus, Source, SystemStatus } from "./protocol.ts";
import { parseFormat, pieceProblem } from "./filenameFormat.ts";
import { filenameTokens, numberSystems, siteAgrees } from "./rules.ts";
import { dongle, radio } from "./testRadios.ts";
import { RADIO_NAMING } from "./radioNaming.gen.ts";

test("normalizeSystem: an older config's system gets its site; a system with sites keeps them", () => {
  const old = normalizeSystem({ shortName: "a", type: "dmr", controlChannelsHz: [452175000], colorCode: 3, modulation: "qpsk", enabled: false, future: 1 } as never);
  assert.equal(old.sites.length, 1);
  assert.deepEqual([old.sites[0].controlChannelsHz, old.sites[0].colorCode, old.sites[0].modulation, old.sites[0].enabled], [[452175000], 3, "qpsk", false]);
  assert.equal((old as unknown as Record<string, unknown>).future, 1, "a key this version doesn't know is kept");
  assert.ok(!("controlChannelsHz" in old), "the site's fields are the site's");
  const now = normalizeSystem({ shortName: "b", sites: [{ controlChannelsHz: [1] }, { name: "b2", controlChannelsHz: [2], enabled: false }] });
  assert.deepEqual(now.sites.map((x) => [x.name, x.enabled, x.modulation]), [[undefined, true, "auto"], ["b2", false, "auto"]]);
});

test("activeSites: the recorder's order; site names unique in a system; new sites named so", () => {
  const c = defaultConfig();
  const a = newSystem(c, { shortName: "a", controlChannelsHz: [1] });
  a.sites.push({ ...a.sites[0], name: "a-south" }, { ...a.sites[0], name: "off", enabled: false });
  c.systems.push(a, newSystem(c, { shortName: "b", controlChannelsHz: [2] }), newSystem(c, { shortName: "c" }));
  assert.deepEqual(activeSites(c).map(({ sys, site }) => `${sys.shortName}/${siteNameOf(sys, site)}`), ["a/a", "a/a-south", "b/b"]);
  assert.equal(newSiteName(c, a), "a-4");
  assert.equal(newSiteName(c, a, { rfss: 1, site: 3 }), "a-1-3");
  assert.equal(newSiteName({ ...c, systems: [...c.systems, newSystem(c, { shortName: "a-4" })] }, a), "a-4-2", "nor another system's short name: Start refuses it");
  assert.equal(nameProblem(c), null);
  a.sites[1].name = "a";
  assert.match(nameProblem(c) ?? "", /Two sites of a are named "a"/);
});

test("a neighbouring site: by the fields its protocol states, and how a radio roams to it", () => {
  const p25 = { wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 };
  assert.equal(siteAddress(p25, "p25"), "WACN BEE00 · SysID 954 · RFSS 1 · Site 1");
  const here = { nac: 0x1f1, wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 2 };
  assert.equal(roaming(here, p25), "inter-system");
  assert.equal(roaming(here, { ...p25, wacn: 1 }), "inter-WACN");
  assert.equal(roaming(here, { ...p25, sysId: 0x1a2 }), "intra-system");
  assert.ok(sameSite(here, { wacn: 0xbee00, sysId: 0x1a2, rfss: 1, site: 2 }) && !sameSite(here, { wacn: 1, sysId: 0x1a2, rfss: 1, site: 2 }));
  const nxdn = { sysId: 0x1a, site: 5 };
  assert.equal(siteAddress(nxdn, "nxdn"), "SysID 1A · Site 5");
  assert.equal(roaming({ sysId: 0x1a, site: 4 }, nxdn), "intra-system");
  const tetra = { mcc: 310, network: 42, site: 402 };
  assert.equal(siteAddress(tetra, "tetra"), "MCC 310 · Network 42 · Site 402");
  const cell = { mcc: 310, network: 42, colorCode: 17, site: 401 };
  assert.equal(roaming(cell, tetra), "intra-system");
  assert.equal(roaming(cell, { ...tetra, network: 7 }), "inter-system");
  assert.equal(roaming(cell, { ...tetra, mcc: 234 }), "inter-system", "the same MNC in another country is another network");
  assert.ok(sameSite({ ...cell, site: 402 }, tetra) && !sameSite(cell, tetra) && !sameSite({ ...cell, network: 7, site: 402 }, tetra) && !sameSite({ ...cell, mcc: 234, site: 402 }, tetra));
});

test("one site: what both state agrees, and its system is known", () => {
  const id = { nac: 0x443, wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 };
  for (const k of ["nac", "wacn", "sysId", "rfss", "site"] as const) {
    assert.ok(!sameSite(id, { ...id, [k]: 2 }) && !siteAgrees(id, { ...id, [k]: 2 }), `another ${k}`);
    const { [k]: _, ...without } = id;
    assert.equal(sameSite(id, without), k !== "sysId" && k !== "site", `no ${k}`);
    assert.equal(siteAgrees(id, without), k !== "site", `no ${k}`);
  }
});

test("no other copy of how near one signal is", () => {
  const dir = new URL(".", import.meta.url);
  const files = readdirSync(dir, { recursive: true, encoding: "utf8" }).filter((f) => /\.tsx?$/.test(f) && !/\.gen\.ts$|test/i.test(f) && !f.includes("pkg"));
  const bare = files.filter((f) => /[<>]=? ?6_?000\b/.test(readFileSync(new URL(f, dir), "utf8")));
  assert.deepEqual(bare, []);
  assert.ok(sameSignal(1e6, 1e6 + 5_999) && !sameSignal(1e6, 1e6 + 6_000));
});

test("sameOnTheAir: systems set up apart whose sites announce one system", () => {
  const c: Config = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "dcfd" }), newSystem(c, { shortName: "dcfd2" }), newSystem(c, { shortName: "other", expect: { wacn: 0xbee00, sysId: 0x9 } }), newSystem(c, { shortName: "cm", type: "dmr" }));
  const id = (x: Partial<SiteIdentity>): SiteIdentity => ({ nac: null, wacn: null, sysId: null, rfss: null, site: null, ...x });
  const site = (name: string, identity: Partial<SiteIdentity>): SiteStatus =>
    ({ index: 0, siteId: 0, key: "", name, nowS: 0, controlChannelHz: null, source: null, identity: id(identity), good: 0, bad: 0, modulation: null, activeCalls: 0, recording: 0, callsConcluded: 0, mismatch: null, adjacent: [] });
  const sys = (shortName: string, sites: SiteStatus[]): SystemStatus => ({ index: 0, id: 0, key: "", shortName, activeCalls: 0, recording: 0, conventionalOpen: 0, callsConcluded: 0, sites });
  assert.deepEqual(sameOnTheAir(c, []), []);
  const live = [sys("dcfd", [site("dcfd", { wacn: 0xbee00, sysId: 0x1a2, site: 1 })]), sys("dcfd2", [site("dcfd2", { wacn: 0xbee00, sysId: 0x1a2, site: 2 })])];
  assert.deepEqual(sameOnTheAir(c, live).map(([a, b]) => [a.shortName, b.shortName]), [["dcfd", "dcfd2"]]);
});

test("numberSystems: ids as the recorder gives them, never one used before", () => {
  const c = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "a" }), { ...newSystem(c, { shortName: "b" }), id: 4 }, { ...newSystem(c, { shortName: "c" }), id: 4 });
  c.nextSystemId = 7;
  numberSystems(c);
  const ids = c.systems.map((x) => x.id!);
  assert.equal(ids[1], 4, "one it has stays");
  assert.ok(new Set(ids).size === 3 && ids.every((x) => x === 4 || x >= 7), ids.join());
  assert.ok(c.nextSystemId > Math.max(...ids));
});

test("importTrunkRecorderConfig: multiSite systems of one multiSiteSystemName are one system, a site each", () => {
  const tr = {
    sources: [{ center: 851e6, rate: 2.4e6, driver: "osmosdr", device: "rtl=0" }],
    systems: [
      { shortName: "north", type: "p25", control_channels: [851012500], multiSite: true, multiSiteSystemName: "county", talkgroupsFile: "tg.csv" },
      { shortName: "south", type: "p25", control_channels: [851512500], multiSite: true, multiSiteSystemName: "county", talkgroupsFile: "tg.csv", siteId: "2" },
      { shortName: "city", type: "p25", control_channels: [852012500] },
    ],
  };
  const { config, todo, talkgroups } = importTrunkRecorderConfig(JSON.stringify(tr), defaultConfig(), { "tg.csv": "Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category\n100,64,Fire,D,Fire,,\n" });
  assert.deepEqual(config.systems.map((s) => [s.shortName, s.sites.map((x) => siteNameOf(s, x))]), [["county", ["north", "south"]], ["city", ["city"]]]);
  assert.deepEqual(talkgroups.county.map((t) => [t.number, t.alphaTag]), [[100, "Fire"]], "its talkgroups, apart from the config");
  assert.ok(!JSON.stringify(config).includes("Fire"));
  assert.ok(todo.some((t) => t.kind === "siteLock" && t.system === "county" && t.site === 1), JSON.stringify(todo));
});

test("importTrunkRecorderConfig: talkgroup allow / deny lists come with the plugins' talkgroup menu set", () => {
  const tr = {
    sources: [{ center: 851e6, rate: 2.4e6, driver: "osmosdr", device: "rtl=0" }],
    systems: [
      { shortName: "a", type: "p25", control_channels: [851012500], broadcastifyApiKey: "k", broadcastifySystemId: 4, broadcastifyWhitelist: ["10*", 205], broadcastifyDeny: [109] },
      { shortName: "b", type: "p25", control_channels: [852012500] },
    ],
    plugins: [{ name: "rdioscanner", library: "librdioscanner_uploader.so", server: "http://rdio", systems: [{ shortName: "b", apiKey: "r", systemId: 2, talkgroupDeny: ["300-399"] }] }],
  };
  const { plugins } = importTrunkRecorderConfig(JSON.stringify(tr), defaultConfig());
  const sys = (id: string, s: string) => plugins.find((p) => p.id === id)?.systems[s];
  assert.deepEqual(sys("broadcastify", "a"), { apiKey: "k", systemId: 4, talkgroupMode: "only", talkgroupAllow: ["10*", "205"], talkgroupDeny: ["109"] });
  assert.deepEqual(sys("rdioscanner", "b"), { systemId: 2, talkgroupMode: "allBut", talkgroupDeny: ["300-399"] });
});

/** What a Trunk Recorder config with these `plugins` blocks (over systems a, b and c) brings, copy by copy. */
function rdioImport(blocks: object[]) {
  const tr = {
    sources: [{ center: 851e6, rate: 2.4e6, driver: "osmosdr", device: "rtl=0" }],
    systems: ["a", "b", "c"].map((shortName, i) => ({ shortName, type: "p25", control_channels: [851012500 + i * 1e6] })),
    plugins: blocks,
  };
  return importTrunkRecorderConfig(JSON.stringify(tr), defaultConfig()).plugins.map((p) => ({ id: p.id, copyName: p.copyName, config: p.config, systems: p.systems }));
}
const rdio = (server: string, systems: object[]) => ({ name: "rdioscanner", library: "librdioscanner_uploader.so", server, systems });

test("importTrunkRecorderConfig: Rdio Scanner's API key is its copy's", () => {
  assert.deepEqual(rdioImport([rdio("https://rdio.example.com", [{ shortName: "a", apiKey: "k", systemId: 1 }, { shortName: "b", apiKey: "k", systemId: 2 }])]), [
    { id: "rdioscanner", copyName: undefined, config: { server: "https://rdio.example.com", apiKey: "k" }, systems: { a: { systemId: 1 }, b: { systemId: 2 } } },
  ]);
});

test("importTrunkRecorderConfig: systems with another Rdio Scanner key are a copy of their own, named for the server", () => {
  const got = rdioImport([rdio("https://rdio.example.com", [{ shortName: "a", apiKey: "k1", systemId: 1 }, { shortName: "b", apiKey: "k2", systemId: 2 }, { shortName: "c", apiKey: "k1", systemId: 3 }])]);
  assert.deepEqual(got, [
    { id: "rdioscanner", copyName: "rdio.example.com", config: { server: "https://rdio.example.com", apiKey: "k1" }, systems: { a: { systemId: 1 }, c: { systemId: 3 } } },
    { id: "rdioscanner", copyName: "rdio.example.com 2", config: { server: "https://rdio.example.com", apiKey: "k2" }, systems: { b: { systemId: 2 } } },
  ]);
});

test("importTrunkRecorderConfig: each Rdio Scanner block is a copy", () => {
  const got = rdioImport([rdio("https://one.example.com", [{ shortName: "a", apiKey: "k", systemId: 1 }]), rdio("https://two.example.com", [{ shortName: "b", apiKey: "j", systemId: 9 }])]);
  assert.deepEqual(
    got.map((p) => [p.copyName, p.config.server, p.config.apiKey, Object.keys(p.systems)]),
    [
      ["one.example.com", "https://one.example.com", "k", ["a"]],
      ["two.example.com", "https://two.example.com", "j", ["b"]],
    ],
  );
});

test("startProblem and resolvedCenters are the recorder's own (rules.ts)", () => {
  const c = defaultConfig();
  assert.match(startProblem(c) ?? "", /Add a system with a control channel, or a conventional channel/);
  c.sources[0].centerHz = 0;
  c.systems.push(newSystem(c, { shortName: "a", controlChannelsHz: [851_012_500] }));
  const centers = resolvedCenters(c);
  assert.ok(centers[0] && Math.abs(centers[0] - 851_012_500) < 1_000_000, `placed over the control channel: ${centers}`);
  assert.equal(startProblem(c), null);
  // A rule only the recorder had before: the RTL-SDR's USB transfer size.
  (c.sources[0] as { bufLen?: number }).bufLen = 1000;
  assert.match(startProblem(c) ?? "", /multiple of 512/);
});

test("the first-run guide places radios with the recorder's planner: the busiest channels, a capture file left alone", () => {
  const rtl = { rateHz: 2_400_000 };
  const voice = [
    { hz: 854_000_000, weight: 50 },
    { hz: 854_500_000, weight: 40 },
  ];
  const [first, second, file] = placeSources([{ ...rtl, fixedHz: 851_400_000 }, rtl, { ...rtl, fixedHz: 860_000_000 }], { groups: [{ channels: voice, need: [851_000_000] }] });
  assert.equal(first, 851_400_000);
  assert.ok(second !== null && voice.every((v) => Math.abs(v.hz - second) <= usableHalfWidth(rtl.rateHz) && Math.abs(v.hz - second) >= 25_000), String(second));
  assert.equal(file, 860_000_000);
});

test("SOURCE_KINDS: each kind's new source is that kind, and names its device where it has one", () => {
  for (const [type, k] of Object.entries(SOURCE_KINDS) as [keyof typeof SOURCE_KINDS, (typeof SOURCE_KINDS)[keyof typeof SOURCE_KINDS]][]) {
    assert.equal(k.fresh().type, type);
    if (k.device) assert.equal(deviceId(sourceFor(type, "x1")), "x1", type);
  }
  assert.deepEqual(DRIVER_KINDS, ["usrp", "airspy", "hydrasdr", "bladerf", "hackrf", "soapy"]);
  assert.equal(sourceKey(sourceFor("bladerf", "f12ce103")), "bladerf:f12ce103");
});


test("rtl_tcp and SpyServer: radios on the network, found by their address, in the desktop app only", () => {
  // An RTL-SDR on the network is an RTL-SDR with an address: the same kind, gain and bias-T as on USB.
  const dongle = SOURCE_KINDS.rtlsdr.fresh();
  const net = { ...dongle, address: " Pi.local " } as Config["sources"][number];
  assert.deepEqual(SOURCE_KINDS.spyserver.fresh(), { type: "spyserver", address: "", centerHz: 0, rateHz: 2_500_000, iqFormat: "cu8", gain: 14, ppm: 0 });
  assert.equal(SOURCE_KINDS.spyserver.driver, undefined, "nothing to install");
  assert.ok(SOURCE_KINDS.spyserver.network && !kindNeedsDriver("spyserver") && kindDesktopOnly("spyserver"), "a radio on the network, not a driver's");
  assert.deepEqual([networkAddress(net), networkAddress(dongle), networkAddress(SOURCE_KINDS.spyserver.fresh())], ["Pi.local", undefined, ""]);
  assert.ok(onNetwork(net) && !onNetwork(dongle) && onNetwork(SOURCE_KINDS.spyserver.fresh()) && !onNetwork(SOURCE_KINDS.hackrf.fresh()));
  assert.ok(desktopOnly(net) && !desktopOnly(dongle), "the browser opens a dongle on USB, not one on the network");
  assert.equal(desktopOnlyWhy(net), "An RTL-SDR on the network needs the desktop app.");
  assert.equal(desktopOnlyWhy(SOURCE_KINDS.spyserver.fresh()), "SpyServer needs the desktop app.");
  assert.equal(deviceId(sourceFor("spyserver", "10.0.0.5:5555")), "10.0.0.5:5555");
  assert.deepEqual([sourceKey(net), sourceKey(dongle)], ["rtlsdr:Pi.local", "rtlsdr:"], "by its address, not a serial");
  // What a radio on the network said is in the recorder's list of radios (`network`), by its address as given.
  const sp = { ...SOURCE_KINDS.spyserver.fresh(), address: " pi:5555 " } as Config["sources"][number];
  assert.equal(foundRadio([], sp), undefined, "not listed yet");
  const radios: FoundRadio[] = [
    { kind: "spyserver", by: "address", id: "pi:5555", label: "Airspy R2 / Mini at pi:5555", caps: { model: "Airspy R2 / Mini", rates: [2_500_000, 1_250_000], gains: [0, 1, 2] } },
    { kind: "spyserver", by: "address", id: "gone:5555", label: "gone:5555", error: "can't connect" },
    { kind: "rtlsdr", by: "address", id: "Pi.local", label: "R820T at Pi.local", caps: { model: "R820T", rates: [2_400_000] } },
  ];
  assert.deepEqual(sourceCaps(radios, sp)?.rates, [2_500_000, 1_250_000]);
  assert.equal(sourceCaps(radios, net)?.model, "R820T", "an RTL-SDR on the network, by its address");
  assert.equal(foundRadio(radios, { ...net, type: "rtlsdr", address: "" } as Config["sources"][number]), undefined, "one on USB isn't a network radio");
  assert.deepEqual(radiosOf(radios, "rtlsdr"), [], "nor is a network radio one of its driver's");
  assert.equal(foundRadio(radios, { ...sp, address: "gone:5555" } as Config["sources"][number])?.error, "can't connect");
  assert.equal(highestRate(sourceCaps(radios, sp)), 2_500_000, "the rate a source starts at once its server has said");
  assert.equal(highestRate({ rates: [1_250_000, 10_000_000, 2_500_000] }), 10_000_000);
  assert.equal(highestRate(undefined), undefined);
  assert.equal(ratesText(sourceCaps(radios, sp)), "2.5 or 1.25");
  assert.equal(ratesText({ rates: [2_048_000, 625_000, 312_500] }), "2.048 or 0.625 or 0.313", "to the kHz, the zeros that mean nothing left off");
  assert.ok(hasBiasT(net) && hasBiasT(dongle) && !hasBiasT(SOURCE_KINDS.spyserver.fresh()), "a dongle's bias-T, on USB or the network; not a server's");
});

test("a new HackRF source: the driver's gain defaults, a native kind with a device list", () => {
  const h = SOURCE_KINDS.hackrf.fresh();
  assert.deepEqual(h, { type: "hackrf", serial: "", centerHz: 0, rateHz: 8_000_000, lnaDb: 16, vgaDb: 20, amp: false, biasTee: false, ppm: 0 });
  assert.equal(SOURCE_KINDS.hackrf.label, "HackRF");
  assert.equal(SOURCE_KINDS.hackrf.driver, undefined, "nothing to install");
  assert.equal(sourceKey(sourceFor("hackrf", "0000a1")), "hackrf:0000a1");
  const radios = [radio("hackrf", "0000a1", { label: "HackRF One · SN 0000a1" })];
  assert.equal(foundRadio(radios, h)?.id, "0000a1", "the first, when none is named");
  assert.equal(detectRadios(radios, null)[0].kind, "hackrf");
});

test("Setup matches a source to the radio it names as the recorder picks it, for every naming case the recorder has (radioNaming.gen.ts)", () => {
  for (const c of RADIO_NAMING) {
    const kind = c.kind as Source["type"];
    const found = c.found.map((id) => radio(kind, id));
    const src = { ...SOURCE_KINDS[kind].fresh(), serial: c.named } as Source;
    const at = foundRadio(found, src);
    assert.equal(at ? found.indexOf(at) : null, c.takes, `${c.kind} ${JSON.stringify(c.named)} (${c.why})`);
  }
  assert.deepEqual([idForm("airspy", "0x0000"), idForm("airspy", ""), idForm("rtlsdr", "0x12")], ["0", "", "0x12"]);
});

test("a HydraSDR: found by its driver, started at a rate it runs at, its gain as an Airspy's; imported from gr-osmosdr's hydrasdr", () => {
  const rfone = radio("hydrasdr", "1A2B3C4D5E6F7081", { label: "HydraSDR RFOne · SN 1A2B3C4D5E6F7081", caps: { model: "RFOne", rates: [10_000_000, 5_000_000, 2_500_000] } });
  const [found] = detectRadios([rfone], null);
  assert.equal(found.kind, "hydrasdr");
  assert.equal(found.key, "hydrasdr:1A2B3C4D5E6F7081");
  assert.deepEqual(found.source, { ...newHydrasdr(), serial: "1A2B3C4D5E6F7081" });
  assert.equal(radioName("hydrasdr", rfone.caps), "HydraSDR RFOne");
  const tr = JSON.stringify({ sources: [{ center: 857e6, rate: 2.5e6, device: "hydrasdr=0,bias=1", lnaGain: 12, mixGain: 8, ifGain: 9 }], systems: [] });
  const s = importTrunkRecorderConfig(tr, defaultConfig()).config.sources.find((x) => x.type === "hydrasdr");
  assert.ok(s && airspyGains(s));
  assert.deepEqual([s.rateHz, s.gainMode, s.lnaStep, s.mixerStep, s.vgaStep, s.biasTee, s.type === "hydrasdr" && s.rfPort], [2_500_000, "manual", 12, 8, 9, true, 0]);
});

test("importing a bladeRF already set up keeps one source", () => {
  const tr = JSON.stringify({ sources: [{ center: 857e6, rate: 8e6, gain: 40, device: "bladerf=f12ce103" }], systems: [] });
  const once = importTrunkRecorderConfig(tr, defaultConfig()).config;
  const twice = importTrunkRecorderConfig(tr, once, {}, true).config;
  assert.equal(twice.sources.filter((x) => x.type === "bladerf").length, 1);
});

test("foundRadio: what the picked radio runs at, once its driver has asked it; a new source starts at one of them", () => {
  const r2f = radio("airspy", "735863DC2F650AE3", { caps: { model: "R2", rates: [10_000_000, 2_500_000] } });
  const minif = radio("airspy", "B", { caps: { model: "Mini", rates: [6_000_000, 3_000_000] } });
  const busyf = radio("airspy", "C", { taken: { at: 1_700_000_000, why: "busy" } });
  const bladef = radio("bladerf", "f12ce1037830a1b27f3ceeba1f521413", { caps: { model: "bladeRF 2.0", rateRange: [520_834, 61_440_000] } });
  const [r2, mini, busy, blade] = [r2f.caps, minif.caps, busyf.caps, bladef.caps];
  const radios = [r2f, minif, busyf, bladef];
  const airspy = (serial: string) => ({ ...(SOURCE_KINDS.airspy.fresh() as Extract<Source, { type: "airspy" }>), serial });
  assert.equal(foundRadio(radios, airspy(r2f.id)), r2f);
  assert.equal(foundRadio(radios, airspy("")), r2f, "the first found");
  assert.equal(foundRadio(radios, airspy("Z")), undefined, "one not connected");
  assert.equal(foundRadio([], airspy(r2f.id)), undefined);
  assert.equal(foundRadio(radios, { ...(SOURCE_KINDS.bladerf.fresh() as Extract<Source, { type: "bladerf" }>), serial: "F12CE103" }), bladef, "a bladeRF by the start of its serial");
  assert.equal(foundRadio(radios, SOURCE_KINDS.rtlsdr.fresh()), undefined, "no driver's");

  assert.ok(!rateOk(6_000_000, r2) && rateOk(2_500_000, r2) && rateOk(6_000_000, busy), "unknown: fine");
  assert.equal(rateFor(6_000_000, r2), 10_000_000, "a rate it can't do: its first");
  assert.equal(rateFor(2_500_000, r2), 2_500_000, "one it can: kept");
  assert.equal(rateFor(6_000_000, busy), 6_000_000, "unknown: kept");
  assert.equal(rateFor(80_000_000, blade), 61_440_000, "past a range: its end");
  assert.equal(ratesText(r2), "10 or 2.5");
  assert.equal(ratesText(blade), "0.521–61.44");
  assert.equal(ratesText(busy), null);
  assert.equal(radioName("airspy", r2), "Airspy R2");
  assert.equal(radioName("bladerf", blade), "bladeRF 2.0");
  assert.equal(radioName("airspy", busy), "Airspy");

  assert.equal(sourceFor("airspy", r2f.id, r2).rateHz, 10_000_000);
  assert.equal(sourceFor("airspy", minif.id, mini).rateHz, 6_000_000);
  assert.equal(sourceFor("airspy", "C", busy).rateHz, 6_000_000, "not asked: the default");
  assert.equal(sourceFor("bladerf", bladef.id, blade).rateHz, 10_000_000, "in its range: the default");

  // An oversampling bladeRF 2.0 runs at its oversampling range.
  const blade2 = { ...bladef, caps: { ...blade, oversampleRange: [6_250_000, 122_880_000] as [number, number] } };
  const bladeSource = (oversample: boolean) => ({ ...(SOURCE_KINDS.bladerf.fresh() as Extract<Source, { type: "bladerf" }>), oversample });
  const over = sourceCaps([blade2], bladeSource(true));
  assert.deepEqual(over?.rateRange, [6_250_000, 122_880_000]);
  assert.ok(rateOk(122_880_000, over) && !rateOk(2_400_000, over));
  assert.equal(ratesText(over), "6.25–122.88");
  assert.deepEqual(sourceCaps([blade2], bladeSource(false))?.rateRange, [520_834, 61_440_000]);
  assert.equal(sourceCaps(radios, bladeSource(true)), blade, "not asked yet: as found");
});

test("importing a bladeRF's oversampling and sample format from its osmosdr device string", () => {
  const imported = (device: string) => importTrunkRecorderConfig(JSON.stringify({ sources: [{ center: 857e6, rate: 122.88e6, gain: 40, device }], systems: [] }), defaultConfig()).config.sources.find((x) => x.type === "bladerf");
  const over = imported("bladerf=0,feature=oversample,sample_format=16bit_packed,bandwidth=56e6");
  assert.ok(over?.type === "bladerf");
  assert.deepEqual([over.oversample, over.wireFormat, over.bandwidthHz], [true, "sc12", 0]);
  const eight = imported("bladerf=0,sample_format=8bit");
  assert.ok(eight?.type === "bladerf");
  assert.deepEqual([eight.oversample, eight.wireFormat], [undefined, "sc8"]);
  const plain = imported("bladerf=0");
  assert.ok(plain?.type === "bladerf");
  assert.deepEqual([plain.oversample, plain.wireFormat], [undefined, undefined]);
});

test("advice for the sources (the recorder's Config::advice): a typed-in centre that misses the site's voice channels moves, and can go back to auto", () => {
  const c = defaultConfig();
  c.sources = [{ type: "rtlsdr", serial: "", centerHz: 849_500_000, rateHz: 2_400_000, gainDb: 25, agc: false, biasTee: false, ppm: 0, bufLen: 0, buffers: 0 }];
  c.systems.push(newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_012_500] }));
  c.systems[0].sites[0].voiceChannelsHz = [851_512_500, 852_012_500];
  const a = sourceAdvice(c, [undefined]);
  assert.ok(a, "advice");
  assert.ok(a.sources[0].changed && a.sources[0].auto && a.after.reached > a.before.reached, JSON.stringify(a));
  c.sources[0].centerHz = a.sources[0].centerHz!;
  c.sources[0].rateHz = a.sources[0].rateHz;
  assert.equal(sourceAdvice(c, [undefined]), null, "taken: nothing more to say");
});

test("each kind of system is as the recorder's table says: named, and locked by its fields", () => {
  assert.deepEqual([kindLabel("edacs"), kindLabel("smartnet"), kindLabel(undefined)], ["EDACS", "SmartNet", "P25"]);
  assert.deepEqual([systemType("edacs"), systemType("nope"), systemType(3)], ["edacs", "p25", "p25"]);
  assert.deepEqual(siteLockFields({ type: "p25" }), ["nac", "wacn", "sysId", "rfss", "site"]);
  assert.deepEqual([siteLockFields({ type: "nxdn" }), siteLockFields({ type: "nxdn", nxdnType: "typeD" })], [["sysId", "site"], []]);
  // DMR Tier III's network and site, LTR-Net's and Passport's site (the colour code is a field of its own).
  assert.deepEqual([siteLockFields({ type: "dmr" }), siteLockFields({ type: "ltr" }), siteLockFields({ type: "edacs" })], [["network", "site"], ["site"], ["site"]]);
});

test("importing a Trunk Recorder source on rtl_tcp: an RTL-SDR with its server's address, bias-T as gr-osmosdr says", () => {
  const tr = JSON.stringify({ sources: [{ center: 851e6, rate: 2.4e6, gain: 30, device: "rtl_tcp=pi.local:1234,bias=1" }, { center: 853e6, rate: 2.4e6, device: "rtl=00000002" }], systems: [] });
  const [net, usb] = importTrunkRecorderConfig(tr, defaultConfig()).config.sources;
  assert.ok(net.type === "rtlsdr" && usb.type === "rtlsdr");
  assert.deepEqual([net.address, net.serial, net.biasTee, onNetwork(net)], ["pi.local:1234", "", true, true]);
  assert.deepEqual([usb.address, usb.serial, usb.biasTee, onNetwork(usb)], [undefined, "00000002", false, false]);
});

test("an RTL-SDR by its index: Setup's pick writes it, the dongle it opens is found by it, and Trunk Recorder's rtl=N comes over as it", () => {
  const c = defaultConfig();
  const x = c.sources[0];
  const devices = [dongle("", "a"), dongle("", "b")];
  const opens = (c: Config, i: number) => {
    const own = pickable(c, i, devices).own;
    return own ? devices.indexOf(own) : undefined;
  };
  nameDongle(x, devices[1], { at: 1 });
  assert.ok(x.type === "rtlsdr" && x.deviceIndex === 1 && x.serial === "" && deviceId(x) === "#1");
  assert.equal(opens(c, 0), 1);
  nameDongle(x, dongle("00000007", "c"));
  assert.ok(x.type === "rtlsdr" && !("deviceIndex" in x) && deviceId(x) === "00000007");
  assert.equal(pickable(c, 0, devices).own, undefined, "not plugged in");
  nameDongle(x);
  assert.equal(opens(c, 0), 0, "First available: the first no other source names");
  const tr = JSON.stringify({ sources: [{ center: 851e6, rate: 2.4e6, device: "rtl=1" }, { center: 853e6, rate: 2.4e6, device: "rtl=00000002" }, { center: 855e6, rate: 2.4e6, device: "rtl=0" }], systems: [] });
  const [one, sn, zero] = importTrunkRecorderConfig(tr, defaultConfig()).config.sources;
  assert.deepEqual([one, sn, zero].map((s) => s.type === "rtlsdr" && [s.serial, s.deviceIndex]), [["", 1], ["00000002", undefined], ["", 0]]);
});

test("found radios as a source picks them, every kind alike (Config::radio_picks): by its driver's list, twins kept and marked, not dropped", () => {
  const c = defaultConfig();
  c.sources = [{ ...SOURCE_KINDS.rtlsdr.fresh(), serial: "00000001" } as Config["sources"][number], SOURCE_KINDS.rtlsdr.fresh()];
  const devices = [dongle("00000001"), dongle(""), dongle(""), radio("hackrf", "0000a1"), radio("hackrf", "0000A1")];
  assert.equal(detectRadios(devices, null).length, 5, "two dongles with no serial: both listed");
  const p = pickable(c, 1, devices);
  assert.deepEqual(p.of("rtlsdr").map((x) => x.unpickable), [{ why: "source", index: 0, title: "Source 1" }, undefined, undefined]);
  assert.deepEqual(p.of("rtlsdr").map((x) => x.at), [undefined, 1, 2], "dongles with no serial: picked by their index");
  // Found, as a source each: those by their index.
  const found = detectRadios(devices, null, p).filter((x) => x.kind === "rtlsdr");
  assert.deepEqual(found.map((x) => [x.key, deviceId(x.source)]), [["rtlsdr:00000001", "00000001"], ["rtlsdr:#1", "#1"], ["rtlsdr:#2", "#2"]]);
  assert.ok(found[1].source.type === "rtlsdr" && found[1].source.deviceIndex === 1 && found[1].source.serial === "");
  assert.deepEqual(p.of("hackrf").map((x) => x.unpickable?.why), ["sameSerial", "sameSerial"], "a hex serial in any case is one serial");
  assert.equal(p.freeSerial, "00000002");
  // Source 1's picks: Source 2, on First available, takes the first dongle Source 1 doesn't name (Config::takes).
  assert.deepEqual(pickable(c, 0, devices).of("rtlsdr").map((x) => x.first?.title), [undefined, "Source 2", undefined]);
  assert.deepEqual(pickable(c, 0, [dongle("")]).of("rtlsdr"), [{ at: 0, first: { index: 1, title: "Source 2" } }], "a lone dongle with no serial: by its index, as \"\" would be the first found");
});

test("a source added in Setup is numbered as the recorder numbers one; a removed one's number isn't given again; a running source is found by its id", () => {
  const c = defaultConfig();
  assert.deepEqual([c.sources[0].id, c.nextSourceId], [1, 2], "numbered as read");
  const a = SOURCE_KINDS.rtlsdr.fresh();
  c.sources.push(a);
  numberSource(c, a);
  assert.deepEqual([a.id, c.nextSourceId], [2, 3]);
  c.sources.splice(1, 1);
  const b = SOURCE_KINDS.rtlsdr.fresh();
  c.sources.push(b);
  numberSource(c, b);
  assert.equal(b.id, 3, "past the removed 2");
  assert.deepEqual([sourceIndex(c, 3), sourceIndex(c, 2), sourceIndex(c, 1)], [1, -1, 0]);
});

test("what a kind of source is comes from the recorder's table (SourceKind::info): its rates, ports, steady rate and what is a radio", () => {
  assert.deepEqual(SOURCE_KINDS.rtlsdr.rates.slice(0, 2), [2_400_000, 2_048_000], "the usual first");
  assert.deepEqual([SOURCE_KINDS.rtlsdr.steadyMax, SOURCE_KINDS.airspy.steadyMax], [2_400_000, undefined]);
  assert.deepEqual([SOURCE_KINDS.rtlsdr.port, SOURCE_KINDS.spyserver.port, SOURCE_KINDS.usrp.port], [1234, 5555, undefined]);
  assert.deepEqual((Object.keys(SOURCE_KINDS) as Source["type"][]).filter((k) => !SOURCE_KINDS[k].radio), ["file", "stream"]);
  assert.deepEqual(DRIVER_KINDS, ["usrp", "airspy", "hydrasdr", "bladerf", "hackrf", "soapy"], "the kinds a driver opens");
  assert.ok(DRIVER_KINDS.filter((k) => SOURCE_KINDS[k].library).every((k) => SOURCE_KINDS[k].driver), "a library says how to install it");
  assert.equal(SOURCE_KINDS.stream.fresh().rateHz, SOURCE_KINDS.stream.rates[0], "a stream's rate is its audio's");
});

test("a filename format is judged by the recorder's rules, as strict in Setup as at Start", () => {
  assert.equal(filenameProblem("{short_name}/{time:%Y}/{talkgroup} {freq}"), null);
  assert.match(filenameProblem("con/{talkgroup}") ?? "", /Windows reserves/);
  assert.match(filenameProblem("{shortName}") ?? "", /Unknown token \{shortName\}/);
  const { pieces } = parseFormat("a:b/{time:%Q}");
  assert.deepEqual(pieces.map((p) => p.kind), ["text", "sep", "time"]);
  assert.match(pieceProblem(pieces[0]) ?? "", /isn't allowed/);
  assert.match(pieceProblem(pieces[2]) ?? "", /Unknown time code %Q/);
  assert.ok(filenameTokens().includes("talkgroup_alpha_tag") && filenameTokens().includes("voice_mode"));
});

test("each source opens a dongle of its own (Config::takes): on First available, the first no other source names", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.rtlsdr.fresh(), { ...SOURCE_KINDS.rtlsdr.fresh(), serial: "00000001" } as Config["sources"][number], SOURCE_KINDS.rtlsdr.fresh()];
  const devices = [dongle("00000001", "a"), dongle("", "b")];
  const opens = (i: number) => {
    const own = pickable(c, i, devices).own;
    return own ? devices.indexOf(own) : undefined;
  };
  assert.deepEqual([0, 1, 2].map(opens), [1, 0, undefined], "dongle 0 is Source 2's: Source 1 takes 1, none is left for Source 3");
});

test("a radio in use is said so, never refused: open in a source of this recorder's, or taken by another program as of when the recorder found it so", () => {
  const c = defaultConfig();
  const now = 1_700_000_000;
  assert.equal(radioInUse(c, radio("airspy", "A"), now), null, "found and free: nothing to say");
  assert.equal(radioInUse(c, radio("airspy", "A", { openBy: c.sources[0].id }), now), "open in Source 1");
  assert.equal(radioInUse(c, radio("airspy", "A", { taken: { at: now - 300, why: "busy" } }), now), "in use by another program, as of 5 m ago");
  assert.equal(radioInUse(c, dongle("00000001"), now), null, "a dongle listed is not busy for being listed");
  assert.equal(radioInUse(c, undefined, now), null);
});

test("an EDACS site keeps its addressing and scrambling, another kind's doesn't", () => {
  const site = { lcnTableHz: { 1: 856_187_500 }, esk: true, extendedAddressing: true };
  const kept = (type: "edacs" | "p25") => normalizeSystem({ shortName: "s", type, sites: [site] }).sites[0]!;
  assert.deepEqual([kept("edacs").extendedAddressing, kept("edacs").esk], [true, true]);
  assert.ok(!("extendedAddressing" in kept("p25")));
  assert.ok(!("extendedAddressing" in normalizeSystem({ shortName: "s", type: "edacs", sites: [{ ...site, extendedAddressing: false }] }).sites[0]!), "off: left out");
});
