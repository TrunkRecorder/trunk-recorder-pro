// The signals found on the air (Found.tsx, controller.ts `addFound`): one list, one Add, whatever the
// kind; what's set up, ignored or not identified is kept apart from what's new. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { MoveChannels } from "./ChannelsTo.tsx";
import { defaultConfig, newAirspy, normalizeConventional, normalizeSystem, startProblem } from "./config.ts";
import { bare, chanKey } from "./cards.ts";
import { addFoundChannel, addFoundSite, foundPlace, foundSites, ignoreFound, lookFor, moveChannels, newFound, siteHome, snapshot, start, systemCard, transport, updateConfig } from "./controller.ts";
import { foundCsv, FoundPanel } from "./Found.tsx";
import { foundSignal } from "./foundTest.ts";
import { channelHome, channelHz, fccKey, ownerOf, signalSystem, systemLacks } from "./rules.ts";
import type { Channel, Config, FoundSignal, HeardCode, SurveyKind, ToRecorder } from "./protocol.ts";

/** What a page says, its icon buttons by their labels. */
const text = (h: string) => h.replace(/<button[^>]*class="icon-button"[^>]*data-label="([^"]*)"[^>]*>/g, " [$1] ").replace(/&#x27;/g, "'").replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
const sent: ToRecorder[] = [];
let version = 1;

function connect(c: Config, signals: FoundSignal[], heard: Record<string, HeardCode[]> = {}): string {
  transport.send = (m) => void sent.push(m);
  transport.onConnection(true);
  // (An edit of the test before is saved first: a config isn't taken over one.)
  start();
  transport.onMessage({ type: "configSaved", version: ++version });
  transport.onMessage({ type: "config", config: c, version: ++version });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] });
  transport.onMessage({ type: "survey", stage: "idle" });
  transport.onMessage({ type: "heard", heard });
  transport.onMessage({ type: "found", signals });
  return text(renderToString(<FoundPanel c={snapshot().config!} onSetUp={() => {}} />));
}
const config = () => snapshot().config!;
/** What conventional system `k`, and its row `i`, are held by (cards.ts). */
const conv = (k: number) => systemCard(config(), { conv: k });
const rowCard = (k: number, i: number) => chanKey(config().conventional[k], config().conventional[k].channels[i], i);
/** Another browser's edit: the recorder's copy of the config, changed by `fn`. */
function elsewhere(fn: (c: Config) => void): void {
  const c = bare(config());
  fn(c);
  transport.onMessage({ type: "config", config: c, version: ++version });
}
/** Added as its row's button does: a control channel with those of its site among `all`. */
const addFound = (f: FoundSignal, all: FoundSignal[] = [f]) => {
  const site = foundSites(all).find((x) => x.signals.includes(f));
  return site ? addFoundSite(site).name : addFoundChannel(f);
};

test("every kind of signal has an Add, or says why not", () => {
  const kinds: Record<SurveyKind, "system" | "channel" | "none"> = {
    control: "system", dmrControl: "system", nxdnControl: "system", tetra: "system", p25: "channel", dmr: "channel", nxdn: "channel", fm: "channel", am: "channel", smartnet: "system", edacs: "system", other: "none",
  };
  for (const [kind, as] of Object.entries(kinds) as [SurveyKind, string][]) {
    connect(defaultConfig(), []);
    const f = foundSignal({ freqHz: 460_100_000, kind });
    const [systems, rows] = [config().systems.length, config().conventional.flatMap((v) => v.channels).length];
    if (as !== "none") addFound(f);
    assert.equal(signalSystem(kind)?.control, { system: true, channel: false, none: undefined }[as], kind);
    // Nothing added stops the rest from starting.
    assert.doesNotMatch(startProblem({ ...config(), sources: [] }) ?? "", /channel list|band plan/, kind);
    assert.equal(config().systems.length - systems, as === "system" ? 1 : 0, kind);
    assert.equal(config().conventional.flatMap((v) => v.channels).length - rows, as === "channel" ? 1 : 0, kind);
    // Added, it's set up: not suggested again.
    assert.equal(foundPlace(config(), f) === "setUp", as !== "none", kind);
  }
});

