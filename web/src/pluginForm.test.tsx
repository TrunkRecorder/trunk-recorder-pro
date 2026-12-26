// A plugin's settings form, drawn from its schema: a number marked
// `x-slider` is a slider with its value beside it (saved once let go, as
// Setup's gain sliders are), and a `readOnly` field — what the plugin saves
// itself — is shown, not edited; a web address with Open and Copy buttons.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { SchemaFields } from "./Plugins.tsx";
import type { PluginSchema } from "./protocol.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");

test("plugin form: a slider in its steps, and read-only fields the plugin fills in", () => {
  const schema: PluginSchema = {
    type: "object",
    properties: {
      gainDb: { type: "number", title: "Gain", minimum: -12, maximum: 12, multipleOf: 0.5, "x-slider": true },
      serverName: { type: "string", title: "Server", readOnly: true },
      invite: { type: "string", title: "Invite", format: "uri", readOnly: true, "x-open": "Invite the bot" },
      channel: { type: "string", title: "Channel", readOnly: true },
      code: { type: "string", title: "Code", readOnly: true, "x-callout": true },
      later: { type: "string", title: "Later", readOnly: true, "x-callout": true },
    },
  };
  const html = renderToString(<SchemaFields schema={schema} values={{ gainDb: 3, serverName: "LolWut", invite: "https://example.com/invite", code: "k3v9x2ma" }} onChange={() => {}} id="p" />);
  assert.match(html, /<input[^>]*type="range"[^>]*min="-12"[^>]*max="12"[^>]*step="0.5"[^>]*value="3"/, html);
  const page = text(html);
  assert.match(page, /Gain \+3\.0/, "its value beside it, signed when the range is");
  assert.match(page, /Server LolWut/);
  assert.doesNotMatch(html, /<input[^>]*value="LolWut"/, "shown, not an input");
  assert.match(page, /Invite Invite the bot ↗ https:\/\/example\.com\/invite Copy/);
  assert.match(page, /Channel Not known yet/);
  assert.match(html, /class="readonly-callout"><code aria-label="k 3 v 9 x 2 m a">k3v9x2ma<\/code>/, "a callout: in a box of its own, read out letter by letter");
  assert.match(page, /Code k3v9x2ma Copy/);
  assert.match(page, /Later Not known yet/, "no box around nothing");
  assert.equal(html.match(/readonly-callout/g)?.length, 1);
});

test("plugin form: a button is greyed while its x-enabled-when doesn't hold", async () => {
  const { pressable } = await import("./pluginForm.ts");
  const schema: PluginSchema = { type: "object", properties: { connection: { type: "string", default: "", readOnly: true } } };
  const connect = { id: "connect", label: "Connect", "x-enabled-when": { connection: "" } };
  assert.equal(pressable(schema, {}, connect), true, "not set counts as its default");
  assert.equal(pressable(schema, { connection: "Connected as Attic" }, connect), false);
  assert.equal(pressable(schema, { connection: "Connected as Attic" }, { id: "test", label: "Test" }), true, "no condition: always");
});

test("plugin form: a secret set above isn't in the placeholder, which a password box shows as it is", () => {
  const schema: PluginSchema = { type: "object", properties: { apiKey: { type: "string", title: "API key", "x-secret": true } } };
  const inherited = renderToString(<SchemaFields schema={schema} values={{}} inherited={{ apiKey: "KEY-FROM-SYSTEM" }} onChange={() => {}} id="p" />);
  assert.doesNotMatch(inherited, /KEY-FROM-SYSTEM/, inherited);
  assert.match(inherited, /<input[^>]*type="password"[^>]*placeholder="•+ \(set above\)"/, inherited);
  const own = renderToString(<SchemaFields schema={schema} values={{ apiKey: "OWN-KEY" }} onChange={() => {}} id="p" />);
  assert.match(own, /<input[^>]*type="password"[^>]*value="OWN-KEY"/, "its own value is in a password box, masked");
  const none = renderToString(<SchemaFields schema={schema} values={{}} onChange={() => {}} id="p" />);
  assert.match(none, /<input[^>]*type="password"[^>]*placeholder=""/, none);
});

