// The recorder's update on screen (UpdatePanel.tsx): the sidebar's badge, the panel it opens at each stage, the banner for
// what needs an answer or went wrong, and the screen while the recorder is away. The rules behind it: update.test.ts. `npm test`.
import "./testEnv.ts";
import { acted, click as press, later, mount } from "./testDom.ts";
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { App } from "./App.tsx";
import { defaultConfig } from "./config.ts";
import { dismissError, putUpdateAway, setView, snapshot, transport } from "./controller.ts";
import type { Capability, FromRecorder, Phase, PlatformInfo, ToRecorder, UpdateInstall, UpdateState } from "./protocol.ts";

const url = "https://github.com/TrunkRecorder/trunk-recorder-pro/releases/tag/v2.0.0";
const newer = (install?: UpdateInstall) => ({ version: "2.0.0", url, ...(install && { install }) });
const here: UpdateInstall = { kind: "here" };

/** The app greeted by a recorder on 1.0.0, with 2.0.0 out. */
async function greet(o: { capabilities?: Capability[]; install?: UpdateInstall; access?: "control" | "listen"; said?: UpdateState; phase?: Phase; none?: boolean } = {}): Promise<void> {
  const said = o.said ? [{ type: "update", ...o.said } as FromRecorder] : [];
  const platform = { container: null, update: o.none ? null : newer(o.install) } as PlatformInfo;
  const greeting = [
    { type: "state", phase: o.phase ?? "running", error: null, ended: false, restartNeeded: false },
    { type: "config", config: defaultConfig(), version: 1 },
    { type: "host", t: 1, values: {}, platform, problems: [] },
    ...said,
    { type: "hello", version: "1.0.0", platform: "test", startedAt: 1, api: 1, access: o.access ?? "control", surveyBands: [], capabilities: o.capabilities ?? ["update"] },
  ] as FromRecorder[];
  await drawn(() => {
    transport.onConnection(true);
    for (const m of greeting) transport.onMessage(m);
  });
}
/** Do `f`, and let the app draw what comes of it (it's told of what the recorder said once a frame). */
const drawn = (f: () => void) => (acted(f), later(20));
const say = (stage: UpdateState["stage"], more: Partial<UpdateState> = {}) => drawn(() => transport.onMessage({ type: "update", stage, version: "2.0.0", ...more }));
const click = (el: Element) => drawn(() => press(el));

// (A page that asks the recorder nothing.)
setView("events");
let sent: ToRecorder["type"][] = [];
transport.send = (m) => void (m.type === "installUpdate" && sent.push(m.type));
beforeEach(async () => {
  await drawn(() => {
    transport.onConnection(false, "lost");
    dismissError();
  });
  localStorage.removeItem("trp.updateSeen");
  sent = [];
});

const all = (at: HTMLElement, q: string) => [...at.querySelectorAll<HTMLElement>(q)];
const words = (at: HTMLElement, q: string) => all(at, q).map((e) => e.textContent).join(" | ");
const button = (at: HTMLElement, name: string) => all(at, "button").find((b) => b.textContent === name) as HTMLButtonElement;
/** The app, with the panel open. */
async function opened(o: Parameters<typeof greet>[0] = {}): Promise<HTMLElement> {
  await greet({ capabilities: ["update"], install: here, ...o });
  const { at } = mount(<App />);
  await click(at.querySelector(".badge.update")!);
  return at;
}

test("the sidebar says a newer release is out, and nothing when there's none", async () => {
  await greet({ none: true });
  const { at } = mount(<App />);
  assert.equal(words(at, ".badge.update"), "");
  await greet();
  assert.equal(words(at, ".badge.update"), "v2.0.0 available");
});

test("where the recorder can, the panel installs it: what that does, then each stage, closed and opened again too", async () => {
  const at = await opened();
  assert.match(words(at, ".modal"), /v2\.0\.0 is available.*runs v1\.0\.0\. v2\.0\.0 is downloaded and checked while recording goes on, then the calls in progress are saved and the recorder restarts on it\..*v1\.0\.0 is put back/);
  assert.equal(at.querySelector<HTMLAnchorElement>(".modal a")!.href, url);
  assert.equal(document.activeElement?.textContent, "Close", "Enter doesn't update by accident");
  // (There before the first stage, so a screen reader says that one too.)
  assert.equal(at.querySelector(".modal .install-stage")?.getAttribute("role"), "status");
  await click(button(at, "Update now"));
  assert.deepEqual(sent, ["installUpdate"]);
  assert.equal(button(at, "Update now").disabled, true, "asked once");
  for (const [stage, says] of [["finding", "Finding it…"], ["downloading", "Downloading…"], ["checking", "Checking it…"], ["trying", "Trying it…"]] as const) {
    await say(stage);
    assert.equal(words(at, ".modal .install-stage"), says);
    assert.equal(words(at, ".modal h3"), "Updating to v2.0.0");
    assert.equal(button(at, "Update now"), undefined);
  }
  assert.ok(at.querySelector(".modal")!.contains(document.activeElement), "Escape still closes it");
  await click(button(at, "Close"));
  assert.deepEqual([words(at, ".modal"), words(at, ".badge.update"), words(at, ".banner")], ["", "Updating…", ""]);
  await say("stopping");
  await click(at.querySelector(".badge.update")!);
  assert.match(words(at, ".modal"), /then the recorder restarts\..*Saving calls…/);
});

