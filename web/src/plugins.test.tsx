// Setup's Plugins tab as rendered (react-dom/server): each plugin's card, its
// copies and its settings for each system; each can be taken again from where
// it came, and uninstalled. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, newSystem } from "./config.ts";
import { transport } from "./controller.ts";
import { PluginSetupPanel, SystemCallPath } from "./Plugins.tsx";
import { PluginHealthPage } from "./dash/PluginHealth.tsx";
import { systemTarget } from "./todo.ts";
import type { Config, PluginCopy, PluginCopyRuntime, PluginInfo, PluginManifest, PluginNeed, PluginSetup } from "./protocol.ts";

/** A plugin with one copy (number 1). */
const one = (enabled: boolean, more: Partial<PluginCopy> = {}): PluginSetup => ({ nextCopyId: 2, copies: [{ id: 1, enabled, ...more }] });

/** A copy's runtime, idle: with what the recorder says it needs. */
const copyOf = (copy: number, more: Partial<PluginCopyRuntime> = {}): PluginCopyRuntime => ({ copy, state: "off", message: "", ok: 0, skipped: 0, declined: 0, failed: 0, unreported: 0, lastFailure: "", needs: [], live: false, ...more });
/** What each system (by id) leaves empty: a System ID. */
const systemId = (...systems: number[]): PluginNeed[] => (systems.length ? [{ key: "systemId", title: "System ID", perSystem: true, systems }] : []);

const plugin = (id: string, more: Partial<PluginInfo>): PluginInfo => ({
  id, path: `/plugins/${id}/${id}`, custom: false, problem: null,
  manifest: { id, name: id, version: "1.0.0", description: "", api: 1, subscribe: [], audio_formats: [] },
  runtime: { state: "off", message: "", ok: 0, skipped: 0, declined: 0, failed: 0, lastFailure: "", needs: [], log: [] },
  ...more,
});

test("Plugins: a build of the user's own and one from GitHub can be reinstalled; each is uninstalled", () => {
  transport.onMessage({ type: "config", config: defaultConfig(), version: 1 });
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [plugin("mine", { custom: true, path: "/src/mine" }), plugin("theirs", { unlistedFrom: "someone/theirs" })] });
  const html = renderToString(<PluginSetupPanel />);
  assert.equal((html.match(/>Reinstall</g) ?? []).length, 2, html);
  assert.equal((html.match(/>Uninstall</g) ?? []).length, 2);
  assert.ok(!html.includes(">Remove<"));
});

test("Plugins: a plugin's notices show under its status, the one its status already says once", () => {
  const c = defaultConfig();
  c.plugins = { up: one(true) };
  transport.onMessage({ type: "config", config: c, version: 1 });
  const notices = [{ state: "warning" as const, message: "System 77 is uploading 2 sites." }, { state: "error" as const, message: "Key refused." }];
  const runtime = { state: "error" as const, message: "Key refused.", ok: 0, skipped: 0, declined: 0, failed: 0, lastFailure: "", needs: [], log: [], notices };
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [plugin("up", { runtime })] });
  const page = renderToString(<PluginSetupPanel />);
  assert.match(page, /plugin-notice warn-text">System 77 is uploading 2 sites\.</);
  assert.equal((page.match(/Key refused\./g) ?? []).length, 1, page);
});

test("Plugins: a plugin the recorder says needs setting up is shown so, by what it says, while it's on", () => {
  const c = defaultConfig();
  c.plugins = { up: one(true), idle: one(false) };
  transport.onMessage({ type: "config", config: c, version: 1 });
  const needy = (id: string) => plugin(id, { runtime: { state: "off", message: "", ok: 0, skipped: 0, declined: 0, failed: 0, lastFailure: "", needs: ["server"], log: [] } });
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [needy("up"), needy("idle"), plugin("fine", {})] });
  const page = renderToString(<PluginSetupPanel />).replace(/<!-- -->/g, "");
  assert.equal((page.match(/Needs setup/g) ?? []).length, 1, "the one that's on and needs it: not the one that's off, nor one that doesn't");
});