test("a conventional channel is added with no code, so everyone on it is recorded; its codes are listed", () => {
  const c = defaultConfig();
  c.conventional = [normalizeConventional({ shortName: "sheet", channelFile: "/x.csv", channels: [] }), normalizeConventional({ shortName: "county", channels: [] })];
  const f = foundSignal({ freqHz: 155_752_500, kind: "nxdn", code: "RAN 5", nxdn: { rate: "nxdn96", ran: 5, system: null, site: null } });
  const at = { skipped: 0, lastMs: 1 };
  const html = connect(c, [f], { "155752500": [{ code: "RAN 5", calls: 42, ...at }, { code: "RAN 7", calls: 7, ...at }] });
  assert.match(html, /RAN 5 ×42.*RAN 7 ×7/);
  assert.match(connect(c, [f]), /RAN 5/);
  // (Not into the one read from a linked file.)
  assert.equal(addFound(f), conv(1));
  assert.deepEqual(config().conventional[1].channels.map((x) => [x.freqHz, x.mode, x.code ?? ""]), [[155_752_500, "nxdn96", ""]]);
});

const airspy = (centerHz = 0) => ({ ...newAirspy(), rateHz: 6e6, centerHz });
const row = (mhz: number, more: Partial<Channel> = {}): Channel => ({ freqHz: mhz * 1e6, mode: "fm", name: "", enabled: true, ...more });
const at = (mhz: number) => foundSignal({ freqHz: mhz * 1e6, kind: "fm" });
const channels = () => config().conventional.map((v) => [v.shortName, v.enabled, v.channels.map((x) => x.freqHz / 1e6)]);

test("a channel found goes to the system it fits, a new one when none does, and Start still can", () => {
  const c = { ...defaultConfig(), sources: [airspy()], conventional: [normalizeConventional({ shortName: "low", channels: [row(442.1)] })] };
  const html = connect(c, [at(443.5), at(452.5)]);
  assert.match(html, /Add to low\] \[Ignore\] 443\.5/);
  assert.match(html, /Add to a new system\] \[Ignore\] 452\.5/);
  assert.match(html, /Add to Automatic: by frequency New system low/, "or either, said");
  assert.equal(startProblem(config()), null);
  assert.deepEqual([443.5, 452.5, 451.5].map((x) => addFoundChannel(at(x))), [conv(0), conv(1), conv(1)]);
  // One radio can't take both: the new one waits, switched off, and says so.
  assert.deepEqual(channels(), [["low", true, [442.1, 443.5]], ["conv", false, [452.5, 451.5]]]);
  assert.equal(startProblem(config()), null);
  assert.match(snapshot().notice ?? "", /to conv\. Its Record is off\./);
});

test("a channel found goes to the system asked for: one there is, or a new one", () => {
  const c = { ...defaultConfig(), sources: [airspy(), airspy()], conventional: ["a", "b"].map((shortName, i) => normalizeConventional({ shortName, channels: [row(442.1 + i)] })) };
  connect(c, []);
  assert.equal(addFoundChannel(at(442.2), conv(1)), conv(1));
  assert.equal(addFoundChannel(at(442.3), "new"), conv(2));
  assert.deepEqual(channels(), [["a", true, [442.1]], ["b", true, [443.1, 442.2]], ["conv", true, [442.3]]]);
  // One too far for the radios, asked for all the same: added, with what Start now says.
  connect({ ...c, sources: [airspy()] }, []);
  addFoundChannel(at(452.5), conv(0));
  assert.match(snapshot().notice ?? "", /to a\. a: channels outside .*too far apart/);
});