test("a page that connects halfway shows the stage it's at", async () => {
  const at = await opened({ said: { stage: "checking", version: "2.0.0" } });
  assert.equal(words(at, ".modal .install-stage"), "Checking it…");
});

test("not recording: nothing's said of calls in progress", async () => {
  assert.match(words(await opened({ phase: "idle" }), ".modal"), /is downloaded and checked, then the recorder restarts/);
});

test("refused: why, in the panel, and it can be asked again", async () => {
  const at = await opened();
  await click(button(at, "Update now"));
  await drawn(() => transport.onMessage({ type: "error", message: "The recorder is quitting." }));
  assert.equal(words(at, ".modal [role=alert]"), "The recorder is quitting.");
  assert.equal(button(at, "Update now").disabled, false);
});

test("ready with something to know first: said as it is, asked, and left at that until it's opened again", async () => {
  const findings = ["The plugin Pager won't work with it.", "2.0.0 starts the call store afresh."];
  await greet({ install: here, said: { stage: "ready", version: "2.0.0", findings } });
  const { at } = mount(<App />);
  assert.match(words(at, ".banner"), /The update to v2\.0\.0 is ready, with something to know first/);
  await click(button(at, "Show"));
  assert.deepEqual(all(at, ".modal li").map((e) => e.textContent), findings);
  await click(button(at, "Not now"));
  assert.deepEqual([words(at, ".modal"), words(at, ".banner"), sent], ["", "", []], "it waits in the recorder: no command puts it off");
  await click(at.querySelector(".badge.update")!);
  await click(button(at, "Update anyway"));
  assert.deepEqual(sent, ["installUpdate"]);
});

test("failed: why, trying again, and put away for good", async () => {
  await greet({ install: here, said: { stage: "failed", version: "2.0.0", message: "2.0.0 didn't work here, so 1.0.0 is back: no radio" } });
  const { at } = mount(<App />);
  assert.match(at.querySelector(".banner.bad[role=alert]")!.textContent!, /The update to v2\.0\.0 failed\. 2\.0\.0 didn't work here, so 1\.0\.0 is back: no radio/);
  await click(button(at, "Try again…"));
  assert.match(words(at, ".modal"), /The update to v2\.0\.0 failed.*no radio.*This recorder runs v1\.0\.0\./);
  await click(button(at, "Try again"));
  assert.deepEqual(sent, ["installUpdate"]);
  await say("finding");
  await say("failed", { message: "no network" });
  assert.match(words(at, ".modal"), /no network/);
  await click(button(at, "Close"));
  assert.equal(words(at, ".banner"), "", "seen in the panel");
  await drawn(() => transport.onConnection(false, "lost"));
  await greet({ install: here, said: { stage: "failed", version: "2.0.0", message: "no network" } });
  assert.equal(words(at, ".banner"), "", "not said again at each reconnect");
  assert.equal(words(at, ".badge.update"), "v2.0.0 available");
});

test("a recorder that can't: why, the command with where it's typed, and no button", async () => {
  for (const [install, says] of [
    [{ kind: "container", why: "It runs in Docker.", command: "docker compose pull && docker compose up -d" }, /It runs in Docker\.On the computer that runs Docker, in the folder with your docker-compose\.yml:docker compose pull && docker compose up -dCopy/],
    [{ kind: "folder", why: "It can't write to /opt.", command: "sudo trunk-pro update" }, /It can't write to \/opt\.In a terminal on the recorder's computer:sudo trunk-pro updateCopy/],
    [{ kind: "unofficial", why: "It wasn't built by the project." }, /It wasn't built by the project\.Release notes and downloads/],
  ] as [UpdateInstall, RegExp][]) {
    const at = await opened({ capabilities: [], install });
    assert.match(words(at, ".modal"), says);
    assert.match(words(at, ".modal"), /keeps your settings and recordings/);
    assert.deepEqual(all(at, ".modal button").map((b) => b.textContent), [...(install.command ? ["Copy"] : []), "Close"]);
    await click(button(at, "Close"));
  }
});

test("listen-only: that it's out and where, and nothing to press", async () => {
  // (It's told what the recorder can do all the same.)
  const at = await opened({ install: undefined, access: "listen" });
  assert.match(words(at, ".modal"), /v2\.0\.0 is available.*Release notes and downloads/);
  assert.deepEqual(all(at, ".modal button").map((b) => b.textContent), ["Close"]);
});

test("while the recorder is away: a screen of its own, read out, and the app again when the old version is back", async () => {
  await greet({ install: here });
  const { at } = mount(<App />);
  await say("restarting");
  await drawn(() => transport.onConnection(false, "update"));
  assert.equal(words(at, ".quit-screen h1"), "Updating to v2.0.0");
  assert.equal(document.activeElement, at.querySelector("h1"));
  assert.match(words(at, ".quit-screen [role=status]"), /Calls in progress were saved/);
  assert.doesNotMatch(at.textContent!, /has quit|Not connected/);
  await greet({ install: here, said: { stage: "failed", version: "2.0.0", message: "it stopped before it was ready" } });
  assert.equal(at.querySelector(".quit-screen"), null);
  assert.match(words(at, ".banner.bad"), /it stopped before it was ready/);
  await drawn(putUpdateAway);
  assert.equal(words(at, ".banner"), "");
  assert.equal(snapshot().updating, null);
});
