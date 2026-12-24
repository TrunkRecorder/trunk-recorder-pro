// Adding a trunked system from RadioReference (#138): what the recorder gives (its kind, System
// IDs, sites, talkgroups) as an import bundle for every kind the recorder records, the import
// dialog showing it first, and the system added linked to RadioReference, its talkgroups
// RadioReference's. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeSystem } from "./config.ts";
import { radioReferencePreview, radioReferenceSystem, snapshot, transport } from "./controller.ts";
import { addSystem, asType, findExisting, ImportDialog, radioReferenceBundle, sitesFileBundle, sitesHad, sitesTicked, updateSystem } from "./directoryImport.tsx";
import type { Config, RadioReferenceSite, RadioReferenceStatus, RadioReferencePreview, RadioReferenceSystem, Talkgroup, ToRecorder } from "./protocol.ts";
import { changeLines, PreviewView, RadioReferenceAdd, RadioReferenceTrunked, sysIdTyped } from "./RadioReference.tsx";

const site = (more: Partial<RadioReferenceSite> = {}): RadioReferenceSite => ({
  rfss: 1,
  site: 3,
  nac: 0x443,
  name: "Simulcast / North",
  lat: 38.9,
  lon: -77.03,
  freqs: [
    { hz: 855_462_500, lcn: 1, control: true },
    { hz: 857_987_500, lcn: 2, control: true },
    { hz: 769_906_250, lcn: 3, control: false },
  ],
  rebanded: false,
  splinter: false,
  ...more,
});

/** DC Fire and EMS as the recorder gives it from RadioReference (radioReferenceSystem). */
const dcfd = (more: Partial<RadioReferenceSystem> = {}): RadioReferenceSystem => ({
  sid: 6999,
  name: "DC Fire and EMS",
  city: "Washington",
  rrType: "Project 25 Phase II · Phase II",
  kind: "p25",
  nxdnType: null,
  sysIds: [{ sysId: 0x445, wacn: 0xbee00 }],
  sites: [site(), site({ site: 4, name: "", lat: null, lon: null, freqs: [{ hz: 851_000_000, control: false }, { hz: 852_000_000, control: false }] }), site({ site: 5, freqs: [] })],
  talkgroups: [{ number: 716, mode: "D", alphaTag: "Engine 16 Tac", description: "", tag: "Fire Tac", category: "Fire", priority: 1, preferredNac: 0, preferredSite: "", ignore: false }],
  ...more,
});

let version = 5000;
const sent300 = () => new Promise((r) => setTimeout(r, 350));
function connected(c: Config, rr: RadioReferenceStatus | null = null): ToRecorder[] {
  const sent: ToRecorder[] = [];
  transport.send = (m: ToRecorder) => {
    sent.push(m);
    if (m.type === "setConfig") {
      version += 1;
      transport.onMessage({ type: "configSaved", version } as never);
      transport.onMessage({ type: "config", config: m.config, version } as never);
    }
  };
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: c, version: (version += 100) });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] });
  if (rr) transport.onMessage({ type: "radioReference", ...rr });
  return sent;
}
const page = (el: React.ReactElement) => renderToString(el).replace(/<!-- -->/g, "");

test("RadioReference's P25 system as a bundle: its sites with frequencies, control channels marked, identity, places, talkgroups, link", () => {
  const b = radioReferenceBundle(dcfd());
  assert.equal(b.system.type, "p25");
  assert.deepEqual(b.system.radioReference, { sid: 6999 });
  assert.equal(b.source.radioReference, 6999);
  assert.equal(b.kindWords, "Project 25 Phase II · Phase II");
  assert.equal(b.system.sites.length, 2, "a site with no frequencies left out");
  const [a, c] = b.system.sites;
  assert.deepEqual(a.controlChannelsHz, [855_462_500, 857_987_500]);
  assert.deepEqual(a.voiceChannelsHz, [769_906_250]);
  assert.deepEqual(a.expect, { rfss: 1, site: 3, nac: 0x443, sysId: 0x445, wacn: 0xbee00 });
  assert.equal(a.name, "Simulcast - North", "a folder can't hold a slash");
  assert.deepEqual(c.controlChannelsHz, [851_000_000, 852_000_000], "none marked: each could be its control channel");
  assert.equal(c.name, undefined, "no name from RadioReference");
  assert.deepEqual(b.locations, [[38.9, -77.03], null]);
  assert.equal(b.talkgroups?.[0].alphaTag, "Engine 16 Tac");
  const two = radioReferenceBundle(dcfd({ sysIds: [{ sysId: 0x445, wacn: 0xbee00 }, { sysId: 0x446, wacn: 0xbee00 }] }));
  assert.equal(two.system.sites[0].expect?.sysId, undefined, "two System IDs: which is a site's isn't known");
});

