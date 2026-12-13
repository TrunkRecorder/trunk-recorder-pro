// The config's ranges as Setup holds and states them (limits.ts). `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { range, rangeText, within } from "./limits.ts";

test("a typed value is held to the recorder's range, and the hint says it", () => {
  assert.deepEqual(range("Recording.maxRecorders"), [1, 256]);
  assert.equal(within("Recording.maxRecorders", 500), 256);
  assert.equal(within("Recording.digitalLevelDb", -30), -20);
  assert.equal(within("Conventional.squelchDb", 12), 12, "in range: as typed");
  assert.equal(rangeText("Channel.bandwidthKhz"), "4–20");
});