/** Rendered, without React's text markers. */
const html = (n: React.ReactElement) => renderToString(n).replace(/<!-- -->/g, "");

const SYSTEM_CONFIG = { type: "object", properties: { systemId: { type: "integer", title: "System ID" }, label: { type: "string", title: "Label" } }, required: ["systemId"] };

/** Two systems (ids 1 and 2) and an uploader with a server and an API key (one copy, on, unless `plugin` says otherwise);
 * `needs`: what the recorder says each copy, by number, needs. */
function uploaderSetup(more: Partial<PluginManifest> = {}, plugin: PluginSetup = one(true, { settings: { server: "https://a", apiKey: "k" } }), needs: Record<number, PluginNeed[]> = {}): Config {
  const c = defaultConfig();
  c.systems.push({ ...newSystem(c, { shortName: "east" }), id: 1 }, { ...newSystem(c, { shortName: "west" }), id: 2 });
  c.plugins = { up: plugin };
  const config = { type: "object", properties: { server: { type: "string", title: "Server", format: "uri" }, apiKey: { type: "string", title: "API key" }, label: { type: "string", title: "Label" } } };
  transport.onMessage({ type: "config", config: c, version: 1 });
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [plugin_("up", more, config, plugin.copies.map((k) => copyOf(k.id, { needs: needs[k.id] ?? [] })))] });
  return c;
}
const plugin_ = (id: string, more: Partial<PluginManifest>, config: object, copies: PluginCopyRuntime[]) =>
  plugin(id, { runtime: { ...plugin(id, {}).runtime, copies }, manifest: { id, name: "Up", version: "1.0.0", description: "", api: 1, subscribe: ["call.concluded"], audio_formats: [], config, ...more } as PluginManifest });

/** This browser's edits sent and saved, so the recorder's config is taken again. */
async function settle(): Promise<void> {
  await new Promise((r) => setTimeout(r, 350));
  transport.onMessage({ type: "configSaved", version: 1000 });
}

/** Two copies of Up: Home (copy 1, every system) and County (copy 3, east alone), each with its own server. */
const twoCopies = (): PluginSetup => ({
  nextCopyId: 4,
  copies: [
    { id: 1, name: "Home", enabled: true, settings: { server: "https://a" } },
    { id: 3, name: "County", enabled: true, settings: { server: "https://b" }, systemsOff: [2] },
  ],
});

test("Setup → Plugins: a copy is turned on and off system by system", () => {
  uploaderSetup({}, one(true, { settings: { server: "https://a" }, systemsOff: [2] }));
  const panel = html(<PluginSetupPanel />);
  assert.match(panel, /aria-label="Systems Up is on for"/);
  assert.match(panel, /aria-pressed="true"[^>]*>east</);
  assert.match(panel, /aria-pressed="false"[^>]*>west</);
});

test("Setup → Plugins: a plugin with two copies shows each by name, with its own systems and its own switch", () => {
  uploaderSetup({ system_config: SYSTEM_CONFIG } as Partial<PluginManifest>, twoCopies(), { 1: systemId(1, 2) });
  const panel = html(<PluginSetupPanel />);
  // Each copy folds to its name, how it stands and its server: open while it needs something (these systems' IDs).
  assert.match(panel, /<div class="fold fold-panel plugin-copy" id="need-plugin-up-1" data-card="plugcopy:up:1"><div class="fold-head"><button type="button" class="fold-toggle" aria-expanded="true"[^>]*><svg[^]*?<\/svg><b class="fold-name">Home<\/b><span class="plugin-state tone-warn">Needs setup<\/span><span class="fold-line mono">a<\/span><\/button>/);
  assert.match(panel, /<b class="fold-name">County<\/b>[^]*?<span class="fold-line mono">b<\/span><\/button>/);
  assert.match(panel, /class="chip ok">2\/2 on</, "the card's head counts, rather than a second switch");
  // Each copy's systems: Home both, County east alone.
  assert.match(panel, /aria-label="Systems Up · Home is on for"[^]*?aria-pressed="true"[^>]*>east<[^]*?aria-pressed="true"[^>]*>west</);
  assert.match(panel, /aria-label="Systems Up · County is on for"[^]*?aria-pressed="true"[^>]*>east<[^]*?aria-pressed="false"[^>]*>west</);
  // A section per system each is on for: Home's two, County's one.
  assert.match(panel, new RegExp(`id="need-${systemTarget("up", 1, "west")}"`));
  assert.match(panel, new RegExp(`id="need-${systemTarget("up", 3, "east")}"`));
  assert.doesNotMatch(panel, new RegExp(`id="need-${systemTarget("up", 3, "west")}"`));
  // Each copy's own settings form, and its menu.
  assert.match(panel, /id="pg-up-server"[^>]*value="https:\/\/a"/);
  assert.match(panel, /id="pg-up-3-server"[^>]*value="https:\/\/b"/);
  assert.equal((panel.match(/aria-label="Up · (Home|County): more"/g) ?? []).length, 2);
});

