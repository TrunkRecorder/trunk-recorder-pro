// Setup, once the recorder has answered an edit (setupEditing.tsx): what's being
// edited is still open. (A file of its own: a sweep leaves things to happen
// later, such as going to a tab.) `npm test`.
import { isOpen, opened, savedVersion, shown, uploader } from "./setupEditing.tsx";
import { acted, click, later, pick, type } from "./testDom.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { snapshot, transport } from "./controller.ts";

test("a signal's Kind: its new fields are there to fill in, and still are once the recorder has saved it (#510)", async () => {
  const { at } = opened("systems", { conventional: [] });
  const kind = () => at.querySelector("[aria-label=Kind]")!;
  assert.ok(at.querySelector('[aria-label="Tone, Hz"]'), "a beep's");
  pick(kind(), "dtmf");
  assert.ok(at.querySelector("[aria-label=Digits]"), "DTMF's");
  type(at.querySelector("[aria-label=Digits]")!, "911");
  const before = savedVersion();
  await later(400);
  assert.ok(savedVersion() > before, "saved, and the recorder's copy back");
  assert.equal((at.querySelector("[aria-label=Digits]") as HTMLInputElement | null)?.value, "911");
  assert.equal(snapshot().config!.systems[0].signals![1].digits, "911");
});

test("a plugin's section for a system, open for what it needs, stays open once that's filled in", () => {
  const { at } = opened("plugins", {});
  const section = at.querySelector('[data-card="plugsys:up:1:county"]')!;
  assert.ok(isOpen(section), "open by itself: it needs a System ID");
  type([...section.querySelectorAll("input")][0], "7");
  acted(() => transport.onMessage({ type: "plugins", encoderFound: null, plugins: [uploader([])] }));
  assert.ok(isOpen(section) && shown(section));
  click(section.querySelector(".fold-toggle")!);
  assert.ok(!isOpen(section), "until it's closed");
});
