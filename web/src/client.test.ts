// client.js's TrunkClient (docs/api/client.js): what a page made with it can call. `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { TrunkClient } from "../../docs/api/client.js";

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