test("Setup → Plugins: a copy with nothing missing is folded to its name, state and server", () => {
  uploaderSetup({}, twoCopies());
  const panel = html(<PluginSetupPanel />);
  assert.match(panel, /<div class="fold fold-panel collapsed plugin-copy" id="need-plugin-up-1" data-card="plugcopy:up:1" data-collapsed="true"><div class="fold-head"><button type="button" class="fold-toggle" aria-expanded="false"[^>]*><svg[^]*?<\/svg><b class="fold-name">Home<\/b><span class="plugin-state tone-off">Runs while recording<\/span><span class="fold-line mono">a<\/span><\/button>/);
});

test("Setup → Plugins: a system missing what the plugin needs has its section open, saying what; one set up is folded with its values", () => {
  const c = uploaderSetup({ system_config: SYSTEM_CONFIG } as Partial<PluginManifest>, undefined, { 1: systemId(2) });
  c.systems[0].plugins = { up: { "1": { systemId: 12 } } };
  transport.onMessage({ type: "config", config: c, version: 2 });
  const panel = html(<PluginSetupPanel />);
  const section = (name: string) => new RegExp(`id="need-${systemTarget("up", 1, name)}"[^>]*><div class="fold-head"><button type="button" class="fold-toggle" aria-expanded="(true|false)"[^>]*><svg[^]*?</svg><span class="sys-dot"[^>]*></span><b class="fold-name">${name}</b><span class="([^"]+)">([^<]+)</span>`).exec(panel);
  const east = section("east");
  const west = section("west");
  assert.ok(east && west, panel);
  assert.deepEqual([east[1], east[2], east[3]], ["false", "fold-line", "System ID 12"]);
  assert.deepEqual([west[1], west[2], west[3]], ["true", "chip warn", "Needs System ID"]);
  // Nothing of its own per system, nothing changed: its System overrides, folded, say none.
  uploaderSetup({ system_overrides: ["label"] });
  assert.match(html(<PluginSetupPanel />), /class="fold fold-quiet collapsed plugin-override"[^]*?aria-expanded="false"[^]*?<span class="fold-name">System overrides<\/span><span class="fold-line">none<\/span>/);
});

test("A system's card says what happens to a call: its radio, what's kept, each copy it goes to (marked when it needs setup) and its delay", () => {
  const c = uploaderSetup({ system_config: SYSTEM_CONFIG } as Partial<PluginManifest>, twoCopies(), { 1: systemId(2), 3: systemId(1) });
  c.systems[0].plugins = { up: { "1": { systemId: 12 } } };
  c.pluginDelays = [{ plugins: ["up"], delayS: 600 }];
  transport.onMessage({ type: "config", config: c, version: 2 });
  const east = html(<SystemCallPath system={0} />);
  assert.match(east, /aria-label="What happens to a call on east"/);
  const said = east.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  assert.match(said, /Radio .* Recorded .* Sent to Up · Home 10 min ! Up · County 10 min/);
  assert.match(east, /class="chip" title="Up · Home: its settings for east"/);
  assert.match(east, /class="chip warn" title="Up · County: needs setup for east"/);
  // County is off for west: only Home there.
  const west = html(<SystemCallPath system={1} />);
  assert.match(west, /class="chip warn" title="Up · Home: needs setup for west"/);
  assert.doesNotMatch(west, /County/);
  transport.onMessage({ type: "state", phase: "idle", error: null, ended: false, restartNeeded: false });
});

