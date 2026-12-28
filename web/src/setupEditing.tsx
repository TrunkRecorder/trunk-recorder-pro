// Setup, used (setupEditing*.test.tsx): whatever is changed, the editor it's in
// stays open (#510: a signal's Kind closed its row). `sweep` changes every
// menu, switch, choice and field on a tab in turn, so a new one is checked
// without a test of its own; a new list or fold needs an entry in `everything`.
import { acted, click, mount, pick, type } from "./testDom.ts";
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { defaultConfig, newAirspy, newConventional, newDongle, newSystem } from "./config.ts";
import { type SetupTab, setSetupTab, snapshot, transport, updateConfig } from "./controller.ts";
import type { Config, FromRecorder, PluginInfo, PluginNeed, Source, System } from "./protocol.ts";
import { Setup } from "./Setup.tsx";

const NONE = "nothing recorded";
/** The recorder: saves each edit, and tells every browser, this one too; nothing recorded to ask about. */
let version = 1;
transport.send = (m) => {
  if (m.type === "radioQuery") return void transport.onMessage({ type: "radioResult", id: m.id, error: NONE } as FromRecorder);
  if (m.type === "dataSummary") return void transport.onMessage({ type: "dataSummary", id: m.id, error: NONE } as FromRecorder);
  if (m.type !== "setConfig") return;
  const config = structuredClone(m.config);
  setTimeout(() =>
    acted(() => {
      transport.onMessage({ type: "configSaved", version: ++version });
      transport.onMessage({ type: "config", config, version });
    }),
  );
};
/** The config as the recorder last saved it: another version of it for each edit. */
export const savedVersion = () => version;

/** Licenses for `n` frequencies from `hz`: more than a few start folded. */
const licences = (n: number, hz: number) => Object.fromEntries(Array.from({ length: n }, (_, i) => [String(hz + i * 25_000), { callSign: "WQAB123", name: "County" }]));

/** A config with one or more of everything Setup edits in a card, a row or a fold. */
function everything(): Config {
  const c = defaultConfig();
  c.sources = [{ ...newDongle(), id: 1, serial: "00000101", centerHz: 851_000_000 } as Source, { ...newAirspy(), id: 2, centerHz: 155_000_000 } as Source];
  const sys: System = {
    ...newSystem(c, { shortName: "county", type: "p25", controlChannelsHz: [851_012_500] }),
    id: 1,
    fcc: licences(1, 851_012_500),
    siteNames: [{ site: { rfss: 1, site: 9 }, name: "North" }],
    signals: [
      { id: "TOWN", pattern: "two_tone", tonesHz: [700, 900] },
      { id: "ALERT", pattern: "beep", tonesHz: [1000] },
    ],
    recording: { minCallS: 3 },
    pluginDelays: [{ delayS: 60 }],
  };
  sys.sites.push({ ...structuredClone(sys.sites[0]), name: "south", controlChannelsHz: [852_012_500] });
  c.systems = [sys];
  c.conventional = [
    {
      ...newConventional(c, {
        shortName: "fire",
        channels: [
          { freqHz: 154_430_000, mode: "fm", name: "Dispatch", enabled: true, code: "100.0" },
          { freqHz: 155_430_000, mode: "p25", name: "Ops", enabled: true },
          // (Its code can't be read: its editor is open by itself.)
          { freqHz: 156_430_000, mode: "fm", name: "Typo", enabled: true, code: "garbage" },
        ],
      }),
      id: 2,
      fcc: licences(8, 154_430_000),
      signals: [{ id: "PAGE", pattern: "digits", digits: "123" }],
    },
  ];
  c.pluginDelays = [{ delayS: 600 }];
  c.recording.taps = [{ tap: "voice.frames" }];
  c.plugins = {
    up: {
      nextCopyId: 3,
      copies: [
        { id: 1, name: "Home", enabled: true, settings: { server: "https://a", retries: 3, rules: [{ name: "One" }, { name: "Two" }], tones: [{ pattern: "two_tone", tonesHz: [700, 900] }] } },
        { id: 2, name: "Work", enabled: true, settings: { server: "https://b" } },
      ],
    },
  };
  return c;
}

const RULE = { type: "object", title: "Rule", "x-title": "name", properties: { name: { type: "string", title: "Name" }, enabled: { type: "boolean", title: "On" }, level: { type: "string", title: "Level", enum: ["low", "high"] } } };
const NEEDS: PluginNeed[] = [{ key: "systemId", title: "System ID", perSystem: true, systems: [1, 2] }];

export function uploader(needs: PluginNeed[]): PluginInfo {
  const runtime = { state: "off", message: "", ok: 0, skipped: 0, declined: 0, failed: 0, lastFailure: "", needs: [], log: [] };
  return {
    id: "up", path: "/plugins/up/up", custom: false, problem: null,
    manifest: {
      id: "up", name: "Up", version: "1.0.0", description: "", api: 1, subscribe: ["call.concluded"], audio_formats: [],
      config: {
        type: "object",
        properties: {
          server: { type: "string", title: "Server" },
          retries: { type: "integer", title: "Retries", "x-advanced": true },
          rules: { type: "array", title: "Rules", items: RULE },
          tones: { type: "array", title: "Tones", "x-tones": true, items: { type: "object" } },
        },
      },
      system_config: { type: "object", properties: { systemId: { type: "integer", title: "System ID" }, label: { type: "string", title: "Label" } }, required: ["systemId"] },
    },
    runtime: { ...runtime, copies: [1, 2].map((copy) => ({ ...runtime, copy, unreported: 0, live: false, needs })) },
  } as unknown as PluginInfo;
}

