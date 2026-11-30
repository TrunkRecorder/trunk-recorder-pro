// A source's Kind in Setup → Radios: switched to another kind and back, the
// source has its settings again (#261), each source its own, through the
// edit's autosave; and never another source's. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { defaultConfig, importTrunkRecorderConfig, newAirspy, newDongle, SOURCE_KINDS } from "./config.ts";
import { cardKey } from "./cards.ts";
import { snapshot, transport, updateConfig } from "./controller.ts";
import { setSourceKind } from "./setAside.ts";
import type { Source, ToRecorder } from "./protocol.ts";

const ROOF = { ...newDongle(), name: "Roof", serial: "00000101", centerHz: 851_000_000, rateHz: 2_048_000, gainDb: 33.8, ppm: 12, biasTee: true } as Source;
const ATTIC = { ...newDongle(), name: "Attic", serial: "00000102", centerHz: 856_000_000, gainDb: 40.2, ppm: -3 } as Source;
const AIRSPY = { serial: "735863DC2F650AE3", gainStep: 18, packing: false };

const sent: ToRecorder[] = [];
transport.send = (m) => void sent.push(m);
/** The recorder's config version. */
let version = 0;

const settled = () => new Promise((r) => setTimeout(r, 400));

/** A recorder whose config has `sources` (after any edit of the test before has been sent). */
async function connect(sources: Source[]): Promise<void> {
  await settled();
  const c = defaultConfig();
  c.sources = structuredClone(sources);
  sent.length = 0;
  transport.onConnection(true);
  // As a page opened afresh: no card keys carried over from the test before (keepCards matches sources by place).
  transport.onMessage({ type: "config", config: { ...structuredClone(c), sources: [] }, version: ++version });
  transport.onMessage({ type: "config", config: c, version: ++version });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["drivers"] });
}

/** The edits made, autosaved: sent once they settle, saved by the recorder as its next version, and told to every browser, this one too. */
async function autosave(): Promise<void> {
  await settled();
  const edit = sent.filter((m) => m.type === "setConfig").pop();
  assert.ok(edit && edit.type === "setConfig", "the edit was sent");
  sent.length = 0;
  transport.onMessage({ type: "configSaved", version: ++version });
  transport.onMessage({ type: "config", config: structuredClone(edit.config), version });
}

const kind = (i: number, k: Source["type"]) => updateConfig((x) => setSourceKind(x, i, k));
const edit = (i: number, patch: Record<string, unknown>) => updateConfig((x) => void Object.assign(x.sources[i], patch));
/** The sources' cards shown, as Setup → Radios renders them (each keeps a key it has; a new one gets `src:<its place>`). */
const shown = () => snapshot().config!.sources.forEach((x, i, all) => cardKey(x, `src:${i}`, all));
/** Source `i`'s card key. */
const card = (i: number) => (snapshot().config!.sources[i] as unknown as Record<string, unknown>)._card;
/** Source `i` as the recorder would get it (no card key). */
const bare = (i: number) => JSON.parse(JSON.stringify(snapshot().config!.sources[i], (k, v) => (k === "_card" ? undefined : v)));

test("a source switched to another kind and back has its settings again, at the frequency it has now (#261)", async () => {
  await connect([ROOF]);
  kind(0, "airspy");
  assert.deepEqual(bare(0), { ...newAirspy(), centerHz: 851_000_000 }, "a kind it hasn't been: that kind's defaults, at its frequency");
  edit(0, { ...AIRSPY, centerHz: 852_000_000 });
  kind(0, "rtlsdr");
  assert.deepEqual(bare(0), { ...ROOF, centerHz: 852_000_000 }, "its RTL-SDR settings again, at the frequency it has now");
  kind(0, "airspy");
  assert.deepEqual(bare(0), { ...newAirspy(), ...AIRSPY, centerHz: 852_000_000 }, "and its Airspy's");
  kind(0, "hackrf");
  assert.deepEqual(bare(0), { ...SOURCE_KINDS.hackrf.fresh(), centerHz: 852_000_000 }, "a kind it hasn't been: that kind's defaults");
});

test("picking the kind a source already is keeps its settings", async () => {
  await connect([ROOF]);
  kind(0, "rtlsdr");
  assert.deepEqual(bare(0), ROOF);
});

test("a source's settings as another kind outlast the edit's autosave and the recorder's copy coming back", async () => {
  await connect([ROOF]);
  kind(0, "airspy");
  await autosave();
  assert.deepEqual(bare(0), { ...newAirspy(), centerHz: 851_000_000 }, "saved as an Airspy: the config has no RTL-SDR settings now");
  kind(0, "rtlsdr");
  assert.deepEqual(bare(0), ROOF);
});

