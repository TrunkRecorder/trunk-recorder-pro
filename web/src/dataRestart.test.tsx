// Setup → Data says beside a storage setting that it takes effect when Trunk Recorder Pro
// next starts while the saved value differs from the one the running store opened with
// (the recorder's `state.appRestart`, StorageSettings::waits_for_app_start), and not
// otherwise; Low-write's figures then read as what's to come. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { Setup } from "./Setup.tsx";
import { defaultConfig } from "./config.ts";
import { setSetupTab, transport } from "./controller.ts";
import type { FromRecorder, StoreSetting } from "./protocol.ts";

/** A recorder greeting this page with the config saved Low-write, and what of it waits for the app's next start. */
function connect(appRestart: StoreSetting[] | undefined): string {
  const config = defaultConfig();
  config.storage = { backend: "sqlite", retentionDays: 120, commitSeconds: 300, lowWrite: true };
  const greeting: FromRecorder[] = [
    { type: "state", phase: "idle", error: null, ended: false, restartNeeded: false, ...(appRestart ? { appRestart } : {}) },
    { type: "config", config, version: 1 },
    { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] },
  ];
  transport.onConnection(true);
  for (const m of greeting) transport.onMessage(m);
  setSetupTab("data");
  return renderToString(<Setup />);
}

const chips = (html: string) => html.match(/Next app start/g)?.length ?? 0;

test("A storage setting saved since the app started says it waits for the next app start, and only then", () => {
  const html = connect(["lowWrite", "retentionDays"]);
  // The chip beside Writes and beside Call history, Low-write's figures headed "From: Next app start", and Setup's own
  // (beside the search: on every tab).
  assert.equal(chips(html), 4, html);
  assert.match(html, /<dt>From<\/dt>/, "Low-write's figures say they're to come");
  assert.equal(chips(connect(undefined)), 0, "as the store opened: nothing waits");
  assert.equal(chips(connect([])), 0);
});
