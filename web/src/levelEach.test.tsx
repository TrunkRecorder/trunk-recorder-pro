// What is levelled by itself (recording.normalizeBy): beside Even out loudness on the Recording tab, and in each
// system's card for its own. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { Setup } from "./Setup.tsx";
import { defaultConfig, newSystem } from "./config.ts";
import { setSetupTab, transport, type SetupTab } from "./controller.ts";
import type { Config } from "./protocol.ts";

/** The choice as `tab` shows it: its options, the one picked, and whether it can be changed. */
function shown(tab: SetupTab, change: (c: Config) => void = () => {}) {
  const config = defaultConfig();
  change(config);
  transport.onConnection(true);
  transport.onMessage({ type: "config", config, version: 1 });
  setSetupTab(tab);
  const html = renderToString(<Setup />);
  const select = html.slice(html.indexOf("Level each")).match(/<select.*?<\/select>/)![0];
  return {
    options: [...select.matchAll(/<option[^>]*>(.*?)<\/option>/g)].map((m) => m[1].replaceAll("<!-- -->", "")),
    picked: select.match(/<option value="([^"]*)" selected/)?.[1],
    off: /^<select[^>]* disabled/.test(select),
  };
}

test("Calls are levelled whole unless each transmission is asked for", () => {
  assert.deepEqual(shown("recording"), { options: ["Call", "Transmission"], picked: "call", off: false });
  assert.equal(shown("recording", (c) => (c.recording.normalizeBy = "transmission")).picked, "transmission");
});

test("With loudness not evened out, there's nothing to choose", () => {
  assert.equal(shown("recording", (c) => (c.recording.normalizeAudio = false)).off, true);
});

test("A system follows the Recording tab or has its own", () => {
  const card = (recording: Config["systems"][number]["recording"]) =>
    shown("systems", (c) => void c.systems.push({ ...newSystem(c, { type: "p25", shortName: "dcfd", controlChannelsHz: [851_012_500] }), recording }));
  assert.deepEqual(card({}), { options: ["As Recording (Call)", "Call", "Transmission"], picked: "", off: false });
  assert.equal(card({ normalizeBy: "transmission" }).picked, "transmission");
  assert.equal(card({ normalizeAudio: false }).off, true);
});
