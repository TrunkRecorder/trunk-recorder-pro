// Setup → Recording offers the Mac app's icon (server.macIcon) only when the recorder is the Mac
// app (the `macIcon` capability), at the menu bar unless set. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { Setup } from "./Setup.tsx";
import { defaultConfig } from "./config.ts";
import { setSetupTab, transport } from "./controller.ts";
import type { Capability, Config } from "./protocol.ts";

function recordingTab(capabilities: Capability[], macIcon?: Config["server"]["macIcon"]): string {
  const config = defaultConfig();
  config.server.macIcon = macIcon;
  transport.onConnection(true);
  transport.onMessage({ type: "config", config, version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "macos", api: 1, access: "control", surveyBands: [], capabilities });
  setSetupTab("recording");
  return renderToString(<Setup />);
}

test("The Mac app's icon is a setting of the Mac app alone", () => {
  assert.doesNotMatch(recordingTab(["service"]), /Mac app/, "the command-line program has none");
  assert.match(recordingTab(["service", "macIcon"]), /<option value="menuBar" selected="">Menu bar<\/option>/);
  assert.match(recordingTab(["service", "macIcon"], "none"), /<option value="none" selected="">None<\/option>/);
});
