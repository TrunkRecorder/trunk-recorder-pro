// What a choice sets aside (setAside.ts), for the choices besides a source's
// kind (sourceKind.test.ts): a channel's mode and an RTL-SDR's link get their
// settings back, through the autosave; a channel row keeps its card key as the
// recorder's copy comes back; and what's set aside is forgotten as a source's
// kind is, whatever the choice. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { cardKey, chanKey } from "./cards.ts";
import { defaultConfig, newConventional, newDongle } from "./config.ts";
import { snapshot, transport, updateConfig } from "./controller.ts";
import { setChannelMode, setRtlLink } from "./setAside.ts";
import type { Channel, Config, Source, ToRecorder } from "./protocol.ts";

const FIRE: Channel = { freqHz: 154_430_000, mode: "fm", name: "Fire", enabled: true, code: "100.0", bandwidthKhz: 12.5, talkgroup: 7 };
const REMOTE = { ...newDongle(), serial: "", address: "10.0.0.5:1234", centerHz: 851_000_000 } as Source;

const sent: ToRecorder[] = [];
transport.send = (m) => void sent.push(m);
let version = 0;
const settled = () => new Promise((r) => setTimeout(r, 400));

/** A recorder whose config has one conventional system with `channels`, and `sources`, as a page opened afresh. */
async function connect(channels: Channel[], sources: Source[] = []): Promise<void> {
  await settled();
  const c = defaultConfig();
  c.conventional.push(newConventional(c, { shortName: "fire", channels: structuredClone(channels) }));
  c.sources = structuredClone(sources);
  sent.length = 0;
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: { ...defaultConfig() }, version: ++version });
  transport.onMessage({ type: "config", config: c, version: ++version });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["drivers"] });
}

/** The edits autosaved, saved as the recorder's next version and told back. */
async function autosave(): Promise<void> {
  await settled();
  const edit = sent.filter((m) => m.type === "setConfig").pop();
  assert.ok(edit && edit.type === "setConfig", "the edit was sent");
  sent.length = 0;
  transport.onMessage({ type: "configSaved", version: ++version });
  transport.onMessage({ type: "config", config: structuredClone(edit.config), version });
}

const cfg = (): Config => snapshot().config!;
/** Channel `i`'s card key, as its table renders it. */
const row = (i: number) => chanKey(cfg().conventional[0], cfg().conventional[0].channels[i], i);
// (As Setup calls them; no card key given first, as a page that hasn't rendered the row yet.)
const mode = (i: number, m: Channel["mode"]) => updateConfig((x) => setChannelMode(x.conventional[0], i, m));
const link = (network: boolean) => updateConfig((x) => setRtlLink(x, 0, network));
const chan = (i: number) => JSON.parse(JSON.stringify(cfg().conventional[0].channels[i], (k, v) => (k === "_card" ? undefined : v)));

test("a channel put on another mode and back has its mode's settings again; a mode it hasn't had takes what it can", async () => {
  await connect([FIRE]);
  mode(0, "am");
  assert.deepEqual(chan(0), { freqHz: 154_430_000, mode: "am", name: "Fire", enabled: true, talkgroup: 7 }, "AM: no tone, no FM bandwidth");
  await autosave();
  updateConfig((x) => void (x.conventional[0].channels[0].bandwidthKhz = 8));
  mode(0, "fm");
  assert.deepEqual(chan(0), FIRE, "its tone and bandwidth again, through the autosave");
  mode(0, "am");
  assert.equal(chan(0).bandwidthKhz, 8, "and AM's, as it was left");
});

test("a channel's noise reduction goes with it to another analog mode, not to a digital one, and is there again back on analog", async () => {
  await connect([{ ...FIRE, denoiseDb: 9 }]);
  mode(0, "am");
  assert.equal(chan(0).denoiseDb, 9);
  mode(0, "p25");
  assert.ok(!("denoiseDb" in chan(0)), "P25: nothing hidden on the row");
  mode(0, "fm");
  assert.equal(chan(0).denoiseDb, 9);
});

test("an RTL-SDR switched to USB and back to rtl_tcp has its address again", async () => {
  await connect([], [REMOTE]);
  link(false);
  assert.equal((cfg().sources[0] as Source & { address?: string }).address, undefined, "USB: no address");
  await autosave();
  link(true);
  assert.equal((cfg().sources[0] as Source & { address?: string }).address, "10.0.0.5:1234");
  link(true);
  assert.equal((cfg().sources[0] as Source & { address?: string }).address, "10.0.0.5:1234", "picked again: as it is");
});

test("a channel row keeps its card key as the recorder's copy comes back, and a row added before it", async () => {
  await connect([FIRE, { ...FIRE, freqHz: 155_000_000, name: "Ops" }]);
  const ops = row(1);
  updateConfig((x) => void x.conventional[0].channels.unshift({ ...FIRE, freqHz: 153_000_000, name: "New" }));
  await autosave();
  assert.equal(row(2), ops, "Ops, now third, is still its card");
});

test("what a channel's mode set aside is forgotten with the row, and when the config changes elsewhere", async () => {
  await connect([FIRE]);
  mode(0, "am");
  const was = row(0);
  updateConfig((x) => void x.conventional[0].channels.splice(0, 1));
  updateConfig((x) => void x.conventional[0].channels.push({ freqHz: 154_430_000, mode: "am", name: "", enabled: true }));
  assert.notEqual(row(0), was, "it isn't the removed one");
  mode(0, "fm");
  assert.equal(chan(0).code, undefined, "a row put in its place isn't given the removed one's tone");
  await connect([FIRE]);
  mode(0, "am");
  await autosave();
  // Another browser's edit: whose is what's set aside isn't known any more.
  const other = structuredClone(cfg());
  other.conventional[0].name = "County Fire";
  transport.onMessage({ type: "config", config: JSON.parse(JSON.stringify(other, (k, v) => (k === "_card" ? undefined : v))), version: ++version });
  mode(0, "fm");
  assert.equal(chan(0).code, undefined, "forgotten: FM as it would take AM's settings");
});

test("each conventional system's rows their own: row 0 of one isn't given row 0 of another's settings", async () => {
  await connect([FIRE]);
  updateConfig((x) => void x.conventional.push(newConventional(x, { shortName: "ems", channels: [{ freqHz: 155_000_000, mode: "am", name: "EMS", enabled: true }] })));
  mode(0, "am");
  updateConfig((x) => setChannelMode(x.conventional[1], 0, "fm"));
  assert.equal(cfg().conventional[1].channels[0].code, undefined, "ems's row is its own: no tone from fire's");
  assert.notEqual(chanKey(cfg().conventional[1], cfg().conventional[1].channels[0], 0), row(0));
});