test("Copies: added with the next number (named, off, for no system when it has a server), renamed, and removed with what named them", async () => {
  const { addPluginCopy, removePluginCopy, renamePluginCopy, snapshot, holdChange } = await import("./controller.ts");
  const c = uploaderSetup({ system_config: SYSTEM_CONFIG } as Partial<PluginManifest>, { nextCopyId: 3, copies: [{ id: 1, enabled: true, settings: { server: "https://a" } }] });
  c.systems[0].plugins = { up: { "1": { systemId: 12 } } };
  c.pluginDelays = [{ plugins: ["up"], delayS: 60 }];
  transport.onMessage({ type: "config", config: c, version: 2 });
  const n = addPluginCopy("up", "County", { firstName: "Home", systemsOff: [1, 2] });
  assert.equal(n, 3, "the next number: a removed copy's (2) isn't given again");
  let up = snapshot().config!.plugins!.up;
  assert.deepEqual(up.copies, [
    { id: 1, name: "Home", enabled: true, settings: { server: "https://a" } },
    { id: 3, name: "County", enabled: false, systemsOff: [1, 2] },
  ]);
  assert.equal(up.nextCopyId, 4);
  renamePluginCopy("up", 3, "  State ");
  assert.equal(snapshot().config!.plugins!.up.copies[1].name, "State");
  // Its settings for a system, a delay rule naming it alone and one naming it beside another, a change held for it.
  await settle();
  const d = structuredClone(snapshot().config!);
  d.systems[0].plugins = { up: { "1": { systemId: 12 }, "3": { systemId: 40 } } };
  d.pluginDelays = [{ plugins: ["up"], delayS: 60 }, { plugins: ["up#3"], delayS: 120 }, { plugins: ["up#3", "other"], delayS: 30 }];
  transport.onMessage({ type: "config", config: d, version: 3 });
  holdChange({ form: { kind: "settings", plugin: "up", copy: 3 }, name: "Up · State", values: { server: "https://b" } });
  removePluginCopy("up", 3);
  const after = snapshot().config!;
  up = after.plugins!.up;
  assert.deepEqual(up.copies.map((k) => k.id), [1]);
  assert.equal(up.nextCopyId, 4);
  assert.deepEqual(after.systems[0].plugins, { up: { "1": { systemId: 12 } } });
  assert.deepEqual(after.pluginDelays, [{ plugins: ["up"], delayS: 60 }, { plugins: ["other"], delayS: 30 }], "a rule for it alone goes, rather than covering every plugin");
  assert.equal(snapshot().held.length, 0);
  // The last copy stays.
  removePluginCopy("up", 1);
  assert.equal(snapshot().config!.plugins!.up.copies.length, 1);
  await settle();
});

test("A system with sites: each is turned on and off for a copy, and sets again what the plugin offers it", () => {
  const c = defaultConfig();
  const sys = newSystem(c, { shortName: "east", sites: [{ name: "north", controlChannelsHz: [851e6] }, { name: "south", controlChannelsHz: [852e6] }] });
  sys.id = 1;
  sys.sites[0].id = 7;
  sys.sites[1].id = 8;
  c.systems.push(sys);
  c.plugins = { up: one(true, { sitesOff: [8] }) };
  const system_config = { type: "object", properties: { apiKey: { type: "string", title: "API key" }, systemId: { type: "integer", title: "System ID" } } };
  transport.onMessage({ type: "config", config: c, version: 1 });
  const manifest = { id: "up", name: "Up", version: "1.0.0", description: "", api: 1, subscribe: ["call.concluded"], audio_formats: [], system_config, site_overrides: ["systemId"] } as PluginManifest;
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [plugin("up", { manifest })] });
  const panel = html(<PluginSetupPanel />);
  assert.match(panel, /aria-label="Sites of east Up is on for"/);
  assert.match(panel, /aria-pressed="true"[^>]*>north</);
  assert.match(panel, /aria-pressed="false"[^>]*>south</);
  // North's own row offers its System ID, not its API key; south, off, has none.
  assert.match(panel, /<span class="fold-name">Site north<\/span><span class="fold-line">as east<\/span>/);
  assert.match(panel, /id="sp-up-1-east-site7-systemId"/);
  assert.doesNotMatch(panel, /sp-up-1-east-site7-apiKey/);
  assert.doesNotMatch(panel, /Site south/);
});

