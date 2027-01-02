// Keep scanning (Survey.tsx): a scan that goes on till it's stopped, and says which pass it is on. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig } from "./config.ts";
import { lookFor, snapshot, start, startSurvey, transport } from "./controller.ts";
import type { SurveyState, ToRecorder } from "./protocol.ts";
import { SurveyPanel } from "./Survey.tsx";

const text = (h: string) => h.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
const sent: ToRecorder[] = [];
const page = () => text(renderToString(<SurveyPanel c={snapshot().config!} />));

function connect(survey: SurveyState): void {
  transport.send = (m) => void sent.push(m);
  transport.onConnection(true);
  start();
  transport.onMessage({ type: "config", config: defaultConfig(), version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [{ id: "uhf", label: "UHF", loHz: 450e6, hiHz: 470e6, defaultOn: true }], capabilities: [] });
  transport.onMessage({ type: "survey", ...survey });
}
const scanning = (pass: number | null, hops = 5): SurveyState => ({ stage: "scanning", source: 0, message: "", error: null, progress: { hop: 2, hops, band: { id: "uhf", loHz: 450e6, hiHz: 470e6 }, centerHz: 453e6, pass }, candidates: [], monitor: null, suggest: null });

test("a scan can be kept going, but not one that looks for a system", () => {
  connect({ stage: "idle" });
  assert.match(page(), /Scan Keep scanning/);
  lookFor({ name: "x", type: "p25", sites: [{ label: "a", freqsHz: [851e6], index: 0, expect: {} }] } as unknown as Parameters<typeof lookFor>[0]);
  assert.doesNotMatch(page(), /Keep scanning/);
  lookFor(null);
  startSurvey(0, { bands: ["uhf"] }, false, { repeat: true });
  assert.deepEqual(sent.at(-1), { type: "surveyStart", source: 0, bands: ["uhf"], findGain: false, repeat: true });
  startSurvey(0, { bands: ["uhf"] }, false);
  assert.ok(!("repeat" in sent.at(-1)!));
});

test("the pass is said where there are passes", () => {
  connect(scanning(3));
  assert.match(page(), /Pass 3 · Step 2 ?\/ ?5/);
  connect(scanning(null));
  assert.doesNotMatch(page(), /Pass/);
  // One the radio takes in whole: it stays there.
  connect(scanning(1, 1));
  assert.doesNotMatch(page(), /Pass/);
});