test("RadioReference's systems of every kind as bundles: each where that kind watches its frequencies", () => {
  const of = (kind: RadioReferenceSystem["kind"], more: Partial<RadioReferenceSystem> = {}) => radioReferenceBundle(dcfd({ kind, ...more })).system;
  const smartnet = of("smartnet", { sites: [site({ rebanded: true })] });
  assert.equal(smartnet.type, "smartnet");
  assert.equal(smartnet.sites[0].bandplan, "800_reband", "800 MHz, rebanded");
  assert.deepEqual(smartnet.sites[0].expect, {}, "its numbers aren't what its air says: no site lock");
  assert.equal(of("smartnet", { sites: [site({ freqs: [{ hz: 935_500_000, control: true }] })] }).sites[0].bandplan, "900");
  assert.equal(of("smartnet", { sites: [site({ freqs: [{ hz: 460_000_000, control: true }] })] }).sites[0].bandplan, undefined, "a UHF plan: learned");
  const dmr = of("dmr");
  assert.deepEqual([dmr.type, dmr.sites[0].dmrChannelsHz, dmr.sites[0].voiceChannelsHz], ["dmr", [769_906_250], []]);
  const nxdn = of("nxdn", { nxdnType: "typeD" });
  assert.deepEqual([nxdn.type, nxdn.nxdnType, nxdn.sites[0].nxdnChannelsHz], ["nxdn", "typeD", [769_906_250]]);
  const edacs = of("edacs");
  assert.deepEqual([edacs.type, edacs.sites[0].lcnTableHz], ["edacs", { 1: 855_462_500, 2: 857_987_500, 3: 769_906_250 }], "by LCN");
  const ltr = of("ltr");
  assert.deepEqual([ltr.type, ltr.sites[0].lcnTableHz, ltr.sites[0].voiceChannelsHz], ["ltr", { 1: 855_462_500, 2: 857_987_500, 3: 769_906_250 }, []], "each repeater by LCN");
  assert.equal(of("tetra").type, "tetra");
  // A sites file of the same frequencies, its kind picked, is the same (but for what a file doesn't say: its band plan's notes).
  const file = sitesFileBundle(["RFSS,Site Dec,Site NAC,Description,Frequencies", "1,3,443,Simulcast / North,855.4625c,857.9875a,769.90625"].join("\n"), "trs_sites_6999.csv")!;
  for (const kind of ["p25", "smartnet", "dmr", "nxdn", "edacs", "ltr", "tetra"] as const) {
    const { name: _, expect: e, ...rr } = of(kind, { sites: [site()], sysIds: [] }).sites[0];
    const { name, expect, ...theirs } = asType(file, kind).system.sites[0];
    assert.deepEqual(theirs, rr, `${kind}: from a sites file as from RadioReference`);
    assert.deepEqual(expect, e, kind);
    assert.equal(name, "3 Simulcast - North");
  }
  connected(defaultConfig());
  const unknown = radioReferenceBundle(dcfd({ kind: null, rrType: "MPT-1327" }));
  assert.equal(unknown.system.type, undefined, "a kind not known by RadioReference's words: the import asks");
  assert.match(page(<ImportDialog bundle={unknown} onClose={() => {}} />), /Kind of system[\s\S]*RadioReference calls it MPT-1327/);
});

test("its import: shown first, from RadioReference; added, linked, its sites named as RadioReference does, its talkgroups RadioReference's", async () => {
  const sent = connected(defaultConfig());
  const b = radioReferenceBundle(dcfd());
  const html = page(<ImportDialog bundle={b} onClose={() => {}} />);
  assert.match(html, /RadioReference system 6999/);
  assert.match(html, /Talkgroups/);
  assert.ok(!html.includes("version 0"), "no directory version");
  addSystem(b, "dcfd", [0, 1], {});
  const s = snapshot().config!.systems.find((x) => x.shortName === "dcfd")!;
  assert.deepEqual(s.radioReference, { sid: 6999 });
  assert.equal(s.sites[0].name, "Simulcast - North");
  assert.deepEqual([s.sites[0].nameOrigin?.kind, s.sites[0].nameOrigin?.name], ["radioReference", "RadioReference system 6999"], "its name RadioReference's: a share says so, an update may rename it");
  await sent300();
  const tg = sent.find((m) => m.type === "setTalkgroups");
  assert.ok(tg && tg.type === "setTalkgroups");
  assert.deepEqual(tg.from, { kind: "radioReference", name: "RadioReference system 6999" }, "so Update now follows RadioReference's changes to them");
  assert.equal(tg.talkgroups[0].alphaTag, "Engine 16 Tac");
  const c = snapshot().config!;
  assert.equal(findExisting(c, radioReferenceBundle(dcfd())), c.systems.indexOf(s), "asked again: the one linked to it");
});