/** The config as `c`, whatever this page changed: as an edit, since one not saved yet outweighs the recorder's copy. */
function greet(c: Config, needs = NEEDS): void {
  if (!snapshot().config) transport.onMessage({ type: "config", config: defaultConfig(), version: 1 });
  updateConfig((x) => {
    for (const k of Object.keys(x)) delete (x as unknown as Record<string, unknown>)[k];
    Object.assign(x, c);
  });
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers", "plugins", "interfaces"] });
  transport.onMessage({ type: "plugins", encoderFound: null, plugins: [uploader(needs)] });
  const wall = { id: "wall", folder: "/interfaces/wall", installed: true, dev: false, manifest: null, repository: null, reviewed: false, port: 8101, access: "listen" as const, serving: true, problem: null, apiFit: "fits" as const, apiWhy: null };
  transport.onMessage({ type: "interfaces", interfaces: [wall], api: 1, apiOldest: 1 });
}

/** What opens and closes around an editor: a card, a fold, a group that folds, a row's editor, a list's item, a disclosure. */
const EDITORS = "[data-card], tr.rule-edit, .plugin-item, details";
export const isOpen = (el: Element) => (el.matches("details") ? el.hasAttribute("open") : el.matches(".plugin-item") ? el.matches(".open") : !el.hasAttribute("data-collapsed"));
export const shown = (el: Element) => !el.closest("[hidden]");
/** The tables with a row being edited, and how many. */
const rows = (at: Element) => [...at.querySelectorAll("table")].map((table) => ({ table, n: table.querySelectorAll("tr.rule-edit").length }));
const around = (el: Element, at: Element): Element[] => {
  const found: Element[] = [];
  for (let x = el.parentElement?.closest(EDITORS); x && at.contains(x); x = x.parentElement?.closest(EDITORS)) found.push(x);
  return found;
};

const CONTROLS = "select, textarea, input:not([type=file]):not([type=range]), [role=radio], [role=switch], button[aria-pressed]";
const nameOf = (el: Element) =>
  `${around(el, document.body).map((x) => x.getAttribute("data-card") ?? x.className).join(" < ")}: ${el.getAttribute("aria-label") ?? el.closest("label, .field")?.textContent?.slice(0, 40) ?? el.textContent}`;

/** The ways to change a control. */
function changes(el: Element): { what: string; make: (el: Element) => void }[] {
  if (el.matches(":disabled, [readonly], [aria-disabled=true]")) return [];
  if (el.matches("select")) return [...el.querySelectorAll("option")].filter((o) => !o.disabled && o.value !== (el as HTMLSelectElement).value).map((o) => ({ what: `→ ${o.value}`, make: (x) => pick(x, o.value) }));
  if (el.matches("button, [type=checkbox], [type=radio]")) return [{ what: "clicked", make: click }];
  return ["", el.matches(".mono") ? "7" : "town"].map((t) => ({ what: `typed "${t}"`, make: (x) => type(x, t) }));
}

/** Setup's `tab` with everything on it that opens by a click open. */
export function opened(tab: SetupTab, only: Partial<Config>) {
  acted(() => {
    greet({ ...everything(), ...only });
    setSetupTab(tab, "settings");
  });
  const m = mount(<Setup />);
  const at = m.at.querySelector(".setup-page")!;
  for (const b of at.querySelectorAll(".set-card.collapsed > header .set-card-toggle")) click(b);
  // (What is open by itself is left so: whether that turns on what's in it is the point.)
  for (const b of [...at.querySelectorAll(".fold-toggle[aria-expanded=false], .set-group-toggle[aria-expanded=false]")]) click(b);
  for (const d of at.querySelectorAll("details.override:not([open])")) acted(() => d.setAttribute("open", ""));
  for (const b of [...at.querySelectorAll("button")].filter((x) => x.textContent === "Edit" && shown(x) && !x.closest("tr")?.nextElementSibling?.matches(".rule-edit"))) click(b);
  return { at, unmount: m.unmount };
}

/** Each control of `tab` changed in turn (`least` changes, or the page drew too little), with `only` this of the config. */
export const sweep = (what: string, tab: SetupTab, least: number, only: Partial<Config> = {}) =>
  test(`Setup → ${what}: whatever is changed, the editor it's in stays open`, () => {
    const closed: string[] = [];
    let page = opened(tab, only);
    let tried = 0;
    for (let i = 0, n = 0; ; ) {
      const el = [...page.at.querySelectorAll(CONTROLS)].filter(shown)[i];
      if (!el) break;
      const change = changes(el)[n];
      if (!change) {
        i++;
        n = 0;
        continue;
      }
      const name = `${nameOf(el)} ${change.what}`;
      const open = [...page.at.querySelectorAll(EDITORS)].filter((x) => isOpen(x) && shown(x));
      const its = open.filter((x) => x.contains(el));
      const tables = rows(page.at);
      change.make(el);
      tried++;
      n++;
      const here = (x: Element) => page.at.contains(x);
      if (its.some((x) => !here(x) || !isOpen(x) || !shown(x))) closed.push(name);
      // (Another may go, as the fields of a kind of system do; one still there is as it was.)
      else if (open.some((x) => here(x) && !isOpen(x))) closed.push(`${name} (another editor)`);
      else if (tables.some(({ table, n }) => here(table) && table.querySelectorAll("tr.rule-edit").length < n)) closed.push(`${name} (a row's editor)`);
      page.unmount();
      page = opened(tab, only);
    }
    page.unmount();
    // (A page that drew nothing to change would pass.)
    assert.ok(tried >= least, `${tried} changes tried`);
    assert.deepEqual(closed, []);
  });
