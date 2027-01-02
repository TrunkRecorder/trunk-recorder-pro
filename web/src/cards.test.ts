// Setup's card keys: each card stays its entry's as others come and go,
// and the keys never reach the recorder. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { defaultConfig, newConventional, newStream, newSystem } from "./config.ts";
import { cardKey, cardOf, chanKey, convKey, heldIn, keepCards, placeOf, siteKey, signalKey, srcKey, sysKey } from "./cards.ts";
import { snapshot, transport, updateConfig } from "./controller.ts";
import type { Channel, Config, FromRecorder, ToRecorder } from "./protocol.ts";

test("a card key follows its system when one before it is removed, and isn't sent", async () => {
  const c = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "alpha" }));
  c.systems.push(newSystem(c, { shortName: "beta" }));
  transport.onConnection(true);
  const greeting: FromRecorder[] = [
    { type: "config", config: c, version: 1 },
    { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] },
  ];
  for (const m of greeting) transport.onMessage(m);
  const key = (i: number) => cardKey(snapshot().config!.systems[i], `sys:${snapshot().config!.systems[i].shortName}`, snapshot().config!.systems);
  const beta = key(1);
  const sent: ToRecorder[] = [];
  const send = transport.send.bind(transport);
  transport.send = (m) => void sent.push(m);
  try {
    updateConfig((x) => void x.systems.splice(0, 1));
    assert.equal(snapshot().config!.systems[0].shortName, "beta");
    assert.equal(key(0), beta, "beta's card is still beta's");
    await new Promise((r) => setTimeout(r, 400));
    const save = sent.find((m) => m.type === "setConfig");
    assert.ok(save, "the edit was sent");
    assert.ok(!JSON.stringify(save).includes("_card"), "without card keys");
  } finally {
    transport.send = send;
  }
});

test("a card keeps its key when the recorder's copy of a rename comes back after the save is answered", async () => {
  const c = defaultConfig();
  c.conventional.push(newConventional(c, { shortName: "fire", channels: [{ freqHz: 154430000, mode: "fm", name: "", enabled: true }] }));
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: c, version: 1 });
  const conv = () => snapshot().config!.conventional;
  const key = () => cardKey(conv()[conv().length - 1], `conv:${conv()[conv().length - 1].shortName}`, conv());
  const before = key();
  const sent: ToRecorder[] = [];
  const send = transport.send.bind(transport);
  transport.send = (m) => void sent.push(m);
  try {
    updateConfig((x) => void (x.conventional[x.conventional.length - 1].shortName = "fire2"));
    await new Promise((r) => setTimeout(r, 400));
    const save = sent.find((m) => m.type === "setConfig");
    assert.ok(save && save.type === "setConfig");
    // The answer, then the recorder's copy (no card keys), as a pause in typing brings them.
    transport.onMessage({ type: "configSaved", version: 2 });
    transport.onMessage({ type: "config", config: save.config, version: 2 });
    assert.equal(conv()[conv().length - 1].shortName, "fire2");
    assert.equal(key(), before, "the card is still its own: it stays open");
  } finally {
    transport.send = send;
  }
});

/** Every kind of entry the config lists, three of each, numbered as the recorder does (`n`: its first number). */
function threes(numbered: boolean): Config {
  const c = defaultConfig();
  const id = (n: number) => (numbered ? { id: n } : {});
  c.sources = [1, 2, 3].map((n) => ({ ...newStream(`http://s/${n}`), ...id(n) }));
  for (const n of [1, 2, 3]) c.systems.push(newSystem(c, { shortName: `sys${n}`, ...id(n) }));
  c.systems[0].sites = [1, 2, 3].map((n) => ({ ...structuredClone(c.systems[0].sites[0]), name: `site${n}`, ...id(n) }));
  for (const n of [1, 2, 3]) c.conventional.push(newConventional(c, { shortName: `conv${n}`, ...id(n + 3), channels: [1, 2, 3].map((k): Channel => ({ freqHz: 154e6, mode: "fm", name: `row${k}`, enabled: true })) }));
  c.systems[0].signals = [1, 2, 3].map((n) => ({ id: `sig${n}`, pattern: "two_tone" }));
  return c;
}
const LISTS: Record<string, (c: Config) => { id?: unknown }[]> = {
  sources: (c) => c.sources,
  systems: (c) => c.systems,
  sites: (c) => c.systems[0].sites,
  conventional: (c) => c.conventional,
  channels: (c) => c.conventional[0].channels as { id?: unknown }[],
  signals: (c) => c.systems[0].signals!,
};
function keyed(c: Config): Config {
  c.sources.forEach(srcKey);
  c.systems.forEach(sysKey);
  c.systems.forEach((s) => (s.sites.forEach((x) => siteKey(s, x)), s.signals?.forEach(signalKey)));
  c.conventional.forEach(convKey);
  c.conventional.forEach((v) => v.channels.forEach((x, i) => chanKey(v, x, i)));
  return c;
}

test("what an entry is held by is still its own, wherever another browser's edit put it, and nobody's once it's gone", () => {
  for (const [name, list] of Object.entries(LISTS)) {
    const numbered = threes(true);
    const prev = keyed(structuredClone(numbered));
    const [a, b, c3] = list(prev).map((x) => cardOf(x)!);
    assert.equal(new Set([a, b, c3]).size, 3, name);
    const after = (edit: (all: { id?: unknown }[]) => void) => {
      const next = structuredClone(numbered);
      edit(list(next));
      return list(keyed(keepCards(next, prev)));
    };
    const third = list(numbered)[2];
    // The one before it removed; one put before it; the order changed.
    let now = after((x) => void x.shift());
    assert.deepEqual([a, b, c3].map((k) => placeOf(now, k)), [-1, 0, 1], `${name}: removed`);
    now = after((x) => void x.unshift({ ...structuredClone(third), id: name === "signals" ? "new" : 99, ...(name === "channels" ? { freqHz: 155e6 } : {}), ...(["systems", "conventional"].includes(name) ? { shortName: "new" } : {}) }));
    assert.deepEqual([a, b, c3].map((k) => placeOf(now, k)), [1, 2, 3], `${name}: added`);
    now = after((x) => void x.reverse());
    assert.deepEqual([a, b, c3].map((k) => placeOf(now, k)), [2, 1, 0], `${name}: reordered`);
    // Its key isn't given to one that comes after it.
    const gone = structuredClone(numbered);
    list(gone).splice(1, 1);
    const without = keyed(keepCards(gone, prev));
    const back = structuredClone(numbered);
    assert.equal(heldIn(list(keyed(keepCards(back, without))), b), undefined, `${name}: gone`);
  }
});

test("an entry the recorder hasn't numbered yet keeps its card when it is, and one edited in place stays itself", () => {
  const prev = keyed(threes(false));
  const saved = keepCards(threes(true), prev);
  for (const [name, list] of Object.entries(LISTS)) assert.deepEqual(list(saved).map(cardOf), list(prev).map(cardOf), name);
  const next = threes(true);
  next.conventional[0].channels[1] = { ...next.conventional[0].channels[1], freqHz: 155e6, name: "" };
  assert.equal(cardOf(keepCards(next, saved).conventional[0].channels[1]), cardOf(saved.conventional[0].channels[1]));
});
