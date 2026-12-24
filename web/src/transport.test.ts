// The connection to the recorder (transport.ts): a tab that wasn't running
// doesn't show what was queued for it as live, it reconnects. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { TrunkClient, behind } from "../../docs/api/client.js";
import { WsTransport } from "./transport.ts";

/** The sockets opened, newest last: each says what it was told and whether it was closed. */
const sockets: Socket[] = [];
class Socket {
  binaryType = "";
  onopen: (() => void) | null = null;
  onmessage: ((ev: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  closed = false;
  constructor() {
    sockets.push(this);
  }
  send(): void {}
  close(): void {
    this.closed = true;
  }
}

test("a message after 30 s of nothing closes the connection, unseen; one after 2 s is taken", (t) => {
  (globalThis as Record<string, unknown>).WebSocket = Socket;
  t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  const tr = new WsTransport("ws://test");
  const seen: unknown[] = [];
  tr.onMessage = (m) => seen.push(m);
  const ws = sockets.at(-1)!;
  ws.onopen!();
  const status = (t: number) => ws.onmessage?.({ data: JSON.stringify({ type: "host", t }) });
  status(1);
  t.mock.timers.tick(2_000);
  status(2);
  assert.equal(seen.length, 2);
  t.mock.timers.tick(31_000);
  status(3);
  assert.equal(seen.length, 2, "the backlog isn't shown");
  assert.ok(ws.closed, "it reconnects instead");
  status(4);
  assert.equal(seen.length, 2, "nor what follows it");
  tr.close();
});

test("host statuses falling behind the server's clock close the connection; a steady lag doesn't", (t) => {
  (globalThis as Record<string, unknown>).WebSocket = Socket;
  t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  const tr = new WsTransport("ws://test");
  const seen: unknown[] = [];
  tr.onMessage = (m) => seen.push(m);
  const ws = sockets.at(-1)!;
  ws.onopen!();
  const status = (t: number) => ws.onmessage?.({ data: JSON.stringify({ type: "host", t }) });
  // The server's clock 5 min off this one: only a change in the lag counts.
  let server = 1_000 + 300;
  for (let i = 0; i < 5; i++, server += 2) {
    status(server);
    t.mock.timers.tick(2_000);
  }
  assert.equal(seen.length, 5);
  assert.ok(!ws.closed);
  // Taken in at half the rate they were sent: each 2 s here is 1 s of the server's.
  for (let i = 0; i < 12 && !ws.closed; i++, server += 1) {
    status(server);
    t.mock.timers.tick(2_000);
  }
  assert.ok(ws.closed, "it reconnects once 10 s behind");
  assert.ok(seen.length < 17, "and stops showing the backlog");
  tr.close();
});

test("behind: more than 10 s past the least lag on the connection", () => {
  assert.ok(!behind(300_000, 310_000), "10 s is still live");
  assert.ok(behind(300_000, 310_001));
  assert.ok(!behind(-5_000, -4_000), "a server clock ahead of this one is no different");
});

test("a reconnected connection measures its lag afresh: the old one's least isn't held against it", (t) => {
  (globalThis as Record<string, unknown>).WebSocket = Socket;
  t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: 1_000_000 });
  const tr = new WsTransport("ws://test");
  const seen: unknown[] = [];
  tr.onMessage = (m) => seen.push(m);
  const open = () => {
    const ws = sockets.at(-1)!;
    ws.onopen!();
    return { ws, status: (t: number) => ws.onmessage?.({ data: JSON.stringify({ type: "host", t }) }) };
  };
  const first = open();
  first.status(1_000);
  t.mock.timers.tick(2_000);
  first.status(1_002 - 20);
  assert.ok(first.ws.closed, "20 s behind: dropped");
  first.ws.onclose!();
  t.mock.timers.tick(500);
  // The server's clock now a minute behind this one (restarted, set back): a steady lag all the same.
  const second = open();
  assert.notEqual(second.ws, first.ws, "it reconnected");
  for (let i = 0, server = 1_002 - 60; i < 5; i++, server += 2) {
    second.status(server);
    t.mock.timers.tick(2_000);
  }
  assert.ok(!second.ws.closed, "no reconnecting over and over");
  assert.equal(seen.length, 6);
  tr.close();
});

// ── live audio: PCM, or Opus when the recorder sends it and this browser decodes it ──────────────────────

/** A socket that keeps what it was sent (and says it is open), for the `listen`s. */
class Wire {
  static OPEN = 1;
  readyState = 1;
  binaryType = "";
  onopen: (() => void) | null = null;
  onmessage: ((ev: { data: string | ArrayBuffer }) => void) | null = null;
  onclose: (() => void) | null = null;
  closed = false;
  sent: Record<string, unknown>[] = [];
  constructor() {
    wires.push(this);
  }
  send(d: string): void {
    this.sent.push(JSON.parse(d));
  }
  close(): void {
    this.closed = true;
  }
  say(m: unknown): void {
    this.onmessage?.({ data: JSON.stringify(m) });
  }
}
const wires: Wire[] = [];

/** WebCodecs' AudioDecoder as far as client.js uses it: every packet decodes to 20 ms at once. */
class Decoder {
  constructor(private init: { output: (d: unknown) => void }) {}
  static async isConfigSupported() {
    return { supported: true };
  }
  configure(): void {}
  decode(): void {
    this.init.output({ numberOfFrames: 160, sampleRate: 8000, copyTo: (d: Float32Array) => d.fill(0.5), close() {} });
  }
  close(): void {}
}

