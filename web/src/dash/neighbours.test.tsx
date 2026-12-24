import "../testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, newSystem, siteAddress } from "../config.ts";
import { addSite, snapshot, transport } from "../controller.ts";
import type { AdjacentSite, FromRecorder } from "../protocol.ts";
import type { RunningSite } from "./data.ts";
import { Neighbours, neighbours } from "./Systems.tsx";

test("TETRA: neighbouring sites not set up here, and adding one goes to the system announcing it", () => {
  const c = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "tet", type: "tetra", controlChannelsHz: [858_562_500] }));
  const at = (site: number, network: number, freqHz: number): AdjacentSite => ({ identity: { mcc: 310, network, site }, freqHz });
  const cell: RunningSite = {
    index: 0, siteId: 1, key: "sys/tet", name: "tet", shortName: "tet", systemId: c.systems[0].id!, label: "tet", nowS: 10, controlChannelHz: 858_562_500, source: 0, identity: { mcc: 310, network: 42, colorCode: 17, site: 401 },
    good: 100, bad: 0, modulation: null, activeCalls: 0, recording: 0, callsConcluded: 0, mismatch: null,
    adjacent: [at(401, 42, 858_562_500), at(402, 42, 857_762_500), at(5, 7, 410_006_250)],
  };
  const greeting: FromRecorder[] = [
    { type: "state", phase: "running", error: null, ended: false, restartNeeded: false },
    { type: "config", config: c, version: 1 },
    { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers", "plugins", "interfaces", "host", "keys", "history"] },
  ];
  for (const m of greeting) transport.onMessage(m);
  const s = snapshot();
  const found = neighbours(s.config!, [cell], []);
  assert.deepEqual(found.map((n) => siteAddress(n.a.identity, n.type)), ["MCC 310 · Network 42 · Site 402", "MCC 310 · Network 7 · Site 5"], "its own isn't one");
  const page = renderToString(<Neighbours s={s} sites={[cell]} />).replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
  assert.match(page, /MCC 310 · Network 42 · Site 402 · 857\.7625.*MCC 310 · Network 7 · Site 5 · 410\.0062\d* inter-system/);
  addSite([857_762_500], found[0].a.identity, "tetra", { shortName: "tet", same: true });
  addSite([410_006_250], found[1].a.identity, "tetra", { shortName: "tet", same: false });
  const [own, other] = snapshot().config!.systems;
  assert.deepEqual([own.sites.length, own.sites[1].name, own.sites[1].controlChannelsHz], [2, "tet-402", [857_762_500]]);
  assert.deepEqual([own.sites[1].expect.mcc, own.sites[1].expect.network, own.sites[1].expect.site], [310, 42, 402]);
  assert.deepEqual([other.type, other.sites[0].controlChannelsHz], ["tetra", [410_006_250]], "another network's: a system of its own");
});