test("added from RadioReference: Setup's dialog signs in first, then asks the recorder for the system", async () => {
  const c = { ...defaultConfig(), systems: [normalizeSystem({ shortName: "x", type: "p25", controlChannelsHz: [851e6] })] };
  connected(c, { appKey: true, updates: {} });
  assert.match(page(<RadioReferenceAdd onClose={() => {}} />), /Sign in to RadioReference/);
  const sent = connected(c, { appKey: true, account: { username: "luke", premiumUntil: "" }, updates: {} });
  const html = page(<RadioReferenceAdd onClose={() => {}} />);
  assert.match(html, /Its RadioReference page, or sid/);
  assert.match(html, /System ID/);
  const got = radioReferenceSystem(6999);
  const m = sent.find((x) => x.type === "radioReferenceSystem");
  assert.ok(m && m.type === "radioReferenceSystem" && m.sid === 6999);
  transport.onMessage({ type: "radioReferenceSystem", id: m.id, system: dcfd(), error: null });
  assert.equal((await got).system?.name, "DC Fire and EMS");
  assert.deepEqual([sysIdTyped("445"), sysIdTyped("0x445"), sysIdTyped("hello"), sysIdTyped("12345")], [0x445, 0x445, null, null]);
});

test("its sites to pick: none ticked of many, the ones you have ticked and said so, a site you have by number not added twice", async () => {
  const rr = dcfd({ sites: [site(), site({ site: 4, name: "South", freqs: [{ hz: 851_000_000, control: true }] })] });
  const dialog = (r: RadioReferenceSystem) => {
    const b = radioReferenceBundle(r);
    return page(<ImportDialog bundle={b} sites={sitesTicked(b, snapshot().config)} onClose={() => {}} />);
  };
  const ticks = (r: RadioReferenceSystem) => (dialog(r).match(/type="checkbox"[^>]*>/g) ?? []).map((x) => x.includes("checked"));
  connected(defaultConfig());
  assert.deepEqual(ticks(rr), [false, false], "a new system's: yours to pick");
  assert.match(dialog(rr), /0\/2/);
  assert.deepEqual(ticks(dcfd({ sites: [site()] })), [true], "the only one");
  // (Site 1-3, on a control channel RadioReference doesn't list.)
  const sys = normalizeSystem({ shortName: "dcfd", type: "p25", radioReference: { sid: 6999 }, sites: [{ name: "North", controlChannelsHz: [860e6], expect: { rfss: 1, site: 3 } }] } as never);
  const sent = connected({ ...defaultConfig(), systems: [sys] });
  assert.deepEqual(ticks(rr), [true, false]);
  assert.equal((dialog(rr).match(/You have it</g) ?? []).length, 1);
  assert.equal(updateSystem(radioReferenceBundle(rr), 0, [0, 1], {}), null, "linked already: its talkgroups are the recorder's to merge");
  assert.ok(!sent.some((m) => m.type === "setTalkgroups"), "none sent");
  assert.match(dialog(rr), /adds missing sites;/);
  assert.deepEqual(snapshot().config!.systems[0].sites.map((x) => x.name), ["North", "South"]);
  await sent300();
});

// (What a source doesn't mark is never made a control channel of a site you have, whichever source and kind; a new
// site, with nothing else to go by, tries them all.)
test("a site you have gets the control channels its source marks; the others, or all of a site with none marked, are voice channels", async () => {
  const had = 855_462_500;
  const [other, voice, voice2] = [857_987_500, 769_906_250, 770_106_250];
  const freqs = (control: number[]) => [had, other, voice, voice2].map((hz, k) => ({ hz, lcn: k + 1, control: control.includes(hz) }));
  const file = (control: number[]) => sitesFileBundle(["RFSS,Site Dec,Site NAC,Description,Frequencies", `1,3,443,North,${freqs(control).map((f) => `${(f.hz / 1e6).toFixed(6)}${f.control ? "c" : ""}`).join(",")}`].join("\n"), "trs_sites_6999.csv")!;
  const cases = (["p25", "smartnet", "dmr", "nxdn", "edacs", "ltr", "tetra"] as const).flatMap((kind) =>
    // (P25's site is known by its number too, so by a control channel you don't have.)
    [[], [had], [had, other], ...(kind === "p25" ? [[other]] : [])].flatMap((marked) => [
      { kind, marked, from: "RadioReference", b: radioReferenceBundle(dcfd({ kind, sites: [site({ freqs: freqs(marked) })] })) },
      { kind, marked, from: "a sites file", b: asType(file(marked), kind) },
    ]),
  );
  // (All in one config: an edit not sent yet keeps the next config from being taken.)
  connected({ ...defaultConfig(), systems: cases.map((x, i) => normalizeSystem({ shortName: `had${i}`, type: x.kind, sites: [{ name: "North", controlChannelsHz: [had], expect: x.kind === "p25" ? { rfss: 1, site: 3 } : {} }] } as never)) });
  const sorted = (x: number[]) => [...x].sort((a, b) => a - b);
  cases.forEach(({ kind, marked, from, b }, i) => {
    const what = `${kind} from ${from}, marked ${marked.map((f) => f / 1e6).join(" ") || "none"}`;
    updateSystem(b, i, [0], {});
    const [mine, ...more] = snapshot().config!.systems[i].sites;
    assert.equal(more.length, 0, `${what}: the site you have`);
    assert.deepEqual(mine.controlChannelsHz, [...new Set([had, ...marked])], `${what}: control channels`);
    assert.deepEqual(sorted(mine.voiceChannelsHz), sorted([other, voice, voice2].filter((f) => !marked.includes(f))), `${what}: voice channels, none of them also a control channel`);
    addSystem(b, `new${i}`, [0], {});
    const added = snapshot().config!.systems.find((x) => x.shortName === `new${i}`)!.sites[0];
    assert.deepEqual(sorted(added.controlChannelsHz), sorted(marked.length ? marked : [had, other, voice, voice2]), `${what}: a new site's`);
  });
  await sent300();
});