test("each source has its own, and they go with it when a source before it is removed", async () => {
  await connect([ROOF, ATTIC]);
  kind(0, "airspy");
  kind(1, "airspy");
  kind(0, "rtlsdr");
  assert.deepEqual(bare(0), ROOF);
  kind(0, "airspy");
  updateConfig((x) => void x.sources.splice(0, 1));
  kind(0, "rtlsdr");
  assert.deepEqual(bare(0), ATTIC, "the Attic's, now the first source");
});

test("a source removed takes its settings with it: one added in its place starts from defaults", async () => {
  await connect([ROOF, ATTIC]);
  kind(1, "airspy");
  edit(1, AIRSPY);
  kind(1, "rtlsdr");
  updateConfig((x) => void x.sources.splice(1, 1));
  updateConfig((x) => void x.sources.push({ ...newDongle(), serial: "00000103" } as Source));
  kind(1, "airspy");
  assert.deepEqual(bare(1), newAirspy(), "not the removed Attic's Airspy");
});

test("a setup imported in place of this one: its radios start from defaults, not the settings of those they replaced", async () => {
  await connect([ROOF]);
  kind(0, "airspy");
  edit(0, AIRSPY);
  kind(0, "rtlsdr");
  shown();
  assert.equal(card(0), "src:0", "the Roof's card");
  // Import → replace (not add to): another dongle in the Roof's place, applied as the import dialog does.
  const tr = JSON.stringify({ sources: [{ device: "rtl=00000105", center: 853_000_000, rate: 2_400_000, gain: 30 }], systems: [] });
  const { config } = importTrunkRecorderConfig(tr, snapshot().config!, {}, false);
  updateConfig((x) => void Object.assign(x, config));
  const imported = bare(0);
  assert.equal(imported.serial, "00000105", "the imported dongle");
  shown();
  assert.equal(card(0), "src:0", "its card: the key the Roof's had");
  kind(0, "airspy");
  assert.deepEqual(bare(0), { ...newAirspy(), centerHz: imported.centerHz }, "not the Roof's Airspy");
});

test("radios picked again in the setup guide: one dropped takes its settings with it, one kept keeps them", async () => {
  await connect([ROOF, ATTIC]);
  for (const i of [0, 1]) {
    kind(i, "airspy");
    edit(i, { ...AIRSPY, serial: `00000000000000A${i}` });
    kind(i, "rtlsdr");
  }
  shown();
  assert.deepEqual([card(0), card(1)], ["src:0", "src:1"], "the Roof's and the Attic's cards");
  // The guide's radio list, as its Use does: the Roof unticked, a new dongle first, the Attic kept (biasTee as ticked).
  updateConfig((x) => void (x.sources = [{ ...newDongle(), serial: "00000106" } as Source, { ...x.sources[1], biasTee: true } as Source]));
  shown();
  assert.deepEqual([card(0), card(1)], ["src:0", "src:1"], "the new dongle's card: the key the Roof's had");
  kind(0, "airspy");
  assert.deepEqual(bare(0), newAirspy(), "the new dongle: not the Roof's Airspy");
  kind(1, "airspy");
  assert.deepEqual(bare(1), { ...newAirspy(), ...AIRSPY, serial: "00000000000000A1", centerHz: 856_000_000 }, "the Attic's own Airspy");
});

test("a change to the config from elsewhere forgets them: its sources may not be the ones they were", async () => {
  await connect([ROOF]);
  kind(0, "airspy");
  await autosave();
  // Another browser puts another Airspy in its place.
  const other = defaultConfig();
  other.sources = [{ ...newAirspy(), serial: "0000000000000BEE", centerHz: 860_000_000 } as Source];
  transport.onMessage({ type: "config", config: other, version: ++version });
  kind(0, "rtlsdr");
  assert.deepEqual(bare(0), { ...newDongle(), centerHz: 860_000_000 }, "not the Roof's RTL-SDR settings");
});

test("an edit refused because the config changed elsewhere meanwhile forgets them too", async () => {
  await connect([ROOF]);
  kind(0, "airspy");
  // Another browser saves first; this one's edit is refused, and the config is the recorder's again.
  const other = defaultConfig();
  other.sources = [{ ...newAirspy(), serial: "0000000000000BEE", centerHz: 860_000_000 } as Source];
  transport.onMessage({ type: "config", config: other, version: ++version });
  await settled();
  assert.ok(sent.some((m) => m.type === "setConfig"), "the edit was sent");
  transport.onMessage({ type: "configSaved", version, error: "The config was changed elsewhere meanwhile" });
  assert.equal(bare(0).serial, "0000000000000BEE", "the other browser's Airspy");
  kind(0, "rtlsdr");
  assert.deepEqual(bare(0), { ...newDongle(), centerHz: 860_000_000 }, "not the Roof's RTL-SDR settings");
});