/** The globals of a browser that has WebCodecs, put back after the test. */
function webCodecs(t: { after: (f: () => void) => void }): void {
  const g = globalThis as Record<string, unknown>;
  const was = { AudioDecoder: g.AudioDecoder, EncodedAudioChunk: g.EncodedAudioChunk, WebSocket: g.WebSocket };
  Object.assign(g, { AudioDecoder: Decoder, EncodedAudioChunk: class {}, WebSocket: Wire });
  t.after(() => {
    for (const [k, v] of Object.entries(was)) {
      if (v === undefined) delete g[k];
      else g[k] = v;
    }
  });
}

/** Until the probe of the browser's decoder (a few promises) has answered. */
const settle = () => new Promise((r) => setImmediate(r));

const codecs = (w: Wire) => w.sent.map((m) => m.codec);

test("live audio is asked for as PCM until the recorder is known to send Opus, then as Opus", async (t) => {
  webCodecs(t);
  const tr = new WsTransport("ws://test");
  const ws = wires.at(-1)!;
  ws.onopen!();
  tr.send({ type: "listen", on: true, filters: [{ system: "dcfd" }] });
  ws.say({ type: "hello", capabilities: ["calls", "audioOpus"] });
  tr.send({ type: "listen", on: true, filters: [{ system: "dcfd", talkgroup: 101 }] });
  assert.deepEqual(codecs(ws), [undefined, undefined], "before the browser's decoder has been tried: PCM");
  await settle();
  assert.deepEqual(codecs(ws), [undefined, undefined, "opus"], "then the last one again, as Opus");
  assert.deepEqual(ws.sent[2].filters, [{ system: "dcfd", talkgroup: 101 }]);
  tr.send({ type: "listen", on: true });
  tr.send({ type: "listen", on: true, voice: true, audio: false });
  tr.send({ type: "listen", on: false });
  assert.deepEqual(codecs(ws).slice(3), ["opus", undefined, undefined], "no audio, or none at all: no codec");
  tr.close();
});

test("a recorder that doesn't send Opus is asked for nothing it doesn't know", async (t) => {
  webCodecs(t);
  const tr = new WsTransport("ws://test");
  const ws = wires.at(-1)!;
  ws.onopen!();
  tr.send({ type: "listen", on: true });
  ws.say({ type: "hello", capabilities: ["calls"] });
  await settle();
  tr.send({ type: "listen", on: true, filters: [{ talkgroup: 5 }] });
  assert.deepEqual(codecs(ws), [undefined, undefined]);
  tr.close();
});

test("a new connection asks as PCM again until its own hello says Opus", async (t) => {
  webCodecs(t);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const tr = new WsTransport("ws://test");
  const first = wires.at(-1)!;
  first.onopen!();
  first.say({ type: "hello", capabilities: ["audioOpus"] });
  await settle();
  first.onclose!();
  t.mock.timers.tick(500);
  const second = wires.at(-1)!;
  assert.notEqual(second, first, "it reconnected");
  second.onopen!();
  tr.send({ type: "listen", on: true });
  assert.deepEqual(codecs(second), [undefined]);
  second.say({ type: "hello", capabilities: ["audioOpus"] });
  await settle();
  assert.deepEqual(codecs(second), [undefined, "opus"]);
  tr.close();
});

test("audio comes out as chunks, from PCM frames and from Opus ones, in order", async (t) => {
  webCodecs(t);
  const tr = new WsTransport("ws://test");
  const ws = wires.at(-1)!;
  ws.onopen!();
  const heard: { callId: number; talkgroup: number; samples: number }[] = [];
  tr.onAudio = (c) => heard.push({ callId: c.callId, talkgroup: c.talkgroup, samples: c.samples.length });
  const pcm = new ArrayBuffer(11 + 2 * 3);
  const p = new DataView(pcm);
  p.setUint8(0, 2);
  p.setUint32(3, 7, true);
  p.setUint32(7, 101, true);
  const opus = new ArrayBuffer(13 + 2 + 4);
  const o = new DataView(opus);
  o.setUint8(0, 3);
  o.setUint32(3, 8, true);
  o.setUint32(7, 202, true);
  o.setUint16(11, 1, true);
  o.setUint16(13, 4, true);
  ws.onmessage!({ data: pcm });
  ws.onmessage!({ data: opus });
  assert.deepEqual(heard, [
    { callId: 7, talkgroup: 101, samples: 3 },
    { callId: 8, talkgroup: 202, samples: 160 },
  ]);
  tr.close();
});

test("TrunkClient's live audio goes as Opus the same way, once its connection knows; opus: false keeps PCM", async (t) => {
  webCodecs(t);
  const rec = new TrunkClient({ server: "pi.invalid:1" });
  const ws = wires.at(-1)!;
  ws.onopen!();
  rec.listen({ system: "dcfd" });
  ws.say({ type: "hello", capabilities: ["audioOpus"] });
  await settle();
  assert.deepEqual(codecs(ws), [undefined, undefined, "opus"], "PCM, again at hello, then as Opus");
  rec.listen({ opus: false });
  await settle();
  assert.deepEqual(codecs(ws).slice(3), ["pcm"], "asked for PCM: kept PCM");
  rec.close();
});