// (B11: your site's control channel, a voice channel of another there, isn't that one.)
test("a site whose control channels are marked is never one you have by its voice channels; one with none marked is, by any", async () => {
  const [mine, cc, voice] = [855_462_500, 857_987_500, 769_906_250];
  const kinds = ["smartnet", "dmr", "nxdn", "edacs", "ltr", "tetra"] as const;
  const c = { ...defaultConfig(), systems: kinds.map((type) => normalizeSystem({ shortName: `had-${type}`, type, sites: [{ name: "North", controlChannelsHz: [mine] }] } as never)) };
  connected(c);
  kinds.forEach((kind, i) => {
    const had = (marked: number[]) => sitesHad(c.systems[i], radioReferenceBundle(dcfd({ kind, sites: [site({ freqs: [cc, voice, mine].map((hz, k) => ({ hz, lcn: k + 1, control: marked.includes(hz) })) })] })));
    assert.deepEqual([had([cc]), had([mine]), had([])], [[null], [0], [0]], kind);
  });
  await sent300();
});

test("an update shown first: asked with nothing saved, each talkgroup added, renamed, kept and removed", async () => {
  const tg = (number: number, alphaTag: string): Talkgroup => ({ ...dcfd().talkgroups[0], number, alphaTag });
  const p: RadioReferencePreview = {
    sid: 6999,
    name: "DC Fire and EMS",
    city: "Washington",
    merged: { added: 1, updated: 1, kept: 1, removed: 1 },
    changes: [
      { change: "updated", was: tg(1, "Fire"), theirs: tg(1, "Fire Disp") },
      { change: "kept", was: tg(2, "My EMS"), theirs: tg(2, "EMS") },
      { change: "removed", was: tg(3, "Gone") },
      { change: "added", theirs: tg(4, "New") },
    ],
    talkgroups: [tg(1, "Fire Disp"), tg(2, "My EMS"), tg(4, "New")],
    sites: [{ site: 1, was: "dcfd", name: "Simulcast - North" }],
  };
  const c = { ...defaultConfig(), systems: [normalizeSystem({ shortName: "dcfd", type: "p25", controlChannelsHz: [851e6], radioReference: { sid: 6999 } } as never)] };
  const sent = connected(c, { appKey: true, account: { username: "luke", premiumUntil: "" }, updates: {} });
  assert.match(page(<RadioReferenceTrunked sys={snapshot().config!.systems[0]} i={0} />), /Update now[\s\S]*Add sites…/);
  const got = radioReferencePreview("dcfd", 6999);
  const m = sent.find((x) => x.type === "radioReferencePreview");
  assert.ok(m && m.type === "radioReferencePreview" && m.system === "dcfd" && m.sid === 6999);
  transport.onMessage({ type: "radioReferencePreview", id: m.id, preview: p, error: null });
  assert.deepEqual((await got).preview, p);
  assert.ok(!sent.some((x) => x.type === "setTalkgroups" || x.type === "radioReferenceUpdate"), "nothing saved");
  assert.deepEqual(p.changes.map(changeLines), [["Name: Fire → Fire Disp"], ["Name: My EMS (RadioReference: EMS)"], ["Gone"], ["New"]]);
  const html = page(<PreviewView p={p} linked busy={false} onTake={() => {}} onClose={() => {}} />);
  assert.match(html, /1 added · 1 renamed · 1 yours kept · 1 removed · 1 site named/);
  for (const x of ["Renamed · 1", "Removed · 1", "Yours kept · 1", "Added · 1", "dcfd → Simulcast - North"]) assert.ok(html.includes(x), x);
});
