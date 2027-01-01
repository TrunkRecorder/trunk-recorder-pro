// Setup as a tab shows it, and a choice in it, for the tests of its rules.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { renderToString } from "react-dom/server";
import { Setup } from "./Setup.tsx";
import { defaultConfig, newSystem } from "./config.ts";
import { setSetupTab, transport, type SetupTab } from "./controller.ts";
import type { Capability, Config, RecordingOverride, System } from "./protocol.ts";

export function shown(tab: SetupTab, change: (c: Config) => void = () => {}, capabilities: Capability[] = ["service"]): string {
  const config = defaultConfig();
  change(config);
  transport.onConnection(true);
  transport.onMessage({ type: "config", config, version: 1 });
  transport.onMessage({ type: "hello", version: "test", platform: "linux", api: 1, access: "control", surveyBands: [], capabilities });
  setSetupTab(tab);
  return renderToString(<Setup />);
}

/** A system's card, its own rules `recording`. */
export const card = (type: System["type"], recording: RecordingOverride) =>
  shown("systems", (c) => void c.systems.push({ ...newSystem(c, { type, shortName: "dcfd", controlChannelsHz: [851_012_500] }), recording }));

/** The choice labelled `label`: its options, the one picked, and whether it's greyed out. */
export function choice(html: string, label: string) {
  const at = html.indexOf(label);
  assert.ok(at >= 0, label);
  const select = html.slice(at).match(/<select.*?<\/select>/)![0];
  return {
    options: [...select.matchAll(/<option[^>]*>(.*?)<\/option>/g)].map((m) => m[1].replaceAll("<!-- -->", "")),
    picked: select.match(/<option value="([^"]*)" selected/)?.[1],
    off: /^<select[^>]* disabled/.test(select),
  };
}
