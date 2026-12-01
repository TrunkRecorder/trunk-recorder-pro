// A TETRA system's card in Setup says whether the speech codec's tables were found, and
// where to put them when they weren't (Setup.tsx `TetraCodec`). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeSystem } from "./config.ts";
import { transport } from "./controller.ts";
import type { PlatformInfo } from "./protocol.ts";
import { SystemCard } from "./Setup.tsx";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");

test("TETRA: Setup says the codec's tables are missing, with ETSI's link and the folder; found, it says so", () => {
  const c = defaultConfig();
  c.systems = [normalizeSystem({ shortName: "metro", type: "tetra", controlChannelsHz: [390_012_500] } as never)];
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const host = (tetraCodec: unknown) => transport.onMessage({ type: "host", t: 1, values: {}, platform: { tetraCodec } as unknown as PlatformInfo, problems: [] });
  host(null);
  assert.doesNotMatch(text(renderToString(<SystemCard c={c} i={0} />)), /Speech codec/, "not looked for yet: nothing said");
  host({ folder: "/home/me/trunk-pro/tetra-codec", found: false, problem: "no such folder" });
  const missing = renderToString(<SystemCard c={c} i={0} />);
  assert.match(text(missing), /Speech codec Not set up: TETRA calls are followed, but not recorded\./);
  assert.match(text(missing), /V1\.3\.3 and download en_30039502v010303p0\.zip/, "the version tested, named");
  assert.match(missing, /href="https:\/\/www\.etsi\.org\/deliver\/etsi_en\/300300_300399\/30039502\/"/);
  assert.match(text(missing), /\/home\/me\/trunk-pro\/tetra-codec/);
  assert.match(text(missing), /no such folder/);
  host({ folder: "/home/me/trunk-pro/tetra-codec", found: true, problem: null });
  assert.match(text(renderToString(<SystemCard c={c} i={0} />)), /Speech codec Found: ETSI's tables, in \/home\/me\/trunk-pro\/tetra-codec/);
});