test("plugin form: a secret is dots wherever it's shown, as an item's summary too", async () => {
  const { summarize, summaryValue, SECRET_SHOWN } = await import("./pluginForm.ts");
  const key: PluginSchema = { type: "string", title: "API key", "x-secret": true };
  assert.equal(summaryValue(key, "KEY-1"), SECRET_SHOWN);
  assert.equal(summaryValue(key, ""), "", "nothing set: nothing shown");
  const site: PluginSchema = { type: "object", properties: { name: { type: "string" }, apiKey: key }, "x-summary": ["{name}", "{apiKey}"] };
  const line = summarize(site, { name: "North", apiKey: "KEY-NORTH" });
  assert.equal(line, `North · ${SECRET_SHOWN}`);
  assert.doesNotMatch(line, /KEY-NORTH/);
});

// A list a plugin fills in from a service (here, channels it looked up), saved as read-only settings.
const channels = (readOnly: boolean): PluginSchema => ({
  type: "object",
  properties: {
    channels: {
      type: "array",
      title: "Channels",
      readOnly: readOnly || undefined,
      items: {
        type: "object",
        title: "Channel",
        "x-title": "name",
        "x-summary": ["{kind}", "{detail}", "{notes}"],
        properties: { name: { type: "string" }, kind: { type: "string" }, detail: { type: "string" }, notes: { type: "string" } },
      },
    },
  },
});

test("plugin form: a read-only list is its items to view, counted, with nothing to add, switch, edit or remove", () => {
  const values = {
    channels: [
      { name: "Alpha", kind: "Voice", detail: "851.0125 MHz" },
      { name: "Bravo", kind: "Data", detail: "852.5 MHz", notes: "Encrypted: can be listed, not decoded." },
      { name: "", kind: "Voice" },
    ],
  };
  const html = renderToString(<SchemaFields schema={channels(true)} values={values} onChange={() => {}} id="p" />);
  const page = text(html);
  assert.match(page, /Alpha Voice · 851\.0125 MHz View/);
  assert.match(page, /Bravo Data · 852\.5 MHz · Encrypted: can be listed, not decoded\. View/, "its whole line, notes too");
  assert.match(page, /Channel 3 Voice View/, "an untitled item is numbered");
  assert.match(html, /aria-label="3 channels"/, "counted");
  assert.match(html, /class="stack plugin-list-fixed"/, "scrolls within its own height");
  assert.doesNotMatch(page, /Add channel|Edit|Remove/, "nothing to add, edit or remove");
  assert.match(text(renderToString(<SchemaFields schema={channels(true)} values={{}} onChange={() => {}} id="p" />)), /None yet\./);
});

test("plugin form: an item of a read-only list opens to its fields as the plugin has them, not to edit", async () => {
  const { shownOnly } = await import("./pluginForm.ts");
  const item: PluginSchema = {
    type: "object",
    properties: {
      name: { type: "string", title: "Name" },
      rate: { type: "number", title: "Rate" },
      tags: { type: "array", title: "Tags", items: { type: "string" } },
      where: { type: "object", title: "Where", properties: { url: { type: "string", title: "Page", format: "uri" } } },
    },
  };
  const html = renderToString(<SchemaFields schema={shownOnly(item)} values={{ name: "Alpha", rate: 12, tags: ["fire", "ems"], where: { url: "https://example.com/a" } }} onChange={() => {}} id="p" />);
  assert.doesNotMatch(html, /<input|<select|<textarea/, html);
  assert.match(text(html), /Name Alpha Rate 12 Tags fire, ems Where Page Open ↗ https:\/\/example\.com\/a Copy/);
});

