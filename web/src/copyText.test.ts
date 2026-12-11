// Copying to the clipboard (inputs.tsx copyText): over plain HTTP there's no navigator.clipboard,
// so the access token's Copy button copies a selection instead. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { copyText } from "./inputs.tsx";

test("Over plain HTTP the text is copied as a selection, and the helper element goes", async () => {
  const g = globalThis as Record<string, unknown>;
  const added: { value: string; selected: boolean; removed: boolean }[] = [];
  let copied = "";
  g.window = { isSecureContext: false };
  Object.defineProperty(globalThis, "navigator", { value: {}, configurable: true });
  g.document = {
    body: { append: (el: (typeof added)[number]) => added.push(el) },
    createElement: () => {
      const el = { value: "", selected: false, removed: false, style: {}, setAttribute() {}, select: () => (el.selected = true), remove: () => (el.removed = true) };
      return el;
    },
    execCommand: (c: string) => {
      const el = added.at(-1)!;
      copied = c === "copy" && el.selected ? el.value : "";
      return copied !== "";
    },
  };
  assert.equal(await copyText("trp_abc"), true);
  assert.equal(copied, "trp_abc");
  assert.equal(added[0].removed, true);
  // Over HTTPS, the Clipboard API.
  let written = "";
  g.window = { isSecureContext: true };
  Object.defineProperty(globalThis, "navigator", { value: { clipboard: { writeText: async (t: string) => void (written = t) } }, configurable: true });
  assert.equal(await copyText("trp_def"), true);
  assert.equal(written, "trp_def");
  assert.equal(added.length, 1, "no selection needed");
});
