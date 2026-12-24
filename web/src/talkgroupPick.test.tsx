// Which talkgroups (TalkgroupPick.tsx): a system's recorded talkgroups (#350) and a delay
// rule's, one control, matched by the recorder's own rules. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { pickMode, savedPick, TalkgroupPicker } from "./TalkgroupPick.tsx";
import { talkgroupsPicked } from "./rules.ts";
import { talkgroupProblem } from "./fieldText.ts";
import type { Talkgroup } from "./protocol.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/&quot;/g, '"').replace(/\s+/g, " ");

const row = (number: number, alphaTag: string, ignore = false): Talkgroup => ({ number, mode: "D", alphaTag, description: "", tag: "", category: "", priority: 1, preferredNac: 0, preferredSite: "", ignore });

test("Switching what's typed carries over: only 1001 is all but 1001, and back; unused lists are kept", () => {
  assert.deepEqual(pickMode({ talkgroupMode: "only", talkgroupAllow: ["1001"] }, "allBut"), { talkgroupMode: "allBut", talkgroupDeny: ["1001"] });
  assert.deepEqual(pickMode({ talkgroupMode: "allBut", talkgroupDeny: ["2????"] }, "only"), { talkgroupMode: "only", talkgroupAllow: ["2????"] });
  assert.deepEqual(pickMode({ talkgroupMode: "allBut", talkgroupDeny: ["9"] }, "all"), { talkgroupMode: "all", talkgroupDeny: ["9"] }, "kept, unused, as the SDK keeps it");
  assert.equal(savedPick({ talkgroupMode: "all", talkgroupAllow: [] }), undefined, "every talkgroup and nothing kept: nothing saved");
});

test("The recorder's own match and check: numbers, ranges, patterns", () => {
  const { picked, problem } = talkgroupsPicked({ talkgroupMode: "allBut", talkgroupDeny: ["2????", "1500-1599"] }, [101, 20002, 1550, 30000]);
  assert.equal(problem, null);
  assert.deepEqual(picked, [true, false, false, true]);
  assert.match(talkgroupsPicked({ talkgroupMode: "only" }, [1]).problem ?? "", /Only these/);
  assert.match(talkgroupProblem(["101", "2x??"]) ?? "", /"2x\?\?" isn't a talkgroup/);
  assert.equal(talkgroupProblem(["101", " 1000 - 1099", "507*"]), null);
});

test("#350: all but the dynamic talkgroups, with the file's names and what's left out", () => {
  const names = [row(101, "FD Dispatch"), row(102, "PD Main"), row(20002, ""), row(20004, ""), row(999, "Junk", true)];
  const html = renderToString(<TalkgroupPicker label="Talkgroups recorded" value={{ talkgroupMode: "allBut", talkgroupDeny: ["2????", "102"] }} names={names} onChange={() => {}} />);
  const t = text(html);
  assert.match(html, /role="radio" aria-checked="true" class="on">All but these</);
  assert.match(t, /2\?\?\?\? 2 match/, "a pattern says how many of the file's it takes");
  assert.match(html, /title="20002 \n20004 "/, "and which, on hover");
  assert.match(t, /102 PD Main/, "a number, its name");
  assert.match(t, /1 of 4 in the file 3 left out/, "Ignore rows aren't counted: they're never recorded");
  assert.match(html, /placeholder="Search 5 talkgroups by name or number, or type 2\?\?\?\?, 20000-29999"/, "the file's talkgroups are found by name or number");
  assert.match(html, /aria-label="Add to All but these"/);
  assert.doesNotMatch(html, /aria-label="Add to Only these"/, "no allow list for all but");
  const every = text(renderToString(<TalkgroupPicker label="Talkgroups recorded" value={undefined} names={[]} onChange={() => {}} />));
  assert.match(every, /Every talkgroup it hears/);
  const empty = text(renderToString(<TalkgroupPicker label="Talkgroups recorded" value={{ talkgroupMode: "only" }} names={names} onChange={() => {}} />));
  assert.match(empty, /Only these None yet: add the talkgroups below/, "nothing listed yet: the list says what to do");
  assert.doesNotMatch(empty, /list the talkgroups for/, "not an error to shout before anything's been picked (Start still refuses, in the recorder's words)");
  assert.match(empty, /\+ Leave some of these out/, "exceptions are offered, not always shown");
});

test("A delay rule picks its talkgroups with the same control, and what's in effect reads its pick", async () => {
  const { RuleTable } = await import("./Delays.tsx");
  const { delaysInEffect } = await import("./rules.ts");
  const names = [row(1001, "FD Ops"), row(1002, "PD Main")];
  // (The table reads the config, for the systems a rule can be for, and a system's talkgroup file, for its names.)
  const { transport } = await import("./controller.ts");
  const { defaultConfig, newSystem } = await import("./config.ts");
  const shown = defaultConfig();
  shown.systems.push(newSystem(shown, { shortName: "dcfd" }));
  transport.onMessage({ type: "config", config: shown, version: 1 });
  transport.onMessage({ type: "talkgroups", system: "dcfd", talkgroups: names });
  const html = renderToString(<RuleTable rows={[{ at: 0, i: 0, r: { talkgroups: { talkgroupMode: "allBut", talkgroupDeny: ["1001"] }, delayS: 1800 } }]} plugins={[]} />);
  assert.match(html, /role="radiogroup" aria-label="Delay 1&#x27;s talkgroups"/, "the shared picker, one per rule");
  assert.match(html, /role="radio" aria-checked="true" class="on">All but these</);
  assert.match(text(html), /1001 FD Ops/, "an entry with its name from the system's file");
  const c = {
    systems: [{ shortName: "dcfd", pluginDelays: [{ delayS: 600 }, { talkgroups: { talkgroupMode: "only", talkgroupAllow: ["1001"] }, delayS: 0 }, { talkgroups: { talkgroupMode: "all", talkgroupAllow: ["2000"] }, delayS: 60 }] }],
    conventional: [],
  } as unknown as Parameters<typeof delaysInEffect>[0];
  assert.deepEqual(delaysInEffect(c, "openmhz", "dcfd"), { restS: 600, own: [{ talkgroups: ["1001"], delayS: 0 }] }, "only 1001 narrows the system's 10 min; a list its mode doesn't use is left out: the third rule is every talkgroup's, and narrows nothing");
});
