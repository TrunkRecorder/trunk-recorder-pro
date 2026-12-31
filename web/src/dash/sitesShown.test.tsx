// The sites picked on a system's Radio system page, used as a person does:
// whose calls, lost calls and control messages show, one pick for all. `npm test`.
import { acted, click, mount } from "../testDom.ts";
import "../testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { defaultConfig, newSystem } from "../config.ts";
import { setView, transport, type AppState } from "../controller.ts";
import type { CallView, DroppedCall, LogLine } from "../protocol.ts";
import type { DashSite, DashSystem } from "./data.ts";
import { ActiveCalls, Log, usePickedSites } from "./Calls.tsx";
import { LostCalls, RadioPage } from "./Radio.tsx";

const line = (site: string | undefined, text: string, kind = "grant"): LogLine => ({ timeS: 1, kind, text, system: "dcfd", ...(site === undefined ? {} : { site }) });
const call = (id: number, site: string, state: CallView["state"], alsoOn: string[] = []) => ({ id, system: 0, systemName: "dcfd", site, alsoOn, talkgroup: 100 + id, alphaTag: "", freqHz: 851_600_000, slot: null, state, reason: state === "recording" ? null : "encrypted", sources: [], startS: 10 - id }) as unknown as CallView;
const lost = (callNum: number, site: string) => ({ callNum, system: "dcfd", site, talkgroup: 200 + callNum, alphaTag: "", freqHz: 851_600_000, startTime: 1, lengthS: 2, stage: "notRecorded", why: "noRecorder" }) as DroppedCall;
const s = {
  // (Call 2 is on two sites: each site's copy is a call of its own.)
  calls: [call(1, "dcfd", "recording"), call(2, "dcfd", "recording", ["south"]), call(3, "south", "monitoring", ["dcfd"])],
  log: { dcfd: [line("dcfd", "one's grant"), line("south", "two's grant"), line("south", "two's join", "affiliation"), line("west", "three's grant"), line(undefined, "an alias", "alias")] },
  dropped: [lost(1, "dcfd"), lost(2, "south")],
  units: {}, unitNames: {}, mdcUnits: {}, talkgroups: {}, config: null, status: null, listen: false, listenSystem: null, listenTalkgroup: null, nowPlaying: null,
} as unknown as AppState;
/** (`ran`: the name it runs with, renamed in Setup since.) */
const site = (id: number, name: string, ran = name) => ({ id, name, key: "", status: { name: ran } }) as unknown as DashSite;
const three = [site(1, "dcfd"), site(2, "southside", "south"), site(3, "west")];

function Page({ sites: of }: { sites: DashSite[] }) {
  const sys = { id: 1, name: "dcfd", kind: "p25", sites: of } as unknown as DashSystem;
  const sites = usePickedSites()(sys);
  return (
    <>
      <ActiveCalls s={s} sys={sys} sites={sites} />
      <Log s={s} sys={sys} sites={sites} />
      <LostCalls s={s} sys={sys} sites={sites} />
    </>
  );
}