test("A system's section offers only the settings a plugin lets a system set again", () => {
  uploaderSetup({ system_overrides: ["label"] });
  const panel = html(<PluginSetupPanel />);
  assert.match(panel, /System overrides/);
  assert.match(panel, /id="sp-up-1-east-ov-label"/);
  assert.doesNotMatch(panel, /id="sp-up-1-east-ov-apiKey"/, "not offered");
  // None offered (the default), and nothing of its own per system: no sections.
  uploaderSetup();
  assert.doesNotMatch(html(<PluginSetupPanel />), /plugin-system"/);
});

test("Settings a system sets again that the plugin doesn't offer are shown as ignored, to remove", () => {
  const c = uploaderSetup({ system_overrides: ["label"] });
  c.systems[1].plugins = { up: { "1": { override: { apiKey: "other", label: "b" } } } };
  transport.onMessage({ type: "config", config: c, version: 2 });
  const panel = html(<PluginSetupPanel />);
  assert.match(panel, /Ignored overrides<\/span> <span class="muted">west<\/span>/);
  assert.match(panel, />Remove</);
});

test("Setup → Plugins: each plugin is a card that folds, its switch beside the head, with Expand all for several", () => {
  const c = uploaderSetup();
  c.plugins!.other = one(false);
  transport.onMessage({ type: "config", config: c, version: 2 });
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [plugin("up", {}), plugin("other", {})] });
  const panel = html(<PluginSetupPanel />);
  assert.match(panel, />Expand all</);
  // Two cards, folded (only a list of one starts open), each found again by its import to-do id.
  assert.equal((panel.match(/class="set-card-toggle" aria-expanded="false"/g) ?? []).length, 2, panel);
  assert.match(panel, /id="need-plugin-up" data-card="plug:up"/);
  // The On/Off switch is in the card's actions, not inside the head's toggle button.
  const toggles = panel.match(/<button type="button" class="set-card-toggle"[\s\S]*?<\/button>/g) ?? [];
  assert.equal(toggles.length, 2);
  assert.ok(toggles.every((t) => !t.includes('class="switch')), toggles.join("\n"));
  assert.equal((panel.match(/class="row set-card-actions"><label class="switch/g) ?? []).length, 2, panel);
  // One copy: no second switch in its block, and + Add copy.
  assert.equal((panel.match(/class="switch"/g) ?? []).length, 2);
  assert.match(panel, />\s*Add a (copy|server)\s*</);
});

test("Plugins page: each copy's state by its name, when there are several", () => {
  const c = uploaderSetup({}, twoCopies());
  c.plugins!.up.copies[1].enabled = false;
  transport.onMessage({ type: "config", config: c, version: 2 });
  transport.onMessage({ type: "state", phase: "running", error: null, ended: false, restartNeeded: false });
  const runtime = { state: "warning" as const, message: "Home: key refused", ok: 0, skipped: 0, declined: 0, failed: 0, lastFailure: "", needs: [], log: [], copies: [copyOf(1, { state: "warning", message: "key refused", ok: 12, failed: 2, lastFailure: "a.wav: 401", metrics: { queued: 3 } }), copyOf(3)] };
  transport.onMessage({ type: "pluginRuntime", id: "up", runtime });
  const problem = { about: { of: "plugin" as const, id: "up" }, level: "warning" as const, what: { kind: "pluginState" as const, message: "key refused" }, since: 1 };
  transport.onMessage({ type: "host", t: Date.now() / 1000, values: {}, problems: [problem] } as never);
  const page = html(<PluginHealthPage />).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  // Each copy's own figures beside its state.
  assert.match(page, /Home Needs attention 12 sent 2 failed 3 waiting key refused County Off/);
  transport.onMessage({ type: "host", t: Date.now() / 1000, values: {}, problems: [] } as never);
  transport.onMessage({ type: "state", phase: "idle", error: null, ended: false, restartNeeded: false });
});

test("What a copy needs is the recorder's verdict, copy by copy: its own field, and none for the one beside it", () => {
  uploaderSetup({}, twoCopies(), { 3: [{ key: "apiKey", title: "API key", perSystem: false, systems: [] }] });
  const panel = html(<PluginSetupPanel />);
  assert.equal((panel.match(/Needs setup/g) ?? []).length, 1);
  assert.match(panel, /<b class="fold-name">County<\/b><span class="plugin-state tone-warn">Needs setup</);
});

test("Whether changes go live is what the recorder says of each copy that is on", () => {
  uploaderSetup({ live_settings: true } as Partial<PluginManifest>, twoCopies());
  transport.onMessage({ type: "state", phase: "running", error: null, ended: false, restartNeeded: false });
  const note = (live: boolean[]) => {
    const p = plugin_("up", { live_settings: true } as Partial<PluginManifest>, {}, [1, 3].map((n, i) => copyOf(n, { live: live[i] })));
    transport.onMessage({ type: "plugins", encoderFound: null, plugins: [p] });
    return /Changes apply live/.test(html(<PluginSetupPanel />));
  };
  assert.deepEqual([note([true, true]), note([true, false])], [true, false], "live_settings alone doesn't say: a system's own settings make it restart");
  transport.onMessage({ type: "state", phase: "idle", error: null, ended: false, restartNeeded: false });
});

test("Sharing decrypted calls is offered for any plugin that takes calls' voice, live voice alone too", () => {
  for (const [subscribe, offered] of [[["voice"], true], [["tap.voice.frames"], true], [["tone_pattern"], true], [["call.concluded"], true], [["call.start", "status"], false]] as const) {
    const c = uploaderSetup({ subscribe: [...subscribe] });
    c.keys = { k: { file: "/k.json" } } as never;
    Object.assign(c.systems[0], { keys: "k", ...newSystem(c, { shortName: "east", sites: [{ controlChannelsHz: [851e6] }] }), id: 1 }, { keys: "k" });
    transport.onMessage({ type: "config", config: c, version: 2 });
    assert.equal(/Share decrypted calls/.test(html(<PluginSetupPanel />)), offered, subscribe.join());
  }
});

test("Delay rules: the plugin picker lists a plugin's copies by label, each by its name", async () => {
  const { DelaysSection } = await import("./Delays.tsx");
  const c = uploaderSetup({}, twoCopies());
  c.pluginDelays = [{ plugins: ["up#3"], delayS: 600 }];
  transport.onMessage({ type: "config", config: c, version: 2 });
  const page = html(<DelaysSection />);
  assert.match(page, /<option value="up">Up · every copy<\/option><option value="up#3" selected="">Up · County<\/option>/);
});

test("What's waiting: held plugin changes beside the import's to-dos and a restart, each with where it is", async () => {
  const { holdChange, snapshot } = await import("./controller.ts");
  const { waiting } = await import("./todo.ts");
  const { WaitingPill } = await import("./Setup.tsx");
  uploaderSetup({ system_config: SYSTEM_CONFIG } as Partial<PluginManifest>);
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] });
  transport.onMessage({ type: "state", phase: "running", error: null, ended: false, restartNeeded: true });
  assert.equal(html(<WaitingPill />), '<div class="waiting-pill" role="status" aria-live="polite"><span><b>1</b> to do</span><button type="button" class="btn ghost small">Show</button></div>', "a restart alone: nothing to apply");
  holdChange({ form: { kind: "settings", plugin: "up", copy: 1 }, name: "Up", values: { server: "https://b", apiKey: "k" } });
  holdChange({ form: { kind: "copy", plugin: "up", system: 0, copy: 1 }, name: "Up", values: { systemId: 5 } });
  holdChange({ form: { kind: "site", plugin: "up", system: 1, copy: 1, site: 7 }, name: "Up", values: { k: 1 } });
  const all = waiting(snapshot());
  assert.deepEqual(all.map((w) => [w.title, w.target ?? null]), [
    ["Up: not applied", "plugin-up-1-held"],
    ["Up: not applied", "plugin-up-1-sys-east-copy-held"],
    ["Up: not applied", "plugin-up-1-sys-west-site7-held"],
    ["Restart to apply", null],
  ]);
  // The same form again replaces what it held.
  holdChange({ form: { kind: "copy", plugin: "up", system: 0, copy: 1 }, name: "Up", values: { systemId: 6 } });
  assert.equal(snapshot().held.length, 3);
  assert.match(html(<WaitingPill />), /<b>4<\/b> to do.*>Apply all</);
  // Its Apply bars are where Show takes you.
  const panel = html(<PluginSetupPanel />);
  assert.match(panel, /class="held-bar" role="status" id="need-plugin-up-1-held"/);
  assert.match(panel, /class="held-bar" role="status" id="need-plugin-up-1-sys-east-copy-held"/);
});