test("channels moved keep all they had, with those on their frequency and their licenses; a new system is like the old", () => {
  const w = { callSign: "WQAB123", from: "lookup" as const };
  const old = { shortName: "conv", squelchDb: 11, name: "Mixed", radioReference: { subcats: [7] }, recording: { minCallS: 2 }, fcc: { [fccKey(450.5e6)]: w, [fccKey(442.1e6)]: w } };
  const rows = [row(442.1), row(450.5, { code: "100.0", name: "Fire", talkgroup: 9 }), row(450.5, { code: "123.0" })];
  connect({ ...defaultConfig(), sources: [airspy()], conventional: [normalizeConventional({ ...old, channels: rows })] }, []);
  assert.match(startProblem(config()) ?? "", /^conv: channels outside .*move some to another system/);
  moveChannels(conv(0), [rowCard(0, 1)]);
  assert.deepEqual(channels(), [["conv", true, [442.1]], ["conv2", false, [450.5, 450.5]]]);
  const [from, to] = config().conventional;
  assert.deepEqual(to.channels.map(({ code, name, talkgroup }) => ({ code, name, talkgroup })), rows.slice(1).map(({ code, name, talkgroup }) => ({ code, name, talkgroup })));
  assert.deepEqual([to.squelchDb, to.recording, to.name, to.radioReference, to.id], [11, { minCallS: 2 }, undefined, undefined, undefined]);
  assert.deepEqual([Object.keys(from.fcc!), Object.keys(to.fcc!)], [[fccKey(442.1e6)], [fccKey(450.5e6)]]);
  assert.equal(startProblem(config()), null);
  // And back, to one there is.
  moveChannels(conv(1), [rowCard(1, 0), rowCard(1, 1)], conv(0));
  assert.deepEqual(channels(), [["conv", true, [442.1, 450.5, 450.5]], ["conv2", false, []]]);
  assert.equal(to.fcc && config().conventional[1].fcc, undefined);
});

test("channels ticked to move, and where to, stay the ones picked as another browser changes the lists (#498)", () => {
  const list = (shortName: string, ...mhz: number[]) => normalizeConventional({ shortName, channels: mhz.map((x) => row(x)) });
  connect({ ...defaultConfig(), sources: [airspy()], conventional: [list("from", 442.1, 442.2, 442.3, 442.4), list("other", 443.1), list("to", 443.2)] }, []);
  const [from, ticked, to] = [conv(0), [rowCard(0, 2)], conv(2)];
  elsewhere((c) => void (c.conventional[0].channels.shift(), c.conventional.splice(1, 1)));
  moveChannels(from, ticked, to);
  assert.deepEqual(channels(), [["from", true, [442.2, 442.4]], ["to", true, [443.2, 442.3]]]);
  assert.match(snapshot().notice ?? "", /^Moved 1 channel to to\./);
  // The row ticked is gone, and another added in its place: nothing moves.
  connect({ ...defaultConfig(), sources: [airspy()], conventional: [list("from", 442.1, 442.2, 442.3), list("to", 443.2)] }, []);
  const gone = [rowCard(0, 1)];
  const at = conv(0);
  elsewhere((c) => void c.conventional[0].channels.splice(1, 1));
  elsewhere((c) => void c.conventional[0].channels.splice(1, 0, row(442.9)));
  rowCard(0, 1);
  const was = channels();
  moveChannels(at, gone, conv(1));
  assert.deepEqual(channels(), was);
});

test("moving channels: those too far apart are ticked, a frequency's rows as one, and where they go is said", () => {
  const c = { ...defaultConfig(), sources: [airspy()], conventional: [normalizeConventional({ shortName: "conv", channels: [row(442.1), row(443.1), row(450.5, { code: "100.0", name: "Fire" }), row(450.5, { name: "Rest" })] }), normalizeConventional({ shortName: "high", channels: [row(452.1)] })] };
  connect(c, []);
  const html = renderToString(<MoveChannels c={config()} k={0} onClose={() => {}} />);
  assert.deepEqual([...html.matchAll(/type="checkbox"( checked="")?/g)].map((m) => !!m[1]), [false, false, true]);
  assert.match(text(html), /450\.5\S* Fire, Rest .*Automatic: high New system high/);
  const one = renderToString(<MoveChannels c={config()} k={0} start={rowCard(0, 0)} onClose={() => {}} />);
  assert.deepEqual([...one.matchAll(/type="checkbox"( checked="")?/g)].map((m) => !!m[1]), [true, false, false]);
  assert.match(text(one), /high · too far apart for the radios/);
});