test("plugin form: a fixed list's items are edited, none added or removed", () => {
  // Pager groups a service lists: the user only says which talkgroup each tone group is heard on.
  const schema: PluginSchema = {
    type: "object",
    properties: {
      groups: {
        type: "array",
        title: "Pager groups",
        "x-fixed": true,
        items: {
          type: "object",
          title: "Pager group",
          "x-title": "name",
          "x-summary": ["{kind}", "on {talkgroup|the key's}"],
          properties: {
            name: { type: "string", readOnly: true },
            kind: { type: "string", readOnly: true },
            talkgroup: { type: "integer", "x-when": { kind: "Tone" } },
            enabled: { type: "boolean" },
          },
        },
      },
    },
  };
  const draw = (groups?: object[]) => renderToString(<SchemaFields schema={schema} values={{ groups }} onChange={() => {}} id="p" />);
  const html = draw([{ name: "Engine 4", kind: "Tone", talkgroup: 101 }, { kind: "Tone" }]);
  const page = text(html);
  assert.match(page, /Engine 4 Tone · on 101 .*Edit/);
  assert.match(page, /Pager group 2 Tone · on the key's .*Edit/, "an untitled item is numbered, not new");
  assert.match(html, /role="switch"|type="checkbox"/, "still switched on and off");
  assert.match(html, /aria-label="2 pager groups"/, "counted");
  assert.match(html, /class="stack plugin-list-fixed"/);
  assert.doesNotMatch(page, /Add pager group|Remove/);
  assert.match(text(draw()), /None yet\./);
  // One with nothing to edit is opened to view.
  delete schema.properties!.groups.items!.properties!.enabled;
  assert.match(text(draw([{ name: "Station 9", kind: "Talkgroup" }])), /Station 9 Talkgroup View/);
});

test("plugin form: a list that isn't read-only still has its buttons", () => {
  const html = renderToString(<SchemaFields schema={channels(false)} values={{ channels: [{ name: "Alpha" }] }} onChange={() => {}} id="p" />);
  assert.match(text(html), /Alpha Edit/, "an item to open and edit");
  assert.match(text(html), /Add channel/);
});

// The SDK's Talkgroups flattened among a plugin's system settings (filter.rs `talkgroups_in_a_form`): one
// picker, the same as a system's Talkgroups recorded, with the system's talkgroup names.
test("plugin form: the SDK's Talkgroups is one talkgroup picker", () => {
  const schema: PluginSchema = {
    type: "object",
    properties: {
      apiKey: { type: "string", title: "API key" },
      talkgroupMode: { type: "string", title: "Talkgroups", enum: ["all", "only", "allBut"], "x-enum-labels": ["Every talkgroup", "Only some", "All but some"] },
      talkgroupAllow: { type: "array", title: "Only these", items: { type: "string" }, "x-talkgroups": true, "x-when": { talkgroupMode: "only" } },
      talkgroupDeny: { type: "array", title: "Except these", items: { type: "string" }, "x-talkgroups": true, "x-when": { talkgroupMode: ["only", "allBut"] } },
    },
    "x-order": ["apiKey", "talkgroupMode", "talkgroupAllow", "talkgroupDeny"],
  };
  const names = [101, 20002].map((number) => ({ number, mode: "D", alphaTag: number === 101 ? "FD Dispatch" : "", description: "", tag: "", category: "", priority: 1, preferredNac: 0, preferredSite: "", ignore: false }));
  // (A Trunk Recorder config's numbers, as the SDK reads them.)
  const html = renderToString(<SchemaFields schema={schema} values={{ talkgroupMode: "only", talkgroupAllow: [101, "2????"] }} talkgroups={names} onChange={() => {}} id="p" />);
  const t = text(html);
  assert.match(t, /API key .*Talkgroups Every talkgroup Only these All but these/, "in the menu's place, after the fields before it");
  assert.match(t, /101 FD Dispatch .*2\?\?\?\? 1 match/);
  assert.match(t, /2 of 2 in the file/);
  assert.equal((html.match(/aria-label="Add to Only these"/g) ?? []).length, 1, "the lists only in the picker");
  assert.doesNotMatch(html, /<select[^>]*>[^]*Only some/, "no menu of its own");
  // Inherited (a copy's settings left to the system's): shown until it's given its own.
  const inherited = text(renderToString(<SchemaFields schema={schema} values={{}} inherited={{ talkgroupMode: "allBut", talkgroupDeny: ["2????"] }} talkgroups={names} onChange={() => {}} id="p" />));
  assert.match(inherited, /1 of 2 in the file 1 left out .*2\?\?\?\? 1 match/);
});
