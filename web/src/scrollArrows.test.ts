import assert from "node:assert/strict";
import { test } from "node:test";
import { moreEachWay } from "./ScrollArrows.tsx";

test("a sideways row's arrows: none when it fits, else at each end with more past it", () => {
  const at = (scrollLeft: number, scrollWidth = 900) => moreEachWay({ scrollLeft, clientWidth: 390, scrollWidth });
  assert.deepEqual(at(0, 390), { left: false, right: false });
  assert.deepEqual(at(0), { left: false, right: true });
  assert.deepEqual(at(200), { left: true, right: true });
  assert.deepEqual(at(510), { left: true, right: false });
  // Fractions of a pixel, and Safari's bounce past either end.
  assert.deepEqual(at(508.6), { left: true, right: false });
  assert.deepEqual(at(-30), { left: false, right: true });
});