test("a P25 control channel is added with its site's others among those found", () => {
  const id = { nac: 0x443, wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 };
  const [a, b, other] = [foundSignal({ freqHz: 857_987_500, kind: "control", identity: id }), foundSignal({ freqHz: 858_987_500, kind: "control", identity: id }), foundSignal({ freqHz: 851_012_500, kind: "control", identity: { ...id, site: 2 } })];
  connect(defaultConfig(), [a, b, other]);
  addFound(a, [a, b, other]);
  assert.deepEqual(config().systems.at(-1)!.sites[0].controlChannelsHz, [857_987_500, 858_987_500]);
  assert.deepEqual([a, b, other].map((f) => foundPlace(config(), f)), ["setUp", "setUp", "new"]);
});

test("a site's control channels are one site's, though one was heard before all of its address", () => {
  const id = { nac: 0x443, wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 };
  const [a, part, other] = [id, { nac: 0x443, sysId: 0x954, site: 1 }, { nac: 0x443, site: 1 }].map((identity, i) => foundSignal({ freqHz: 857_987_500 + i * 1e6, kind: "control", identity }));
  connect(defaultConfig(), [a, part, other]);
  addFound(a, [a, part, other]);
  assert.deepEqual(config().systems.at(-1)!.sites[0].controlChannelsHz, [857_987_500, 858_987_500], "not one whose system isn't known");
});

test("every frequency the config lists is set up: a channel table's too, and one of an edit not saved yet", () => {
  const c = defaultConfig();
  c.systems = [
    normalizeSystem({ shortName: "capmax", type: "dmr", controlChannelsHz: [460_100_000], lcnTableHz: { "2": 461_200_000 } }),
    normalizeSystem({ shortName: "metro", type: "p25", sites: [{ controlChannelsHz: [857_987_500], voiceChannelsHz: [858_987_500] }] }),
  ];
  c.conventional = [normalizeConventional({ shortName: "county", channels: [{ freqHz: 155_752_500, mode: "fm", name: "", enabled: true }] })];
  const at = (freqHz: number) => foundSignal({ freqHz, kind: "dmr" });
  assert.deepEqual([460_100_000, 461_200_000, 857_987_500, 858_987_500, 155_752_500, 461_212_500].map((hz) => ownerOf(c, hz)), [
    { shortName: "capmax", control: true }, { shortName: "capmax", control: false }, { shortName: "metro", control: true }, { shortName: "metro", control: false }, { shortName: "county", control: false }, undefined,
  ]);
  assert.match(connect(c, [at(461_200_000)]), /461\.2.*in capmax/);
  const edited = { ...c, systems: [] };
  assert.equal(foundPlace(edited, at(461_200_000)), "new");
});

test("an air-band signal: whole Hz, so its codes are found and its row is one the config takes", () => {
  // (What the recorder lists: found::channel_hz, the raster of 25/3 kHz.)
  const hz = channelHz(118_008_300);
  assert.equal(hz, 118_008_333);
  const f = foundSignal({ freqHz: hz, kind: "am" });
  assert.match(connect(defaultConfig(), [f], { [String(hz)]: [{ code: "", calls: 42, skipped: 0, lastMs: 1 }] }), /×42/);
  addFound(f);
  assert.deepEqual(config().conventional.at(-1)!.channels.map((x) => x.freqHz), [118_008_333]);
});

test("TETRA: another carrier of a cell set up is in its system, by the main carrier; one of another cell is new", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "metro", type: "tetra", controlChannelsHz: [858_562_500] })];
  const carrier = (freqHz: number, mainHz: number) => foundSignal({ freqHz, kind: "tetra", identity: { site: 401 }, tetra: { mainHz } });
  const [ours, another] = [carrier(858_062_500, 858_562_500), carrier(855_012_500, 855_512_500)];
  const html = connect(c, [ours, another]);
  assert.deepEqual([ours, another].map((f) => foundPlace(config(), f)), ["setUp", "new"]);
  assert.ok(html.includes("855.5125") && !html.includes("858.0625"), html);
  assert.match(connect(c, [ours]), /858\.0625.*in metro/, "with nothing new, what's set up shows");
  assert.equal(addFound(another), "tetra-401");
  assert.deepEqual(config().systems.at(-1)!.sites[0].controlChannelsHz, [855_512_500]);
});