test("Apply all saves every held change in one config save, so each plugin restarts once", async () => {
  const { applyHeld, holdChange, snapshot } = await import("./controller.ts");
  const sent: { type: string; config?: Config }[] = [];
  transport.send = (m) => void sent.push(m as { type: string; config?: Config });
  uploaderSetup();
  transport.onMessage({ type: "state", phase: "running", error: null, ended: false, restartNeeded: false });
  applyHeld();
  holdChange({ form: { kind: "settings", plugin: "up", copy: 1 }, name: "Up", values: { server: "https://b", apiKey: "k" } });
  holdChange({ form: { kind: "copy", plugin: "up", system: 0, copy: 1 }, name: "Up", values: { label: "E" } });
  const before = sent.filter((m) => m.type === "setConfig").length;
  applyHeld();
  assert.equal(snapshot().held.length, 0);
  await new Promise((r) => setTimeout(r, 400));
  const saves = sent.filter((m) => m.type === "setConfig").slice(before);
  assert.equal(saves.length, 1, "one save");
  const saved = saves[0].config!;
  assert.equal(saved.plugins!.up.copies[0].settings!.server, "https://b");
  assert.deepEqual(saved.systems[0].plugins?.up, { "1": { label: "E" } });
  transport.onMessage({ type: "configSaved", version: 1000 });
});

