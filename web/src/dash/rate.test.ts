// A source's delivered rate, as the RF page's card and the warning say it: a stream's 8 kHz audio
// in kS/s (in MS/s it read "Delivering 0.01 of 0.01 MS/s"), a radio's in MS/s; off as far as the
// recorder warns at. `npm test`.
import "../testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { snapshot } from "../controller.ts";
import type { Problem } from "../protocol.ts";
import { deliveredRate, problemText } from "./data.ts";

test("a stream's rate is in kS/s, a radio's in MS/s", () => {
  assert.equal(deliveredRate(7012, 8000).text, "7.01 of 8 kS/s");
  assert.equal(deliveredRate(2_399_800, 2_400_000).text, "2.400 of 2.400 MS/s");
  const p: Problem = { about: { of: "source", id: 1 }, level: "warning", what: { kind: "rateOff", measuredHz: 7012, rateHz: 8000 }, since: 0 };
  assert.equal(problemText(snapshot(), p), "Delivering 7.01 of 8 kS/s");
});

test("off as far as the recorder's warning", () => {
  assert.equal(deliveredRate(8000 * 1.049, 8000).off, false);
  assert.equal(deliveredRate(8000 * 0.94, 8000).off, true);
  assert.equal(deliveredRate(0, 8000).off, false, "not measured yet");
});
