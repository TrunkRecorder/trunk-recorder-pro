// Compressed text in client.js (docs/api/client.js): a type 4 frame inflates to its JSON, a
// connection's messages keep their order around one, and who asks for it (`?deflate=1`). `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { deflateRawSync } from "node:zlib";
import { CLOSING, Connection, FRAME, Inbox, TrunkClient, closedWhy, deflateWanted, inflateText } from "../../docs/api/client.js";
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
  onmessage?: ((ev: { data: unknown }) => void) | null;
  onclose?: (ev: { code: number }) => void;
  closedWith: number | null = null;
  constructor() {
    FakeSocket.last = this;
  }
  send() {}
  close(code = 1005) {
    this.closedWith = code;
  }
  /** A long (so compressed) message, a short one, and the close right behind them, saying it quit. */
  quit() {
    this.onmessage?.({ data: deflated(JSON.stringify({ type: "padding", pad: "x".repeat(4000) })) });
    this.onmessage?.({ data: JSON.stringify({ type: "notice", message: "Stopping" }) });
    this.onclose?.({ code: CLOSING.quit });
  }
}

/** The fake socket in place of the real one, for the test. */
function fakeSockets(t: { after: (f: () => void) => void }): void {
  const real = globalThis.WebSocket;
  globalThis.WebSocket = FakeSocket as unknown as typeof WebSocket;
  t.after(() => (globalThis.WebSocket = real));
}
const settle = () => new Promise((r) => setTimeout(r, 50));

test("a close says why: its code's name in CLOSING, else lost", () => {
  assert.deepEqual([4000, 4001, 4002, 4003, 4004, 4005].map(closedWhy), ["quit", "behind", "access", "refused", "unserved", "update"]);
  assert.deepEqual([1000, 1005, 1006, undefined].map(closedWhy), ["lost", "lost", "lost", "lost"]);
});

test("the close comes after what was still inflating, and says the recorder quit: the interface and TrunkClient", async (t) => {
  fakeSockets(t);
  const got: string[] = [];
  const ui = new WsTransport("ws://pi.invalid/api/ws?deflate=1");
  ui.onMessage = (m) => got.push(m.type);
  ui.onConnection = (up, why) => got.push(up ? "up" : `down: ${why}`);
  FakeSocket.last.quit();
  await settle();
  ui.close();
  assert.deepEqual(got, ["padding", "notice", "down: quit"]);

  const client = new TrunkClient({ server: "pi.invalid:1" });
  t.after(() => client.close());
  const seen: string[] = [];
  client.on("notice", () => seen.push("notice"));
  client.on("closed", (why: string) => seen.push(`closed: ${why}, exited ${client.exited}`));
  FakeSocket.last.quit();
  await settle();
  assert.deepEqual(seen, ["notice", "closed: quit, exited true"]);
});

test("a connection closed for good gives nothing more, not even what was inflating, and doesn't reconnect", async (t) => {
  fakeSockets(t);
  const got: string[] = [];
  const conn = new Connection("ws://pi.invalid/api/ws", { message: (m: { type: string }) => got.push(m.type), closed: (why: string) => got.push(why) });
  const ws = FakeSocket.last;
  ws.onmessage?.({ data: deflated(JSON.stringify({ type: "padding", pad: "x".repeat(4000) })) });
  conn.close();
  ws.onclose?.({ code: 1005 });
  await settle();
  assert.deepEqual(got, ["lost"]);
  assert.equal(FakeSocket.last, ws, "no new socket");
});

test("a recorder that quit is tried again after 5 s; a lost connection sooner", (t) => {
  fakeSockets(t);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const conn = new Connection("ws://pi.invalid/api/ws", { message: () => {} });
  t.after(() => conn.close());
  const first = FakeSocket.last;
  first.onclose?.({ code: 1006 });
  t.mock.timers.tick(500);
  const second = FakeSocket.last;
  assert.notEqual(second, first, "lost: again in 0.5 s");
  second.onclose?.({ code: CLOSING.quit });
  t.mock.timers.tick(4_999);
  assert.equal(FakeSocket.last, second, "quit: not yet");
  t.mock.timers.tick(1);
  assert.notEqual(FakeSocket.last, second, "quit: after 5 s");
});