const card = (at: HTMLElement, i: 0 | 1 | 2) => at.querySelectorAll<HTMLElement>(".site-pick")[i];
const button = (at: HTMLElement, name: string) => [...at.querySelectorAll("button")].find((b) => b.textContent === name)!;
/** The lines shown, oldest first: each from its text on. */
const lines = (at: HTMLElement) => [...at.querySelectorAll(".log-lines > div")].map((d) => /(one's|two's|three's|an) \w+$/.exec(d.textContent!)![0]).reverse();
const calls = (at: HTMLElement) => [...at.querySelectorAll(".panel table.calls tbody .tg")].map((x) => Number(x.textContent));

test("Radio: the sites picked are whose calls and control messages show, picked on either card", () => {
  const { at } = mount(<Page sites={three} />);
  const every = ["one's grant", "two's grant", "three's grant", "an alias"];
  assert.deepEqual([calls(at), lines(at)], [[101, 102, 103], every]);
  // Picked on the log, by the name the site runs with: Active calls follows.
  click(button(card(at, 1), "southside"));
  assert.deepEqual([calls(at), lines(at)], [[103], ["two's grant"]]);
  assert.equal(button(card(at, 0), "southside").getAttribute("aria-pressed"), "true");
  assert.equal(at.querySelector(".panel-head .count")!.textContent, "1 of 3");
  // With Recording only: that site has none.
  const [recordingOnly] = at.querySelectorAll("input[type=checkbox]");
  click(recordingOnly);
  assert.match(at.textContent!, /None recording right now/);
  click(recordingOnly);
  // With Unit activity: that site's too.
  const unitActivity = [...at.querySelectorAll("label")].find((l) => l.textContent === "Unit activity")!.querySelector("input")!;
  click(unitActivity);
  assert.deepEqual(lines(at), ["two's grant", "two's join"]);
  click(unitActivity);
  // Picked on Active calls: the log follows.
  click(button(card(at, 0), "west"));
  assert.deepEqual(lines(at), ["two's grant", "three's grant"]);
  click(button(card(at, 0), "southside"));
  assert.match(at.textContent!, /No calls on the picked sites right now/);
  // Every one picked is All again, the lines of no site with them.
  click(button(card(at, 0), "southside"));
  click(button(card(at, 0), "dcfd"));
  assert.equal(button(card(at, 1), "All").getAttribute("aria-pressed"), "true");
  assert.deepEqual([calls(at), lines(at)], [[101, 102, 103], every]);
});

test("Radio: a system of one site has nothing to pick", () => {
  const { at } = mount(<Page sites={three.slice(0, 1)} />);
  assert.equal(at.querySelector(".site-pick"), null);
  assert.deepEqual([calls(at).length, lines(at).length], [3, 4]);
});

test("Radio: Lost calls follows the pick, and stays to pick from when the picked sites lost none", () => {
  const { at } = mount(<Page sites={three} />);
  const lostCard = () => [...at.querySelectorAll("section.card")].find((c) => /^Lost calls/.test(c.textContent!))!;
  const rows = () => lostCard().querySelectorAll("tbody tr").length;
  assert.equal(rows(), 2);
  click(button(card(at, 0), "southside"));
  assert.deepEqual([rows(), lostCard().querySelector(".count")!.textContent], [1, "1 of 2"]);
  assert.match(lostCard().textContent!, /202/);
  click(button(card(at, 2), "southside"));
  click(button(card(at, 2), "west"));
  assert.match(lostCard().textContent!, /0 of 2.*None lost on the picked sites/);
  assert.deepEqual(lines(at), ["three's grant"], "picked on Lost calls: the log follows");
});

test("Radio: a stopped log with lines, none of them to show, says why, not to press Play", () => {
  const only = (log: LogLine[]) => ({ ...s, log: { dcfd: log } }) as AppState;
  const say = (state: AppState) => {
    const Only = () => {
      const sys = { id: 1, name: "dcfd", kind: "p25", sites: three } as unknown as DashSystem;
      return <Log s={state} sys={sys} sites={usePickedSites()(sys)} />;
    };
    const { at } = mount(<Only />);
    click(button(at, "southside"));
    return at.querySelector(".log-empty")!.textContent!;
  };
  assert.match(say(only([line("dcfd", "one's grant")])), /No control messages from the picked sites/);
  assert.match(say(only([line("south", "two's join", "affiliation")])), /Only unit activity so far/);
  assert.match(say(only([])), /▶ Play shows/);
});

test("Radio: the pick is there on coming back from a talkgroup's, a radio's or another system's page, each system's its own", () => {
  const c = defaultConfig();
  let id = 0;
  for (const [i, name] of ["dcfd", "metro"].entries()) {
    const sys = newSystem(c, { shortName: name, controlChannelsHz: [851_000_000 + i * 1_000_000] });
    sys.sites.push({ ...sys.sites[0], name: `${name}-south` });
    sys.id = i + 1;
    for (const x of sys.sites) x.id = ++id;
    c.systems.push(sys);
  }
  transport.onMessage({ type: "config", config: c, version: 1 });
  setView("radio", "dcfd");
  const { at } = mount(<RadioPage />);
  const on = () => [...card(at, 0).querySelectorAll("button[aria-pressed=true]")].map((b) => b.textContent);
  const go = (...path: (string | number)[]) => acted(() => setView("radio", ...path));
  click(button(card(at, 0), "dcfd-south"));
  for (const page of [["tg", 100], ["unit", 7]]) {
    go("dcfd", ...page);
    assert.equal(at.querySelector(".site-pick"), null, "another page");
    go("dcfd");
    assert.deepEqual(on(), ["dcfd-south"]);
  }
  go("metro");
  assert.deepEqual(on(), ["All"]);
  click(button(card(at, 0), "metro"));
  go("dcfd");
  assert.deepEqual(on(), ["dcfd-south"]);
  click(button(card(at, 0), "All"));
  go("metro");
  assert.deepEqual(on(), ["metro"], "All of one system leaves another's");
});
