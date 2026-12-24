// client.js's TrunkClient (docs/api/client.js): what a page made with it can call. `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { socketUrl, TrunkClient, userUnitName, withUnitName } from "../../docs/api/client.js";

test("no field of a client hides one of its methods (this.calls once replaced calls(query))", (t) => {
  // (It connects at once, and retries until closed.)
  const rec = new TrunkClient({ server: "localhost:1" });
  t.after(() => rec.close());
  const methods = Object.getOwnPropertyNames(TrunkClient.prototype).filter((m) => m !== "constructor");
  assert.deepEqual(Object.keys(rec).filter((k) => methods.includes(k)), []);
  assert.equal(typeof rec.queryCalls, "function");
  assert.ok(Array.isArray(rec.calls), "rec.calls: the calls on the air");
});

test("an interface under a path on the recorder's port uses its own API there, not the built-in interface's", (t) => {
  const at = (href: string, opts = {}) => {
    const before = Object.getOwnPropertyDescriptor(globalThis, "location");
    Object.defineProperty(globalThis, "location", { value: new URL(href), configurable: true });
    try {
      const rec = new TrunkClient(opts);
      t.after(() => rec.close());
      return [rec.wsUrl, rec.callUrl("dcfd/a")];
    } finally {
      if (before) Object.defineProperty(globalThis, "location", before);
      else delete (globalThis as { location?: unknown }).location;
    }
  };
  assert.deepEqual(at("https://localhost:1/ui/wall/"), ["wss://localhost:1/ui/wall/api/ws", "https://localhost:1/ui/wall/calls/dcfd/a.wav"]);
  assert.deepEqual(at("http://localhost:1/ui/wall/sub/page.html?x=1"), ["ws://localhost:1/ui/wall/api/ws", "http://localhost:1/ui/wall/calls/dcfd/a.wav"]);
  assert.deepEqual(at("http://localhost:1/sub/ui/wall/"), ["ws://localhost:1/api/ws", "http://localhost:1/calls/dcfd/a.wav"], "on its own port");
  assert.deepEqual(at("http://localhost:1/ui/wall/", { server: "localhost:2" }), ["ws://localhost:2/api/ws", "http://localhost:2/calls/dcfd/a.wav"], "told which");
});

test("client.js names radios as the recorder does (units.rs, by the cases both are tested on)", () => {
  type Rows = [string, string][];
  const cases = JSON.parse(readFileSync(new URL("../../crates/trunk-core/src/trunk/unit_names.json", import.meta.url), "utf8")) as {
    names: { why: string; rows: Rows; units: Record<string, string | null> }[];
    edits: { why: string; rows: Rows; unit: number; name: string; after: [string, string, "by" | null][] }[];
  };
  const read = (rows: Rows) => rows.map(([unit, name]) => ({ unit, name }));
  for (const c of cases.names) {
    const rows = read(c.rows);
    const cache = new WeakMap();
    for (const [unit, name] of Object.entries(c.units)) assert.equal(userUnitName(cache, rows, Number(unit)) ?? null, name, `${c.why}: ${unit}`);
  }
  const by = { from: "edited", at: 50 };
  for (const c of cases.edits) {
    const after = withUnitName(read(c.rows), c.unit, c.name, by) as { unit: string; name: string; origin?: typeof by }[];
    assert.deepEqual(after.map((r) => [r.unit, r.name, r.origin ? "by" : null]), c.after, c.why);
  }
});

test("the socket's address: TLS, the token, and compressed text when the recorder is elsewhere", () => {
  assert.equal(socketUrl("localhost:8080"), "ws://localhost:8080/api/ws");
  assert.equal(socketUrl("pi.local:8080", { secure: true }), "wss://pi.local:8080/api/ws?deflate=1");
  assert.equal(socketUrl("pi.local:8080", { token: "trp_a b", deflate: false }), "ws://pi.local:8080/api/ws?token=trp_a%20b");
});