test("A copy's problem is about its label, and said to be that copy's: on the plugin's health and in the events", async () => {
  const { pluginHealth } = await import("./dash/data.ts");
  const { eventText } = await import("./dash/Events.tsx");
  const { snapshot } = await import("./controller.ts");
  uploaderSetup({}, twoCopies());
  transport.onMessage({ type: "state", phase: "running", error: null, ended: false, restartNeeded: false });
  const problem = { about: { of: "plugin" as const, id: "up#3" }, level: "error" as const, what: { kind: "serviceDown" as const, name: "Up", error: "timed out" }, since: 1 };
  transport.onMessage({ type: "host", t: Date.now() / 1000, values: {}, problems: [problem] } as never);
  const p = snapshot().plugins!.plugins.find((x) => x.id === "up")!;
  assert.deepEqual(pluginHealth(snapshot(), p, true), { level: "bad", why: "County: Up isn't answering: timed out" });
  // Its row and its card say so by the same list, whatever it says of itself; the other copy's don't.
  assert.deepEqual([1, 3].map((n) => pluginHealth(snapshot(), p, true, n).level), ["idle", "bad"]);
  const runtime = { ...p.runtime, state: "ok" as const, copies: [copyOf(1, { state: "ok", message: "running" }), copyOf(3, { state: "ok", message: "running" })] };
  transport.onMessage({ type: "pluginRuntime", id: "up", runtime });
  const health = html(<PluginHealthPage />).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  assert.match(health, /Home Running County Not working Up isn(&#x27;|')t answering: timed out/);
  assert.match(html(<PluginSetupPanel />), /<b class="fold-name">County<\/b><span class="plugin-state tone-bad">Not working</);
  assert.equal(eventText({ kind: "problem", t: 1, level: "error", problem } as never), "Up · County: Up isn't answering: timed out");
  transport.onMessage({ type: "host", t: Date.now() / 1000, values: {}, problems: [] } as never);
  transport.onMessage({ type: "state", phase: "idle", error: null, ended: false, restartNeeded: false });
});

test("Delays are set in one table: each rule says its system, every system's first; a system's card only says what they come to", async () => {
  const { DelaysSection } = await import("./Delays.tsx");
  const c = uploaderSetup();
  c.pluginDelays = [{ plugins: ["up"], delayS: 600 }];
  c.systems[1].pluginDelays = [{ talkgroups: { talkgroupMode: "only", talkgroupAllow: ["101"] }, delayS: 1800 }];
  transport.onMessage({ type: "config", config: c, version: 2 });
  const page = html(<DelaysSection />);
  const picked = [...page.matchAll(/<select aria-label="System">[^]*?<option value="([^"]*)" selected="">([^<]+)</g)].map((m) => m[2]);
  assert.deepEqual(picked, ["Every system", "west"]);
  assert.equal((page.match(/>Add a delay</g) ?? []).length, 1);
  // In effect, system by system.
  const said = page.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  assert.match(said, /In effect east Up Every talkgroup 10 min west Up Other talkgroups 10 min 101 30 min/);
  // A system's card: what they come to, and the way to the table; no rules to edit there.
  const line = html(<SystemCallPath system={1} />);
  assert.match(line.replace(/<[^>]+>/g, " ").replace(/\s+/g, " "), /Up 10 min \+1/);
  assert.doesNotMatch(line, /<select|<input/);
});

test("What the delays come to is what the recorder does with each talkgroup: one inside a range waits as long as the range when neither rule narrows the other", async () => {
  const { DelaysSection } = await import("./Delays.tsx");
  const c = uploaderSetup();
  const only = (talkgroupAllow: string[], delayS: number) => ({ talkgroups: { talkgroupMode: "only" as const, talkgroupAllow }, delayS });
  const said = (rules: typeof c.pluginDelays) => {
    c.systems[0].pluginDelays = rules;
    transport.onMessage({ type: "config", config: structuredClone(c), version: 2 });
    return html(<DelaysSection />).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").split("In effect ")[1];
  };
  assert.match(said([only(["1000-1099"], 1800), only(["1001"], 300)]), /^east Up Other talkgroups none 1000-1099 30 min *$/);
  assert.match(said([only(["1000-1099"], 300), only(["1001"], 1800)]), /^east Up Other talkgroups none 1000-1099 5 min 1001 30 min *$/);
  assert.match(said([{ talkgroups: { talkgroupMode: "allBut", talkgroupDeny: ["1000-1099"] }, delayS: 600 }]), /^east Up Other talkgroups 10 min 1000-1099 none *$/);
});

test("Setup → Plugins has two halves: Settings (the cards, uninstalling) and Install (the store)", async () => {
  const { setSetupTab } = await import("./controller.ts");
  uploaderSetup();
  let panel = html(<PluginSetupPanel />);
  assert.match(panel, /role="tab" aria-selected="true" class="on">Settings/);
  assert.match(panel, />Uninstall</);
  assert.doesNotMatch(panel, /Find plugins/);
  setSetupTab("plugins", "install");
  panel = html(<PluginSetupPanel />);
  assert.match(panel, /role="tab" aria-selected="true" class="on">Install/);
  assert.match(panel, /Find plugins/);
  assert.match(panel, />Add from a file…</);
  assert.doesNotMatch(panel, />Uninstall</);
  setSetupTab("plugins", "settings");
});
