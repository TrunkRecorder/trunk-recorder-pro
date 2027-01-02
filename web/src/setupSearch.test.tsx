// Setup's shared field parts and its search: a label's unit, a long hint cut
// to its first clause, what a search finds and in which order, the tabs in
// their groups, and a number with a range drawn as a slider with its box.

import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { Field, NumberInput, SliderNumber, unitOf } from "./inputs.tsx";
import { splitHint } from "./Plugins.tsx";
import { search, type Found } from "./SetupSearch.tsx";

test("A label's unit is told from its name: only the units known, only at its end", () => {
  assert.deepEqual(unitOf("Pre-roll, s"), { name: "Pre-roll", unit: "s", tail: ", s" });
  assert.equal(unitOf("Daily limit, minutes").unit, "min");
  assert.equal(unitOf("Squelch, dB above noise").unit, undefined);
  assert.equal(unitOf("Folders and file names").name, "Folders and file names");
});

test("A number says its unit inside its box, and its field's label can leave it out", () => {
  const html = renderToString(
    <Field label="Pre-roll, s">
      <NumberInput label="Pre-roll, s" value={1} onChange={() => {}} />
    </Field>,
  );
  assert.match(html, /Pre-roll<span class="label-unit">, s<\/span>/);
  assert.match(html, /class="with-unit"[^>]*><input[^>]*aria-label="Pre-roll, s"[^>]*\/><span class="unit" aria-hidden="true">s<\/span>/);
  // No unit: the box alone.
  assert.doesNotMatch(renderToString(<NumberInput label="Recorders" value={1} onChange={() => {}} />), /with-unit/);
});

test("A number with a range is a slider and its box, one value; blank, the slider sits at what applies", () => {
  const html = renderToString(<SliderNumber min={0} max={60} label="Shortest call, s" value={undefined} fallback={12} placeholder="12" onChange={() => {}} />);
  assert.match(html, /<input type="range" min="0" max="60" step="1" aria-label="Shortest call: slider" tabindex="-1" value="12"\/>/);
  assert.match(html, /placeholder="12"[^>]*value=""|value=""[^>]*placeholder="12"/);
  // What's typed past its end stays in the box; the slider stops at its end.
  assert.match(renderToString(<SliderNumber min={0} max={60} label="Delay, min" value={90} onChange={() => {}} />), /type="range"[^>]*value="60"[^]*value="90"/);
});

test("A long description is cut at its first pause, the whole of it kept for the ⓘ; a short one is shown whole", () => {
  assert.deepEqual(splitHint("Shorter calls aren't sent"), { hint: "Shorter calls aren't sent" });
  const long = "All systems together, from midnight · 0: no limit. Every system that's on is transcribed";
  assert.deepEqual(splitHint(long), { hint: "All systems together, from midnight", info: long });
  // Nowhere to cut it: all of it behind the ⓘ.
  const run = "x".repeat(80);
  assert.deepEqual(splitHint(run), { hint: undefined, info: run });
  assert.deepEqual(splitHint(undefined), { hint: undefined });
});

test("Search: every word typed is in a setting's name or where it is; the one set for everything leads a system's own", () => {
  const f = (label: string, path: string[], cards: string[] = []): Found => ({ tab: "systems", label, path, cards, nth: 0 });
  const all = [f("Shortest call", ["Systems", "dcfd", "Recording"], ["sys:dcfd", "rec:sys:dcfd:Recording"]), f("Shortest call", ["Recording", "Call rules", "Which calls are kept"]), f("Gain", ["Radios", "Source 1"], ["src:0"]), f("Call timeout", ["Recording", "Call rules"])];
  assert.deepEqual(search(all, "shortest").map((x) => x.path[0]), ["Recording", "Systems"]);
  assert.deepEqual(search(all, "call").map((x) => x.label), ["Call timeout", "Shortest call", "Shortest call"]);
  // A word of where it is narrows it.
  assert.deepEqual(search(all, "shortest dcfd").map((x) => x.cards.length), [2]);
  assert.deepEqual(search(all, "  "), []);
  assert.deepEqual(search(all, "nothing"), []);
});

test("A plugin's setting that depends on another: shown off and greyed while the other isn't so, by value, list, pattern or not", async () => {
  const { applies, settable } = await import("./pluginForm.ts");
  const { SchemaFields } = await import("./Plugins.tsx");
  const own = { "x-enabled-when": { server: { not: { pattern: "^(https?://)?(api\\.)?openmhz\\.com" } } } };
  const schema = { type: "object", properties: { server: { type: "string", default: "https://api.openmhz.com" }, details: { type: "boolean", title: "Send details", default: true, ...own }, note: { type: "string", title: "Note", ...own } } } as never;
  const f = (schema as { properties: Record<string, object> }).properties.details as never;
  // Not set: the default server, OpenMHz.com. However it's written.
  assert.equal(settable(schema, {}, f), false);
  assert.equal(settable(schema, { server: "HTTPS://API.OpenMHz.com/" }, f), false);
  assert.equal(settable(schema, { server: "http://192.168.1.100:3000" }, f), true);
  // x-when reads the same conditions; one with none always applies.
  assert.equal(applies(schema, { kind: "b" }, { "x-when": { kind: ["a", "b"] } } as never), true);
  assert.equal(applies(schema, { kind: "c" }, { "x-when": { kind: { not: "c" } } } as never), false);
  assert.equal(settable(schema, {}, { type: "string" } as never), true);
  // Drawn: off and disabled though it's kept as on; set again once the server is the user's own.
  const draw = (values: Record<string, unknown>) => renderToString(<SchemaFields schema={schema} values={values} onChange={() => {}} id="t" />);
  const off = draw({ details: true });
  assert.match(off, /<label class="toggle disabled"><input id="t-details" type="checkbox" disabled=""\/>/);
  assert.match(off, /<fieldset class="field-off" disabled="">/);
  const on = draw({ details: true, server: "http://localhost:3000" });
  assert.match(on, /<input id="t-details" type="checkbox" checked=""\/>/);
  assert.doesNotMatch(on, /field-off|disabled/);
});
