// Setup → General: the version running (gone from the sidebar, which says only that a newer one
// is out), how often GitHub is asked (updates.check, weekly by default, saved as it's changed),
// the latest release with its notes, and in Docker the update agent: its setup steps while it
// isn't running, Install update beside the notes while it is and there's something newer, and
// "You are up to date!" when there isn't. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { App } from "./App.tsx";
import { defaultConfig } from "./config.ts";
import { setSetupTab, setView, snapshot, transport, updateConfig } from "./controller.ts";
import type { Config, EngineStatus, FromRecorder, PlatformInfo, UpdateAgent, UpdateStatus } from "./protocol.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");
const rail = (html: string) => text(/<aside class="rail">[\s\S]*?<\/aside>/.exec(html)?.[0] ?? "");

function hello(c: Config): void {
  const greeting: FromRecorder[] = [
    { type: "state", phase: "idle", error: null, ended: false, restartNeeded: false },
    { type: "config", config: c, version: 1 },
    { type: "history", entries: [], dropped: [] },
    { type: "hello", version: "0.6.3", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers", "plugins", "interfaces", "host", "keys", "history"] },
  ];
  transport.onConnection(true);
  for (const m of greeting) transport.onMessage(m);
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
}

/** The recorder's `host`, in `container` (or not), with `update`. */
function host(update: UpdateStatus, container: string | null = null): void {
  const platform = {
    os: "Linux", arch: "x86_64", host: "box", cores: 4, container, cpuLimitCores: null, memTotal: 8e9, uptimeS: 60, disks: [], probes: [], perCore: null, interfaces: null, unavailable: [],
    clock: { warnMs: 250, os: null, service: null, driftMs: null, radio: [], server: null, measured: null, error: null, problem: null, check: null }, update,
  } as PlatformInfo;
  transport.onMessage({ type: "host", t: Date.now() / 1000, values: {}, platform, problems: [] });
}

const latest = (version: string) => ({ version, url: `https://github.com/TrunkRecorder/trunk-recorder-pro/releases/tag/v${version}`, publishedAt: 1_764_700_000 });
const newer: UpdateStatus = { latest: latest("0.7.0"), available: true, checkedAt: 1_764_900_000, checking: false, error: null };
const same: UpdateStatus = { ...newer, latest: latest("0.6.3"), available: false };
const agent: UpdateAgent = { connected: true, image: "robotastic/trunk-recorder-pro:latest", blocked: null, installing: null, last: null };

function general(): string {
  setSetupTab("general");
  setView("setup");
  return renderToString(<App />);
}

test("General: the first tab, with the version; the sidebar says only that a newer one is out", () => {
  hello(defaultConfig());
  host(same);
  const html = general();
  assert.match(html, /role="tablist"[^>]*><button[^>]*aria-selected="true"[^>]*>(<svg[\s\S]*?<\/svg>)?<span>General<\/span>/, "first, and showing");
  assert.match(text(html), /System Version v0\.6\.3/);
  assert.doesNotMatch(rail(html), /0\.6\.3/, "no version in the sidebar");
  host(newer);
  assert.match(rail(renderToString(<App />)), /v0\.7\.0 available/);
});

test("General: how often to check is weekly by default, saved as it's changed, with when it last checked", () => {
  hello(defaultConfig());
  host(same);
  const html = general();
  assert.match(html, /aria-label="Check for updates"[\s\S]*?<option value="weekly" selected="">Weekly<\/option>/);
  assert.match(text(html), /Daily Weekly Monthly Manually Check now Last checked /);
  updateConfig((c) => void (c.updates = { check: "manual" }));
  assert.equal(snapshot().config!.updates!.check, "manual");
  assert.match(general(), /<option value="manual" selected="">Manually<\/option>/);
  host({ ...same, checkedAt: null, checking: true });
  assert.match(text(general()), /Checking…/);
});

test("General: up to date, or a newer release's notes, and Install update only with the agent running in Docker", () => {
  hello(defaultConfig());
  host(same);
  let page = text(general());
  assert.match(page, /Current release v0\.6\.3 You are up to date!/);
  assert.doesNotMatch(page, /Update agent/, "not in Docker: no agent");
  host(newer);
  let html = general();
  assert.match(html, /href="https:\/\/github\.com\/TrunkRecorder\/trunk-recorder-pro\/releases\/tag\/v0\.7\.0"[^>]*>Release notes/);
  assert.doesNotMatch(html, /Install update/, "not in Docker");
  host({ ...newer, agent: null }, "docker");
  page = text(general());
  assert.match(page, /Update agent The update agent isn't running/);
  assert.doesNotMatch(page, /Install update/);
  host({ ...newer, agent }, "docker");
  html = general();
  assert.match(text(html), /Release notes Install update/);
  assert.match(text(html), /Update agent Update agent connected/);
  assert.match(text(html), /Docker image robotastic\/trunk-recorder-pro:latest/);
  host({ ...newer, agent: { ...agent, blocked: "The recorder runs robotastic/trunk-recorder-pro:0.6.3, pinned to 0.6.3" } }, "docker");
  html = general();
  assert.match(html, /<button class="btn primary" disabled=""[^>]*>Install update/, "pinned: can't");
  assert.match(text(html), /pinned to 0\.6\.3/);
  host({ ...same, agent }, "docker");
  page = text(general());
  assert.match(page, /You are up to date!/);
  assert.doesNotMatch(page, /Install update|Release notes/);
});
