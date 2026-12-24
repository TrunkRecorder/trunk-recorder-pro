// The interface protocol (src/protocol.ts) as JSON Schema: docs/api/
// protocol.schema.json, which the server serves at /api/schema and its tests
// check every message against. protocol.ts is the source; run `npm run
// schema` after changing it (`npm run schema -- --check` fails if stale).
//
// The config's number ranges are the recorder's (crates/trunk-app/src/limits.rs,
// written to src/limits.gen.ts by its test): each is put on its property as
// `minimum` / `maximum`. A range whose property isn't in the schema fails.

import { createGenerator } from "ts-json-schema-generator";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const out = new URL("../../docs/api/protocol.schema.json", import.meta.url);
// (fileURLToPath, not .pathname: on Windows the latter is "/D:/…", which TypeScript can't open.)
const gen = createGenerator({
  path: fileURLToPath(new URL("../src/protocol.ts", import.meta.url)),
  tsconfig: fileURLToPath(new URL("../tsconfig.json", import.meta.url)),
  skipTypeCheck: true,
  additionalProperties: false,
  expose: "export",
  topRef: true,
  jsDoc: "extended",
});

const definitions = {};
for (const type of ["FromRecorder", "ToRecorder"]) Object.assign(definitions, gen.createSchema(type).definitions);
const sorted = Object.fromEntries(Object.entries(definitions).sort(([a], [b]) => a.localeCompare(b)));
const schema = {
  $schema: "http://json-schema.org/draft-07/schema#",
  title: "Trunk Recorder Pro interface protocol",
  description:
    "The JSON messages on the WebSocket /api/ws. FromRecorder: server → client; ToRecorder: client → server. " +
    "Generated from web/src/protocol.ts — see docs/api/README.md.",
  definitions: sorted,
};
// Each range on its property, by type and path ("Recording.m4a.bitrateKbps"); Recording's rules on
// RecordingOverride's too (Partial<RecordingRules>: what a system sets again for itself).
const limitsText = readFileSync(new URL("../src/limits.gen.ts", import.meta.url), "utf8");
const limits = [...limitsText.matchAll(/^\s*"([^"]+)": \[(-?[\d.]+), (-?[\d.]+)\],$/gm)].map(([, at, min, max]) => [at, Number(min), Number(max)]);
if (limits.length === 0) throw new Error("src/limits.gen.ts holds no ranges");
// (A range is only the recorder's: one typed into protocol.ts, an @minimum / @maximum, fails.)
const typed = [];
const walk = (node, path) => {
  if (node === null || typeof node !== "object") return;
  if (typeof node.minimum === "number" || typeof node.maximum === "number") typed.push(path);
  for (const [k, v] of Object.entries(node)) walk(v, `${path}.${k}`);
};
walk(sorted, "definitions");
if (typed.length) throw new Error(`protocol.ts types a range (${typed.join(", ")}): ranges are crates/trunk-app/src/limits.rs's`);
const alike = { Recording: ["RecordingOverride"] };
const propertyAt = (type, path) => path.reduce((node, k) => node?.properties?.[k], sorted[type]);
for (const [at, minimum, maximum] of limits) {
  const [type, ...path] = at.split(".");
  const prop = propertyAt(type, path);
  if (!prop) throw new Error(`src/limits.gen.ts: ${at} isn't in protocol.ts (a range of crates/trunk-app/src/limits.rs names a property that isn't there)`);
  for (const p of [prop, ...(alike[type] ?? []).map((t) => propertyAt(t, path)).filter(Boolean)]) Object.assign(p, { minimum, maximum });
}
const text = JSON.stringify(schema, null, 2) + "\n";

if (process.argv.includes("--check")) {
  let old = "";
  try {
    old = readFileSync(out, "utf8");
  } catch {}
  if (old !== text) {
    console.error("docs/api/protocol.schema.json is out of date with src/protocol.ts or src/limits.gen.ts: run `npm run schema` in web/.");
    process.exit(1);
  }
} else writeFileSync(out, text);
