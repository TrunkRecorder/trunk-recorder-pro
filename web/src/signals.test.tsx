// A signal whose pattern the recorder doesn't know (a newer version's, kept as
// written; or "other", as a call names one) opens in Setup, says so, and plays
// nothing: Edit on one crashed Setup (#413). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defSpec, patternOf, SignalFields } from "./Signals.tsx";
import { PATTERN_KINDS } from "./patternKinds.gen.ts";
import type { SignalDef } from "./protocol.ts";

test("a signal of a pattern the recorder doesn't know opens, saying so", () => {
  for (const pattern of ["chirp", "other"]) {
    const d: SignalDef = { id: "NEWER", pattern, tonesHz: [700, 900] };
    assert.equal(patternOf(d), "other");
    assert.equal(defSpec(d).pattern, "other");
    const html = renderToString(<SignalFields d={d} taken={() => false} onChange={() => {}} />);
    assert.match(html, /isn(’|'|&#x27;)t one this version knows/, pattern);
  }
});

test("every pattern the recorder knows is its own", () => {
  for (const pattern of Object.keys(PATTERN_KINDS)) {
    assert.equal(patternOf({ id: "X", pattern }), pattern);
    renderToString(<SignalFields d={{ id: "X", pattern, tonesHz: [700, 900], digits: "123" }} taken={() => false} onChange={() => {}} />);
  }
});
