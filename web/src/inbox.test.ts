// Compressed text in client.js (docs/api/client.js): a type 4 frame inflates to its JSON, a
// connection's messages keep their order around one, and who asks for it (`?deflate=1`). `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { deflateRawSync } from "node:zlib";
import { FRAME, Inbox, TrunkClient, deflateWanted, inflateText } from "../../docs/api/client.js";
import { WsTransport } from "./transport.ts";

/** `text` as the recorder sends it to a connection that asked: [4] then raw deflate. */
const deflated = (text: string): ArrayBuffer => {
  const z = deflateRawSync(Buffer.from(text));
  const out = new Uint8Array(1 + z.length);
  out[0] = FRAME.deflatedText;
  out.set(z, 1);
  return out.buffer;
};

const audio = (): ArrayBuffer => new Uint8Array([FRAME.pcm, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).buffer;

test("a type 4 frame inflates to its text; anything else isn't one", async () => {
  const text = JSON.stringify({ type: "status", x: "a".repeat(5000) });
  assert.equal(await inflateText(deflated(text)), text);
  assert.equal(inflateText(audio()), null);
  assert.equal(inflateText(new ArrayBuffer(0)), null);
});

test("messages are given in the order they came, text waiting for compressed text before it", async () => {
  const got: string[] = [];
  const inbox = new Inbox((t: string) => got.push(JSON.parse(t).type), () => got.push("audio"));
  inbox.handle(JSON.stringify({ type: "first" }));
  assert.deepEqual(got, ["first"], "nothing waiting: at once");
  inbox.handle(deflated(JSON.stringify({ type: "config", pad: "x".repeat(4000) })));
  inbox.handle(JSON.stringify({ type: "phase" }));
  inbox.handle(audio());
  inbox.handle(deflated(JSON.stringify({ type: "hello", pad: "y".repeat(4000) })));
  assert.deepEqual(got, ["first"], "behind the compressed one");
  await new Promise((r) => setTimeout(r, 50));
  assert.deepEqual(got, ["first", "config", "phase", "audio", "hello"]);
  inbox.handle(JSON.stringify({ type: "after" }));
  assert.deepEqual(got.at(-1), "after", "caught up: at once again");
});

test("a connection's close waits for what's still inflating", async () => {
  const got: string[] = [];
  const inbox = new Inbox((t: string) => got.push(JSON.parse(t).type), () => {});
  inbox.drain(() => got.push("closed"));
  assert.deepEqual(got.splice(0), ["closed"], "nothing waiting: at once");
  inbox.handle(deflated(JSON.stringify({ type: "status", pad: "x".repeat(4000) })));
  inbox.handle(JSON.stringify({ type: "quit" }));
  await new Promise<void>((done) => inbox.drain(() => (got.push("closed"), done())));
  assert.deepEqual(got, ["status", "quit", "closed"]);
});

test("a closed inbox gives nothing more, not even what was inflating", async () => {
  const got: string[] = [];
  const inbox = new Inbox((t: string) => got.push(t), () => {});
  inbox.handle(deflated(JSON.stringify({ type: "late", pad: "z".repeat(4000) })));
  inbox.close();
  inbox.handle("{}");
  await new Promise((r) => setTimeout(r, 50));
  assert.deepEqual(got, []);
});

test("compressed text is asked for of a recorder on another computer, not of this one", (t) => {
  for (const host of ["localhost:8080", "127.0.0.1:8080", "[::1]:8080", "LOCALHOST"]) assert.equal(deflateWanted(host), false, host);
  for (const host of ["pi.local:8080", "192.168.1.104:8080", "recorder.tail1234.ts.net"]) assert.equal(deflateWanted(host), true, host);
  const near = new TrunkClient({ server: "localhost:1" });
  const far = new TrunkClient({ server: "pi.invalid:1", token: "trp_x" });
  const off = new TrunkClient({ server: "pi.invalid:1", deflate: false });
  t.after(() => [near, far, off].forEach((c) => c.close()));
  assert.equal(near.wsUrl, "ws://localhost:1/api/ws");
  assert.equal(far.wsUrl, "ws://pi.invalid:1/api/ws?token=trp_x&deflate=1");
  assert.equal(off.wsUrl, "ws://pi.invalid:1/api/ws");
});

/** A WebSocket the test drives: what the recorder sends, then the close. */
class FakeSocket {
  static OPEN = 1;
  static last: FakeSocket;
  readyState = 1;
  binaryType = "";
  onopen?: () => void;
  onmessage?: (ev: { data: unknown }) => void;
  onclose?: () => void;
  constructor() {
    FakeSocket.last = this;
  }
  send() {}
  close() {}
  /** A long (so compressed) message, `quit`, and the close right behind them. */
  quit() {
    this.onmessage?.({ data: deflated(JSON.stringify({ type: "padding", pad: "x".repeat(4000) })) });
    this.onmessage?.({ data: JSON.stringify({ type: "quit" }) });
    this.onclose?.();
  }
}

test("a quit behind a compressed message is heard before the close, by the interface and by TrunkClient", async (t) => {
  const real = globalThis.WebSocket;
  globalThis.WebSocket = FakeSocket as unknown as typeof WebSocket;
  t.after(() => (globalThis.WebSocket = real));
  const settle = () => new Promise((r) => setTimeout(r, 50));

  const got: string[] = [];
  const ui = new WsTransport("ws://pi.invalid/api/ws?deflate=1");
  ui.onMessage = (m) => got.push(m.type);
  ui.onConnection = (up) => got.push(up ? "up" : "down");
  FakeSocket.last.quit();
  await settle();
  ui.close();
  assert.deepEqual(got, ["padding", "quit", "down"]);

  const client = new TrunkClient({ server: "pi.invalid:1" });
  t.after(() => client.close());
  let exited = false;
  client.on("quit", () => (exited = true));
  FakeSocket.last.quit();
  await settle();
  assert.equal(exited, true);
});
