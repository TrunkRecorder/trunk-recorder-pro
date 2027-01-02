// A site's lock in Setup offers every field the recorder enforces for its kind (the generated
// table's `siteLock`, from the recorder's `site_fields`), so a lock a neighbour added from the
// air can be seen and cleared (Setup.tsx `SiteCard`). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, normalizeSystem } from "./config.ts";
import { transport } from "./controller.ts";
import { SystemCard } from "./Setup.tsx";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");

test("TETRA: a site locked to a neighbour's address shows its MCC, network and location area, and can be cleared", () => {
  const c = defaultConfig();
  const sys = normalizeSystem({ shortName: "metro", type: "tetra", controlChannelsHz: [390_012_500] } as never);
  // (As the dashboard's or the survey's Add writes a TETRA neighbour.)
  sys.sites.push({ ...sys.sites[0], name: "metro-402", controlChannelsHz: [390_112_500], expect: { mcc: 310, network: 42, site: 402 } });
  c.systems = [sys];
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const html = renderToString(<SystemCard c={c} i={0} />);
  assert.match(text(html), /Site lock MCC 310 · Network 42 · Site 402/, "the whole lock, named");
  for (const label of ["MCC", "Network", "Site"]) assert.match(html, new RegExp(`aria-label="${label}"[^>]*value="(310|42|402)"|value="(310|42|402)"[^>]*aria-label="${label}"`), `a ${label} field with its value`);
  assert.match(text(html), /Clear the lock/);
});
