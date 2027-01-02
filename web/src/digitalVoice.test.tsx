// How digital voice sounds (recording.vocoder, ambeVocoder and quietDb): under Advanced on the Recording tab for
// every system, and in each system's card for its own. `npm test`.
import { card, choice, shown } from "./setupTest.tsx";
import assert from "node:assert/strict";
import { test } from "node:test";
import type { Capability, System } from "./protocol.ts";

const FULL_RATE = "P25 Phase 1, ProVoice";
const HALF_RATE = "P25 Phase 2, DMR, NXDN";
const NAMES = ["Standard", "Radio-like", "Enhanced", "mbelib"];

test("Each kind of digital voice has its decoder, under Advanced, in the browser too", () => {
  for (const can of [["service"], []] as Capability[][]) {
    const html = shown("recording", undefined, can);
    const advanced = html.slice(html.indexOf(">Advanced<"));
    assert.match(advanced, /Digital voice/);
    assert.deepEqual(choice(advanced, FULL_RATE), { options: NAMES, picked: "radio", off: false });
    assert.deepEqual(choice(advanced, HALF_RATE), { options: NAMES, picked: "enhanced", off: false });
    assert.match(advanced, /aria-label="Quieter pauses[^"]*"[^>]*value="12"/);
    assert.equal(html.split(HALF_RATE).length, 2, "in one place");
  }
  const html = shown("recording", (c) => (c.recording.ambeVocoder = "mbelib"));
  assert.deepEqual([choice(html, FULL_RATE).picked, choice(html, HALF_RATE).picked], ["radio", "mbelib"], "one leaves the other be");
});

test("A system's own sound says so, and what it is", () => {
  const html = card("p25", { ambeVocoder: "radio", quietDb: 0 });
  assert.match(html, /<b class="fold-name">Digital voice<\/b><span class="chip accent">2(<!-- -->)? changed</);
  assert.deepEqual([choice(html, FULL_RATE).picked, choice(html, HALF_RATE).picked], ["", "radio"], "either alone");
});

test("A system's card has the decoders of the voice it carries", () => {
  const has = (type: System["type"]) => {
    const html = card(type, {});
    return [FULL_RATE, HALF_RATE, "Quieter pauses"].map((x) => html.includes(x));
  };
  assert.deepEqual(has("p25"), [true, true, true]);
  for (const type of ["smartnet", "edacs"] as const) assert.deepEqual(has(type), [true, false, true], type);
  for (const type of ["dmr", "nxdn"] as const) assert.deepEqual(has(type), [false, true, true], type);
  // (Analog, and TETRA's own codec: nothing to choose, so no Digital voice at all.)
  for (const type of ["ltr", "tetra"] as const) {
    assert.deepEqual(has(type), [false, false, false], type);
    assert.doesNotMatch(card(type, {}), /fold-name">Digital voice</, type);
  }
});
