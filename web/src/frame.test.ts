// Redraws come at most once a frame, however many messages the recorder sends
// (#449: a week's system page re-rendered for each, fell behind, and its
// connection was taken as stale and reconnected over and over). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { createElement } from "react";
import { snapshot, subscribe, transport, updateConfig } from "./controller.ts";
import { defaultConfig } from "./config.ts";
import { HeatStrip } from "./charts.tsx";
import type { FromRecorder } from "./protocol.ts";

const frame = () => new Promise((r) => setTimeout(r, 20));

test("a burst of messages is in the state at once, and the pages are told once", async () => {
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: defaultConfig(), version: 1 });
  await frame();
  let told = 0;
  const off = subscribe(() => told++);
  try {
    // A greeting's events: a thousand messages, each its own task in a browser.
    for (let i = 0; i < 1000; i++) transport.onMessage({ type: "monitorEvent", kind: "tgFirstSeen", t: 1000 + i, level: "info", system: "x", talkgroup: i, alphaTag: "" } as FromRecorder);
    assert.equal(snapshot().events.length, 500, "taken in as they came (heard ones: the newest 500 kept)");
    assert.equal(told, 0, "not yet drawn");
    await frame();
    assert.equal(told, 1, "drawn once for all of them");
  } finally {
    off();
  }
});

test("what the user does is drawn at once", async () => {
  let told = 0;
  const off = subscribe(() => told++);
  try {
    updateConfig((c) => void (c.recording.captureDir = "/tmp/x"));
    assert.equal(told, 1);
    await frame();
    assert.equal(told, 1, "and not again for it");
  } finally {
    off();
  }
});

test("an hour strip is one canvas, not an element a cell", () => {
  const week = Array.from({ length: 168 }, (_, i) => i % 5);
  const html = renderToString(createElement(HeatStrip, { v: week, title: (i: number) => `${i}: ${week[i]} calls` }));
  assert.equal((html.match(/<canvas/g) ?? []).length, 1);
  assert.equal((html.match(/<span/g) ?? []).length, 0, html.slice(0, 200));
});
