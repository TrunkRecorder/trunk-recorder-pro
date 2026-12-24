// Live audio as Opus, in client.js (docs/api/client.js): reading a type 3 frame, decoding it (against a
// stand-in for WebCodecs' AudioDecoder) in order with the PCM frames around it, and when a client asks the
// recorder for Opus at all. `npm test`; the real decoder is tried in a browser (the listen-opus checks).
import assert from "node:assert/strict";
import { test } from "node:test";

const url = new URL("../../docs/api/client.js", import.meta.url).href;
let n = 0;
/** client.js as a module of its own: it keeps what it learned of the browser's decoder. */
const load = async (): Promise<any> => import(`${url}?${++n}`);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** A type 3 frame: ids, then each packet. */
function opusFrame(call: number, packets: number[][], system = 2, tg = 4321): ArrayBuffer {
  const size = 13 + packets.reduce((a, p) => a + 2 + p.length, 0);
  const buf = new ArrayBuffer(size);
  const v = new DataView(buf);
  v.setUint8(0, 3);
  v.setUint16(1, system, true);
  v.setUint32(3, call, true);
  v.setUint32(7, tg, true);
  v.setUint16(11, packets.length, true);
  let at = 13;
  for (const p of packets) {
    v.setUint16(at, p.length, true);
    new Uint8Array(buf, at + 2, p.length).set(p);
    at += 2 + p.length;
  }
  return buf;
}

/** A type 2 frame of `count` samples all `value`. */
function pcmFrame(call: number, count: number, value = 1000): ArrayBuffer {
  const buf = new ArrayBuffer(11 + 2 * count);
  const v = new DataView(buf);
  v.setUint8(0, 2);
  v.setUint16(1, 2, true);
  v.setUint32(3, call, true);
  v.setUint32(7, 4321, true);
  for (let i = 0; i < count; i++) v.setInt16(11 + 2 * i, value, true);
  return buf;
}

class FakeData {
  numberOfChannels = 1;
  closed = false;
  constructor(
    public numberOfFrames: number,
    public sampleRate: number,
    private value: number,
  ) {}
  copyTo(dest: Float32Array) {
    dest.fill(this.value);
  }
  close() {
    this.closed = true;
  }
}

/** WebCodecs' AudioDecoder as far as the client uses it: packets wait until the test lets the decoder answer. */
class FakeDecoder {
  static all: FakeDecoder[] = [];
  static supported = true;
  static fail = false;
  pending: { data: Uint8Array }[] = [];
  closed = false;
  configured: unknown = null;
  constructor(public init: { output: (d: FakeData) => void; error: (e: unknown) => void }) {
    if (FakeDecoder.fail) throw new Error("no decoder");
    FakeDecoder.all.push(this);
  }
  static async isConfigSupported() {
    return { supported: FakeDecoder.supported };
  }
  configure(c: unknown) {
    this.configured = c;
  }
  decode(chunk: { data: Uint8Array }) {
    this.pending.push(chunk);
  }
  close() {
    this.closed = true;
  }
  /** Answer `count` of the waiting packets: each one 20 ms (`rate` 48000: as a browser that decodes at 48 kHz); a packet's first byte / 100 is its level. */
  answer(count = this.pending.length, rate = 8000) {
    for (const p of this.pending.splice(0, count)) this.init.output(new FakeData((rate / 8000) * 160, rate, p.data[0] / 100));
  }
}

class FakeChunk {
  data: Uint8Array;
  timestamp: number;
  constructor(init: { data: Uint8Array; timestamp: number }) {
    this.data = init.data;
    this.timestamp = init.timestamp;
  }
}

const g = globalThis as any;
const was = { AudioDecoder: g.AudioDecoder, EncodedAudioChunk: g.EncodedAudioChunk, WebSocket: g.WebSocket };

/** The page's globals, as a browser with (or without) WebCodecs has them, put back after the test. */
function browser(t: { after: (f: () => void) => void }, webCodecs: boolean) {
  FakeDecoder.all = [];
  FakeDecoder.supported = true;
  FakeDecoder.fail = false;
  if (webCodecs) Object.assign(g, { AudioDecoder: FakeDecoder, EncodedAudioChunk: FakeChunk });
  else delete g.AudioDecoder;
  t.after(() => {
    for (const k of Object.keys(was) as (keyof typeof was)[]) {
      if (was[k] === undefined) delete g[k];
      else g[k] = was[k];
    }
  });
}

