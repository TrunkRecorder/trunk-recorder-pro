// How digital voice sounds (recording.vocoder, recording.quietDb): under Advanced on the Recording tab for
// every system, and in each system's card for its own. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { Setup } from "./Setup.tsx";
import { defaultConfig, newSystem } from "./config.ts";
import { setSetupTab, transport, type SetupTab } from "./controller.ts";
import type { Capability, Config } from "./protocol.ts";

function shown(tab: SetupTab, change: (c: Config) => void = () => {}, capabilities: Capability[] = ["service"]): string {
  const config = defaultConfig();
  change(config);
  transport.onConnection(true);
  transport.onMessage({ type: "config", config, version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "linux", api: 1, access: "control", surveyBands: [], capabilities });
  setSetupTab(tab);
  return renderToString(<Setup />);
}

test("The voice decoder and quieter pauses are under Advanced, in the browser too", () => {
  for (const can of [["service"], []] as Capability[][]) {
    const html = shown("recording", undefined, can);
    const advanced = html.slice(html.indexOf(">Advanced<"));
    assert.match(advanced, /Digital voice/);
    for (const name of ["Standard", "Radio-like", "Enhanced", "mbelib"]) assert.match(advanced, new RegExp(`<option[^>]*>${name}</option>`));
    assert.match(advanced, /<option value="standard" selected="">/);
    assert.match(advanced, /aria-label="Quieter pauses[^"]*"[^>]*value="12"/);
    assert.equal(html.split("Voice decoder").length, 2, "in one place");
  }
  assert.match(shown("recording", (c) => (c.recording.vocoder = "radio")), /<option value="radio" selected="">Radio-like</);
});

test("A system's own sound says so, and what it is", () => {
  const html = shown("systems", (c) => {
    c.systems.push({ ...newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_012_500] }), recording: { vocoder: "enhanced", quietDb: 0 } });
  });
  assert.match(html, /<b class="fold-name">Digital voice<\/b><span class="chip accent">2(<!-- -->)? changed</);
  assert.match(html, /<option value="enhanced" selected="">/);
});
