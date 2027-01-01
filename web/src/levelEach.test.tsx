// What is levelled by itself (recording.normalizeBy): beside Even out loudness on the Recording tab, and in each
// system's card for its own. `npm test`.
import { card, choice, shown } from "./setupTest.tsx";
import assert from "node:assert/strict";
import { test } from "node:test";

const LEVEL = "Level each";

test("Calls are levelled whole unless each transmission is asked for", () => {
  assert.deepEqual(choice(shown("recording"), LEVEL), { options: ["Call", "Transmission"], picked: "call", off: false });
  assert.equal(choice(shown("recording", (c) => (c.recording.normalizeBy = "transmission")), LEVEL).picked, "transmission");
});

test("With loudness not evened out, there's nothing to choose", () => {
  assert.equal(choice(shown("recording", (c) => (c.recording.normalizeAudio = false)), LEVEL).off, true);
});

test("A system follows the Recording tab or has its own", () => {
  assert.deepEqual(choice(card("p25", {}), LEVEL), { options: ["As Recording (Call)", "Call", "Transmission"], picked: "", off: false });
  assert.equal(choice(card("p25", { normalizeBy: "transmission" }), LEVEL).picked, "transmission");
  assert.equal(choice(card("p25", { normalizeAudio: false }), LEVEL).off, true);
});
