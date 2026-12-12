// Find my system's TETRA carriers: one of a cell's other carriers is the system whose control
// channel is its main carrier (`tetra.mainHz`), and Add makes a TETRA system on the main carrier
// (Survey.tsx, controller.ts `addTetraSite`). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeSystem } from "./config.ts";
import { addTetraSite, snapshot, transport } from "./controller.ts";
import type { Config, SurveyCandidate } from "./protocol.ts";
import { SurveyPanel } from "./Survey.tsx";

const text = (h: string) => h.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");

const carrier = (freqHz: number, mainHz: number | null): SurveyCandidate => ({
  freqHz, correctedHz: freqHz, band: { id: "800", loHz: 851e6, hiHz: 869e6 }, snrDb: 30, widthHz: 25_000, kind: "tetra", label: "TETRA",
  frames: 10, good: 10, bad: 0, modulation: "π/4-DQPSK", identity: { site: 401 }, tetra: { mainHz },
});

function surveyed(c: Config, candidates: SurveyCandidate[]): string {
  transport.send = () => {};
  transport.onConnection(true);
  transport.onMessage({ type: "config", config: c, version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [{ id: "800", label: "800 MHz", loHz: 851e6, hiHz: 869e6, defaultOn: true }], capabilities: [] });
  transport.onMessage({ type: "survey", stage: "done", source: 0, message: "", error: null, progress: null, monitor: null, suggest: null, candidates });
  return text(renderToString(<SurveyPanel c={snapshot().config!} />));
}

test("TETRA: another carrier of a cell set up is in its system, by the main carrier; one of another cell is offered", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "metro", type: "tetra", controlChannelsHz: [858_562_500] })];
  const html = surveyed(c, [carrier(858_062_500, 858_562_500), carrier(855_012_500, 855_512_500)]);
  assert.match(html, /858\.0625.*in metro/);
  assert.match(html, /855\.0125.*Add/);
});

test("TETRA: added, a system of its own on the main carrier, named by its location area", () => {
  transport.onMessage({ type: "config", config: defaultConfig(), version: 1 });
  assert.equal(addTetraSite(858_562_500, 401), "tetra-401");
  const sys = snapshot().config!.systems.at(-1)!;
  assert.equal(sys.type, "tetra");
  assert.deepEqual(sys.sites[0].controlChannelsHz, [858_562_500]);
});