test("an Opus frame is read; one cut short, or of PCM, isn't", async () => {
  const { parseOpusFrame, decodeAudioFrame } = await load();
  const f = parseOpusFrame(opusFrame(7, [[1, 2, 3], [4], []]));
  assert.deepEqual({ ...f, packets: f.packets.map((p: Uint8Array) => [...p]) }, { system: 2, callId: 7, talkgroup: 4321, packets: [[1, 2, 3], [4], []] });
  assert.equal(parseOpusFrame(opusFrame(7, [[1, 2, 3]]).slice(0, 15)), null, "cut inside a packet");
  assert.equal(parseOpusFrame(pcmFrame(7, 3)), null);
  assert.equal(decodeAudioFrame(opusFrame(7, [[1]])), null, "decodeAudioFrame is the PCM's");
  assert.equal(decodeAudioFrame(pcmFrame(7, 3)).samples.length, 3);
});

test("a frame is one chunk of what its packets decode to, and PCM behind it waits its turn", async (t) => {
  browser(t, true);
  const { AudioReceiver } = await load();
  const got: any[] = [];
  const r = new AudioReceiver((c: any) => got.push(c));
  assert.equal(r.handle(opusFrame(7, [[10], [20], [30]])), true);
  const [dec] = FakeDecoder.all;
  assert.deepEqual(dec.configured, { codec: "opus", sampleRate: 8000, numberOfChannels: 1 });
  assert.equal(dec.pending.length, 3);
  r.handle(pcmFrame(7, 80));
  r.handle(pcmFrame(8, 40)); // another call: not held
  assert.deepEqual(got.map((c) => [c.callId, c.samples.length]), [[8, 40]]);
  dec.answer(2);
  assert.equal(got.length, 1, "two of three packets: the frame isn't whole");
  dec.answer(1);
  assert.deepEqual(got.map((c) => [c.callId, c.samples.length]), [[8, 40], [7, 480], [7, 80]], "the PCM after the Opus it followed");
  assert.deepEqual([got[1].system, got[1].talkgroup], [2, 4321]);
  assert.deepEqual([got[1].samples[0], got[1].samples[160], got[1].samples[479]].map((x) => Math.round(x * 100)), [10, 20, 30]);
  // With nothing waiting, PCM goes straight through.
  r.handle(pcmFrame(7, 16));
  assert.equal(got.length, 4);
});

test("a decoder that answers at 48 kHz is brought down to 8", async (t) => {
  browser(t, true);
  const { AudioReceiver } = await load();
  const got: any[] = [];
  const r = new AudioReceiver((c: any) => got.push(c));
  r.handle(opusFrame(7, [[50], [50]]));
  FakeDecoder.all[0].answer(2, 48000);
  assert.equal(got[0].samples.length, 320);
  assert.ok(got[0].samples.every((x: number) => Math.abs(x - 0.5) < 1e-6));
});

test("a call's decoder is closed when it's quiet, and every one on reset", async (t) => {
  browser(t, true);
  const { AudioReceiver } = await load();
  const r = new AudioReceiver(() => {});
  r.idleMs = 10;
  r.handle(opusFrame(1, [[1]]));
  await sleep(30);
  r.handle(opusFrame(2, [[1]]));
  assert.deepEqual(FakeDecoder.all.map((d) => d.closed), [true, false], "call 1 was quiet too long");
  r.reset();
  assert.deepEqual(FakeDecoder.all.map((d) => d.closed), [true, true]);
});

test("with no decoder, an Opus frame is let go, not thrown", async (t) => {
  browser(t, true);
  FakeDecoder.fail = true;
  const { AudioReceiver } = await load();
  const got: any[] = [];
  const r = new AudioReceiver((c: any) => got.push(c));
  assert.equal(r.handle(opusFrame(7, [[1]])), true);
  assert.equal(got.length, 0);
  r.handle(pcmFrame(7, 4));
  assert.equal(got.length, 1, "PCM is still heard");
});

