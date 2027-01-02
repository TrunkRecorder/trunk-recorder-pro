// The clock times the dashboard labels things with (fmt.ts). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { readdirSync, readFileSync } from "node:fs";
import { levelOf } from "./charts.tsx";
import { ZONES } from "./dash/data.ts";
import { axisAt, clockAt, dateAt, hex } from "./fmt.ts";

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

/** The interface's own files (not tests, not generated) with a line `re` finds. */
function filesWith(re: RegExp): string[] {
  const dir = new URL(".", import.meta.url);
  const files = readdirSync(dir, { recursive: true, encoding: "utf8" }).filter((f) => /\.tsx?$/.test(f) && !/\.gen\.ts$|test/i.test(f) && !f.includes("pkg"));
  return files.filter((f) => readFileSync(new URL(f, dir), "utf8").split("\n").some((l) => re.test(l)));
}

test("an id in hex, and none", () => {
  assert.deepEqual([hex(0xbee00), hex(0x3), hex(0x3, 4), hex(0), hex(null), hex(undefined, 4)], ["BEE00", "3", "0003", "0", "—", "—"]);
});

test("a figure's level is by the recorder's lines: from a line up when high is bad, under it when low is", () => {
  const at = (zone: readonly [number, number], ...v: (number | null)[]) => v.map((x) => levelOf(x, zone));
  assert.deepEqual(at(ZONES.decoded, 100, 90, 89.9, 70, 69, null), ["ok", "ok", "warn", "warn", "bad", undefined], "as controlPoor: over 10% lost, over 30%");
  assert.deepEqual(at(ZONES.snr, 15, 14, 8, 7), ["ok", "warn", "warn", "bad"]);
  assert.deepEqual(at(ZONES.voiceLost, 0, 1.9, 2, 8), ["ok", "ok", "warn", "bad"]);
  assert.deepEqual(at(ZONES.queue, 49, 50, 99, 100), ["ok", "warn", "warn", "bad"]);
  assert.deepEqual(at(ZONES.diskDays, 7, 6.9, 0), ["ok", "warn", "warn"], "no worse than a warning");
});

test("no page has lines of its own for a figure's colour, nor a date format of its own", () => {
  // (Two lines and two colours in one expression, numbers written in it: `x < 8 ? "bad" : x < 15 ? "warn" : …`.)
  assert.deepEqual(filesWith(/[<>]=? *([2-9]|\d{2,})[\d.]* \? "(ok|warn|bad)" : [^,}]*[<>]=? *\d[\d.]* \? "/), []);
  assert.deepEqual(filesWith(/new Date\([^)]*\)+\.toLocale/), []);
});
