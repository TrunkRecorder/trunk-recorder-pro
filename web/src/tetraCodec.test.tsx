// A TETRA system's card in Setup says whether the speech codec's tables were found, and
// where to put them while the recorder has the system's `noCodec` problem (Setup.tsx `TetraCodec`),
// which is also on the to-do list. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeSystem } from "./config.ts";
import { snapshot, transport } from "./controller.ts";
import type { PlatformInfo } from "./protocol.ts";
import { SystemCard } from "./Setup.tsx";
import { waiting } from "./todo.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");

test("TETRA: Setup says the codec's tables are missing, with ETSI's link and the folder, and lists it to do; found, it says so", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "metro", type: "tetra", controlChannelsHz: [390_012_500] } as never)];
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const id = snapshot().config!.systems[0].id!;
  const noCodec = [{ about: { of: "system" as const, id }, level: "warning" as const, what: { kind: "noCodec" as const }, since: 1 }];
  const host = (tetraCodec: unknown, problems: typeof noCodec = []) => transport.onMessage({ type: "host", t: 1, values: {}, platform: { tetraCodec } as unknown as PlatformInfo, problems });
  host(null);
  assert.doesNotMatch(text(renderToString(<SystemCard c={c} i={0} />)), /Speech codec/, "not looked for yet: nothing said");
  host({ folder: "/home/me/trunk-pro/tetra-codec", found: false, problem: "no such folder" });
  assert.doesNotMatch(text(renderToString(<SystemCard c={c} i={0} />)), /Speech codec/, "no problem judged: nothing said");
  assert.deepEqual(waiting(snapshot()), []);
  host({ folder: "/home/me/trunk-pro/tetra-codec", found: false, problem: "no such folder" }, noCodec);
  assert.deepEqual(waiting(snapshot()).map((w) => [w.title, w.target]), [["Speech codec for metro", "codec-metro"]], "the to-do goes to the field");
  const missing = renderToString(<SystemCard c={c} i={0} />);
  assert.match(missing, /id="need-codec-metro"/);
  assert.match(text(missing), /Speech codec Needs setup: TETRA calls are followed, but not recorded\./);
  assert.match(text(missing), /V1\.3\.3 and download en_30039502v010303p0\.zip/, "the version tested, named");
  assert.match(missing, /href="https:\/\/www\.etsi\.org\/deliver\/etsi_en\/300300_300399\/30039502\/"/);
  assert.match(text(missing), /\/home\/me\/trunk-pro\/tetra-codec/);
  assert.match(text(missing), /no such folder/);
  host({ folder: "/home/me/trunk-pro/tetra-codec", found: true, problem: null });
  assert.match(text(renderToString(<SystemCard c={c} i={0} />)), /Speech codec Found: ETSI's tables, in \/home\/me\/trunk-pro\/tetra-codec/);
});