/** WebSocket, as a recorder's end of it. */
class FakeSocket {
  static all: FakeSocket[] = [];
  readyState = 0;
  binaryType = "";
  sent: any[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((ev: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  constructor(public url: string) {
    FakeSocket.all.push(this);
  }
  send(s: string) {
    this.sent.push(JSON.parse(s));
  }
  close() {
    this.readyState = 3;
    this.onclose?.();
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  say(m: unknown) {
    this.onmessage?.({ data: JSON.stringify(m) });
  }
}

/** A client listening as `want` says, greeted by a recorder with `capabilities`; the `listen` messages it sent, in order. */
async function listened(t: any, webCodecs: boolean, capabilities: string[], want: unknown) {
  browser(t, webCodecs);
  (globalThis as any).WebSocket = FakeSocket;
  FakeSocket.all = [];
  const { TrunkClient } = await load();
  const rec = new TrunkClient({ server: "recorder:8080" });
  t.after(() => rec.close());
  rec.listen(want);
  const ws = FakeSocket.all[0];
  ws.open();
  ws.say({ type: "hello", version: "test", platform: "test", api: 1, access: "listen", surveyBands: [], capabilities });
  await sleep(10);
  return ws.sent.filter((m) => m.type === "listen");
}

test("a recorder that offers Opus is asked for it by a browser that can decode it, after PCM", async (t) => {
  const sent = await listened(t, true, ["calls", "audioOpus"], { system: 3, talkgroup: 101 });
  assert.equal(sent.at(-1).codec, "opus");
  assert.deepEqual(sent.filter((m) => !m.codec).map((m) => m.filters), [[{ system: 3, talkgroup: 101 }], [{ system: 3, talkgroup: 101 }]], "PCM asked for until it's known");
  assert.equal(sent.at(-1).on, true);
});

test("PCM stays: a recorder from before Opus, a browser without WebCodecs, or a page that asks for PCM", async (t) => {
  assert.ok((await listened(t, true, ["calls"], {})).every((m) => !m.codec), "recorder without audioOpus");
  assert.ok((await listened(t, false, ["audioOpus"], {})).every((m) => !m.codec), "browser without AudioDecoder");
  assert.ok((await listened(t, true, ["audioOpus"], { opus: false })).every((m) => m.codec === "pcm"), "page said no: PCM, by name");
  assert.ok((await listened(t, true, ["audioOpus"], { voice: true, audio: false })).every((m) => !m.codec), "no audio to send");
  // A browser that has the API but not Opus in it.
  browser(t, true);
  FakeDecoder.supported = false;
  (globalThis as any).WebSocket = FakeSocket;
  FakeSocket.all = [];
  const { TrunkClient } = await load();
  const rec = new TrunkClient({ server: "recorder:8080" });
  t.after(() => rec.close());
  rec.listen({});
  FakeSocket.all[0].open();
  FakeSocket.all[0].say({ type: "hello", version: "test", platform: "test", api: 1, access: "listen", surveyBands: [], capabilities: ["audioOpus"] });
  await sleep(10);
  assert.ok(FakeSocket.all[0].sent.filter((m) => m.type === "listen").every((m) => !m.codec), "AudioDecoder without Opus");
});

test("listen sends filters alone: one system / talkgroup is a list of one, nothing is every call", async (t) => {
  const f = (system: number | null, talkgroup: number | null = null) => ({ system, talkgroup });
  const last = async (want: unknown) => {
    const m = (await listened(t, false, [], want)).at(-1);
    assert.ok(!("system" in m) && !("talkgroup" in m), "no system / talkgroup of its own");
    return m.filters;
  };
  assert.deepEqual(await last({ filters: [f(3, 101), f(5)] }), [f(3, 101), f(5)]);
  assert.deepEqual(await last({ system: 3, talkgroup: 5 }), [f(3, 5)]);
  assert.deepEqual(await last({ talkgroup: 5 }), [f(null, 5)]);
  assert.deepEqual(await last({}), [], "every call");
});

test("a chunk's system number is its short name and its id, by the status; unknown, neither", async () => {
  const { systemId, systemName } = await load();
  const status = { systemNames: ["wmata", "dcfd"], systemIds: [5, 3] };
  assert.deepEqual([systemName(status, 1), systemId(status, 1), systemId(status, 0)], ["dcfd", 3, 5]);
  assert.deepEqual([systemName(status, 2), systemId(status, 2), systemId(null, 0)], ["", null, null]);
});

test("listenWants: any filter matches, a filter's missing part takes any, none is every call", async () => {
  const { listenWants } = await load();
  const filters = [{ system: 3, talkgroup: 101 }, { system: 5 }, { talkgroup: 7 }];
  assert.ok(listenWants(filters, 3, 101) && listenWants(filters, 5, 5) && listenWants(filters, 8, 7));
  assert.ok(!listenWants(filters, 3, 102) && !listenWants(filters, 8, 8) && !listenWants(filters, null, 101));
  assert.ok(listenWants([], 8, 8));
});