test("new, ignored and unidentified signals are apart; one taken out of the config is new again", () => {
  const f = foundSignal({ freqHz: 460_100_000, kind: "dmr" });
  const html = connect(defaultConfig(), [f, foundSignal({ freqHz: 461_100_000, kind: "p25", ignored: true }), foundSignal({ freqHz: 462_100_000, kind: "other" })]);
  assert.match(html, /New 1.*Ignored 1.*Not identified 1/);
  assert.ok(html.includes("460.1") && !html.includes("461.1") && !html.includes("462.1"), html);
  const c = defaultConfig();
  c.conventional = [normalizeConventional({ shortName: "county", channels: [{ freqHz: 460_100_000, mode: "dmr", name: "", enabled: true }] })];
  assert.equal(foundPlace(c, f), "setUp");
  assert.equal(foundPlace(defaultConfig(), f), "new");
  assert.match(connect(defaultConfig(), []), /Find while recording Scan, or find/, "nothing found: only the switch");
  ignoreFound(f, true);
  assert.deepEqual(sent.at(-1), { type: "foundIgnore", freqHz: 460_100_000, ignore: true });
});

test("each table scrolls in a box of its own, however many signals there are", () => {
  connect(defaultConfig(), [foundSignal({ freqHz: 460_100_000, kind: "dmr" }), foundSignal({ freqHz: 857_987_500, kind: "control" })]);
  const html = renderToString(<FoundPanel c={config()} onSetUp={() => {}} />);
  assert.equal(html.match(/class="table-wrap tall"><table class="calls">/g)?.length, 2);
});

test("each table's headings sort it: by frequency at first, one thing a column, a system looked for on top", () => {
  const [low, high] = [foundSignal({ freqHz: 460_100_000, kind: "dmr", heard: 7 }), foundSignal({ freqHz: 461_100_000, kind: "dmr" })];
  const site = (freqHz: number, n: number) => foundSignal({ freqHz, kind: "control", identity: { nac: n, wacn: 0xbee00, sysId: n, rfss: 1, site: 1 } });
  const all = [site(857_987_500, 1), site(851_012_500, 2), high, low];
  const page = () => renderToString(<FoundPanel c={config()} onSetUp={() => {}} />);
  connect(defaultConfig(), all);
  assert.deepEqual([...page().matchAll(/<th([^>]*)><button[^>]*>([^<]+)/g)].map((m) => [m[2], m[1].trim()].join(" ").trim()), [
    "System", "Says", 'Control channels, MHz aria-sort="ascending"', "Signal", "Heard", "Last heard",
    'MHz aria-sort="ascending"', "Signal", "What", "Says", "Heard", "Last heard",
  ]);
  assert.match(text(page()), /851\.0.*857\.9.*460\.1.*×7.*461\.1/);
  lookFor({ name: "metro", type: "p25", fcc: { [fccKey(461_100_000)]: { callSign: "WPXT459" }, [fccKey(857_987_500)]: { callSign: "WPXT459" } }, listenS: 60, sites: [], bundle: null, system: null });
  const sought = text(page());
  lookFor(null);
  assert.match(sought, /Last heard Licensed to .*857\.9.*WPXT459.*851\.0.*461\.1.*WPXT459.*460\.1/);
});

test("the export: a line a signal, every code it carried, a name with a comma quoted", () => {
  const nxdn = foundSignal({ freqHz: 155_752_500, kind: "nxdn", label: "NXDN voice", code: "RAN 1", heard: 3, bad: 30 });
  const p25 = foundSignal({ freqHz: 857_987_500, kind: "control", label: "P25 control channel", modulation: "C4FM", identity: { nac: 0x443 }, good: 0 });
  const codes = [1, 2, 3, 4, 5, 0].map((ran) => ({ code: ran ? `RAN ${ran}` : "", calls: 1, skipped: 0, lastMs: 1 }));
  const csv = foundCsv([nxdn, p25], (f) => (f === nxdn ? "new" : "setUp"), { "155752500": codes }, (f) => (f === nxdn ? { name: "Metro, City of", callSign: "WPXT459" } : null));
  const at = "2026-09-21T14:13:20.000Z";
  assert.deepEqual(csv.split("\n"), [
    "status,mhz,snr_db,decoded_pct,what,modulation,says,codes,heard,first_heard,last_heard,licensee,call_sign",
    `New,155.75250,25,25,NXDN voice,,,RAN 1; RAN 2; RAN 3; RAN 4; RAN 5; no code,3,${at},${at},"Metro, City of",WPXT459`,
    `Set up,857.98750,25,,P25 control channel,C4FM,NAC 443,,1,${at},${at},,`,
    "",
  ]);
  assert.match(connect(defaultConfig(), [p25]), /Download CSV/);
  assert.doesNotMatch(connect(defaultConfig(), []), /Download CSV/, "nothing to save");
});

