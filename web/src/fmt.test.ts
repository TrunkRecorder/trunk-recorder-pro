// The clock times the dashboard labels things with (fmt.ts). `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { axisAt, clockAt, dateAt } from "./fmt.ts";

const sec = (d: Date) => d.getTime() / 1000;

test("clockAt is the browser's own time format, with the day when it isn't today", () => {
  const now = new Date();
  const time = (d: Date, secs = false) => d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", ...(secs ? { second: "2-digit" } : {}) });
  assert.equal(clockAt(sec(now)), time(now));
  assert.equal(clockAt(sec(now), true), time(now, true));
  const before = new Date(now.getTime() - 3 * 86400_000);
  assert.equal(clockAt(sec(before)), `${before.toLocaleDateString([], { weekday: "short" })} ${time(before)}`);
});

test("axisAt: the clock within a week, else the date, with the year past 300 days and the hour when asked", () => {
  const d = new Date(2026, 2, 12, 14, 5);
  assert.equal(axisAt(sec(d), 3600), clockAt(sec(d)));
  assert.equal(axisAt(sec(d), 30 * 86400), d.toLocaleString([], { day: "numeric", month: "short" }));
  assert.equal(axisAt(sec(d), 400 * 86400), d.toLocaleString([], { day: "numeric", month: "short", year: "2-digit" }));
  assert.equal(axisAt(sec(d), 30 * 86400, true), d.toLocaleString([], { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }));
});

test("labelling thousands of cells is cheap: a table of hourly strips is drawn on every message", () => {
  const t0 = performance.now();
  for (let i = 0; i < 5000; i++) clockAt(1_700_000_000 + i * 3600);
  for (let i = 0; i < 5000; i++) dateAt(1_700_000_000 + i * 3600);
  // (A formatter made on each call took about 0.25 ms of these: 2.5 s; made once, a small part of that.)
  assert.ok(performance.now() - t0 < 1000, `10000 labels took ${Math.round(performance.now() - t0)} ms`);
});