test("a voice channel with a system's code in its band may be one of it", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "metro", type: "p25", controlChannelsHz: [857_987_500], sites: [{ controlChannelsHz: [857_987_500], expect: { nac: 0x443 } }] })];
  const p25 = (freqHz: number, nac: number) => foundSignal({ freqHz, kind: "p25", identity: { nac } });
  assert.match(connect(c, [p25(853_012_500, 0x443)]), /maybe metro/);
  assert.doesNotMatch(connect(c, [p25(853_012_500, 0x293), p25(155_752_500, 0x443)]), /maybe/, "another code, another band");
});

test("finding while recording is off until it is switched on", () => {
  connect(defaultConfig(), []);
  assert.ok(!config().findSignals);
  assert.doesNotMatch(renderToString(<FoundPanel c={config()} onSetUp={() => {}} />), /checked/);
  assert.match(renderToString(<FoundPanel c={{ ...config(), findSignals: true }} onSetUp={() => {}} />), /checked/);
});

test("trunked systems come first, a site a row, each with Set up; one of a system here says so", () => {
  const id = { nac: 0x443, wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 };
  const cc = (freqHz: number, site: number) => foundSignal({ freqHz, kind: "control", identity: { ...id, site } });
  const all = [cc(857_987_500, 1), cc(858_987_500, 1), foundSignal({ freqHz: 155_752_500, kind: "fm" }), foundSignal({ freqHz: 855_012_500, kind: "smartnet" })];
  assert.equal(foundSites(all).length, 2);
  const html = connect(defaultConfig(), all);
  assert.match(html, /Discovered.*Systems.*\[Set up\].*SmartNet.*\[Set up\].*P25.*857\.9875\d*, 858\.9875\d*.*Channels.*\[Add to a new system\].*155\.7525/);
  addFound(all[0], all);
  assert.match(connect(config(), [cc(851_012_500, 2)]), /\[Add site to p25-954-1-1\].*site of p25-954-1-1/);
  assert.match(connect(config(), [cc(859_987_500, 1)]), /\[Add to p25-954-1-1's site\]/);
});

test("another control channel of a site set up goes on that site, not on a copy of it", () => {
  const cc = (freqHz: number) => foundSignal({ freqHz, kind: "control", identity: { wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 } });
  connect(defaultConfig(), []);
  addFound(cc(857_987_500));
  const systems = config().systems.length;
  addFound(cc(858_987_500));
  assert.equal(config().systems.length, systems);
  assert.deepEqual(config().systems.at(-1)!.sites.map((x) => x.controlChannelsHz), [[857_987_500, 858_987_500]]);
});

test("SmartNet takes its band's usual plan; on a band whose plans are each system's own, it's left to fill in", () => {
  for (const [freqHz, plan] of [[855_012_500, "800_reband"], [936_012_500, "900"], [453_012_500, "400_custom"]] as const) {
    connect(defaultConfig(), []);
    addFound(foundSignal({ freqHz, kind: "smartnet" }));
    const sys = config().systems.at(-1)!;
    assert.deepEqual([sys.type, sys.shortName, sys.sites[0].bandplan], ["smartnet", "smartnet", plan]);
  }
});

test("new ones are counted by their rows: a site is one, whatever its control channels", () => {
  const cc = (freqHz: number) => foundSignal({ freqHz, kind: "control", identity: { wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 } });
  const all = [cc(857_987_500), cc(858_987_500), foundSignal({ freqHz: 155_752_500, kind: "fm" })];
  const fresh = newFound(defaultConfig(), all);
  assert.deepEqual([fresh.sites.length, fresh.channels], [1, 1]);
  assert.match(connect(defaultConfig(), all), /New 2/);
});

test("a system that lacks what the air doesn't tell is added with Record off, so the others still start", () => {
  const on = (f: FoundSignal) => {
    connect(defaultConfig(), []);
    addFound(f);
    return config().systems.at(-1)!;
  };
  const edacs = on(foundSignal({ freqHz: 856_012_500, kind: "edacs" }));
  assert.equal(edacs.enabled, false);
  assert.match(systemLacks(edacs)!, /channel list/);
  edacs.sites[0].lcnTableHz = { "1": 856_187_500 };
  assert.equal(systemLacks(edacs), null, "filled in");
  assert.equal(on(foundSignal({ freqHz: 453_012_500, kind: "smartnet" })).enabled, false, "a plan of its own");
  assert.equal(on(foundSignal({ freqHz: 855_012_500, kind: "smartnet" })).enabled, true);
});

test("a site is known by all its control channels say between them, and takes only those listed", () => {
  const id = { nac: 0x443, wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 };
  connect(defaultConfig(), []);
  addFound(foundSignal({ freqHz: 857_987_500, kind: "control", identity: id }));
  const strong = foundSignal({ freqHz: 852_012_500, kind: "control", snrDb: 40, identity: { nac: 0x443, sysId: 0x954, rfss: 1, site: 2 } });
  const weak = foundSignal({ freqHz: 853_012_500, kind: "control", snrDb: 12, identity: { ...id, site: 2 } });
  const html = connect(config(), [strong, weak, foundSignal({ freqHz: 854_012_500, kind: "control", identity: { ...id, site: 2 }, ignored: true })]);
  assert.match(html, /\[Add site to p25-954-1-1\].*site of p25-954-1-1/);
  addFoundSite(newFound(config(), snapshot().found).sites[0]);
  assert.equal(config().systems.filter((x) => x.sites[0].expect.sysId === 0x954).length, 1);
  assert.deepEqual(config().systems.at(-1)!.sites[1].controlChannelsHz, [852_012_500, 853_012_500], "not the one ignored");
});

test("the scan offers to update the site it hears, though on another of its control channels", () => {
  const id = { nac: 0x443, wacn: 0xbee00, sysId: 0x954, rfss: 1, site: 1 };
  connect(defaultConfig(), []);
  addFound(foundSignal({ freqHz: 857_987_500, kind: "control", identity: id }));
  const at = config().systems.length - 1;
  assert.deepEqual(siteHome(config(), "p25", id, [858_987_500]), { system: at, site: 0 });
  assert.deepEqual(siteHome(config(), "p25", { ...id, site: 2 }, [858_987_500]), { system: at, site: null });
});

test("SmartNet and NXDN: one site's control channels are a row; another site of a system here is added to it", () => {
  for (const [kind, name, more] of [["smartnet", "smartnet-8209", {}], ["nxdnControl", "nxdn-ran7", { nxdn: { rate: "nxdn96" as const, ran: 7, system: 0x8209, site: 1 } }]] as const) {
    const cc = (freqHz: number, site?: number) => foundSignal({ freqHz, kind, identity: { sysId: 0x8209, ...(site ? { site } : {}) }, ...more });
    const all = [cc(855_012_500, 1), cc(856_012_500, 1), cc(857_012_500, 2), cc(858_012_500)];
    assert.deepEqual(foundSites(all).map((x) => x.signals.length), [2, 1, 1], "a site that isn't said is on its own");
    connect(defaultConfig(), []);
    const systems = config().systems.length;
    assert.equal(addFound(all[0], all), name);
    if (kind === "smartnet") updateConfig((c) => void (c.systems.at(-1)!.sites[0].bandplan = "800_standard"));
    assert.match(connect(config(), [all[2]]), new RegExp(`Add site to ${name}.*site of ${name}`));
    addFound(all[2]);
    assert.equal(config().systems.length, systems + 1, kind);
    const [a, b] = config().systems.at(-1)!.sites;
    assert.deepEqual([a.controlChannelsHz, b.controlChannelsHz], [[855_012_500, 856_012_500], [857_012_500]]);
    if (kind === "smartnet") assert.equal(b.bandplan, "800_standard", "its system's plan");
    else assert.deepEqual([b.ran, b.nxdnRate], [7, "nxdn96"]);
  }
});
