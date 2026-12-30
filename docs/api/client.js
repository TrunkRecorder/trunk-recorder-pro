// client.js — a small client for Trunk Recorder Pro's API (README.md beside
// it). No dependencies: works in browsers and in Node 22+. A recorder serves
// it at /api/client.js, so an interface it serves can just
//
//   import { TrunkClient, LivePlayer } from "/api/client.js";
//
// It keeps the connection up (reconnecting), keeps the recorder's state
// (config, phase, status, calls on the air, recorded calls), re-sends what a
// connection asked for after reconnecting, and plays live audio. The message
// shapes are FromRecorder / ToRecorder in protocol.ts (/api/protocol.ts).

/** What a binary message from the recorder is: its first byte. */
export const FRAME = { pcm: 2, opus: 3, deflatedText: 4 };

/** The short name of the system a call or live-audio chunk names by number (`status.systemNames`); "" if unknown. */
export const systemName = (status, system) => status?.systemNames?.[system] ?? "";

/** The id (the config's) of the system a call or live-audio chunk names by number (`status.systemIds`); null if unknown. */
export const systemId = (status, system) => status?.systemIds?.[system] ?? null;

/**
 * A live-audio frame of PCM (binary message, type 2) → { system, callId, talkgroup, samples }
 * (Float32Array, 8000 per second), or null if it isn't one.
 */
export function decodeAudioFrame(buf) {
  const v = new DataView(buf);
  if (buf.byteLength < 11 || v.getUint8(0) !== FRAME.pcm) return null;
  const samples = new Float32Array((buf.byteLength - 11) >> 1);
  for (let i = 0; i < samples.length; i++) samples[i] = v.getInt16(11 + 2 * i, true) / 32768;
  return { system: v.getUint16(1, true), callId: v.getUint32(3, true), talkgroup: v.getUint32(7, true), samples };
}

/**
 * A live-audio frame of Opus (type 3) → { system, callId, talkgroup, packets } (each packet a
 * Uint8Array: 20 ms of the call, 8 kHz mono), or null if it isn't one.
 */
export function parseOpusFrame(buf) {
  const v = new DataView(buf);
  if (buf.byteLength < 13 || v.getUint8(0) !== FRAME.opus) return null;
  const n = v.getUint16(11, true);
  const packets = [];
  let at = 13;
  for (let i = 0; i < n; i++) {
    if (at + 2 > buf.byteLength) return null;
    const len = v.getUint16(at, true);
    if (at + 2 + len > buf.byteLength) return null;
    packets.push(new Uint8Array(buf, at + 2, len));
    at += 2 + len;
  }
  return { system: v.getUint16(1, true), callId: v.getUint32(3, true), talkgroup: v.getUint32(7, true), packets };
}

/**
 * Whether a `listen` of `filters` ([{ system, talkgroup }, …]) wants a call of talkgroup `tg` of the
 * system with id `systemId`: any of them matches it (a filter without a system or a talkgroup takes any), or
 * there are none (every call). The recorder's rule.
 */
export function listenWants(filters, systemId, tg) {
  return !filters.length || filters.some((f) => (f.system == null || f.system === systemId) && (f.talkgroup == null || f.talkgroup === tg));
}

/**
 * A message as sent on a connection: a `listen` for audio asks for Opus (`codec: "opus"`) when
 * `opus` (the recorder offers it and this browser decodes it: opusOffered()), unless it names a
 * codec of its own (`"pcm"`); anything else as it is.
 */
export function withOpus(msg, opus) {
  return msg.type === "listen" && msg.on && opus && msg.audio !== false && msg.codec == null ? { ...msg, codec: "opus" } : msg;
}

const OPUS = { codec: "opus", sampleRate: 8000, numberOfChannels: 1 };
const PACKET_SAMPLES = 160; // 20 ms at 8 kHz
let opusProbe;

/**
 * Whether this browser can decode the recorder's Opus audio (WebCodecs' AudioDecoder, which only a
 * secure context has: https, or localhost). Asked once; the answer is a Promise of true or false.
 */
export function opusSupported() {
  if (typeof AudioDecoder !== "function" || typeof EncodedAudioChunk !== "function") return Promise.resolve(false);
  opusProbe ??= AudioDecoder.isConfigSupported(OPUS).then(
    (r) => !!r.supported,
    () => false,
  );
  return opusProbe;
}

/**
 * Whether a recorder with these `hello.capabilities` can send this browser Opus: it has `audioOpus`, and
 * opusSupported(). A Promise of true or false. (A page that keeps its own connection asks for
 * `codec: "opus"` in `listen` once this is true, and as PCM until then.)
 * @param {readonly string[] | undefined} capabilities
 * @returns {Promise<boolean>}
 */
export function opusOffered(capabilities) {
  return capabilities?.includes("audioOpus") ? opusSupported() : Promise.resolve(false);
}

/** A decoded AudioData as 8 kHz mono floats (a decoder may give another rate: averaged down to this one). */
function mono8k(data) {
  const n = data.numberOfFrames;
  const raw = new Float32Array(n);
  data.copyTo(raw, { planeIndex: 0, format: "f32-planar" });
  const rate = data.sampleRate;
  if (rate === 8000) return raw;
  const m = Math.round((n * 8000) / rate);
  const step = rate / 8000;
  const out = new Float32Array(m);
  for (let i = 0; i < m; i++) {
    const a = Math.floor(i * step);
    const b = Math.min(n, Math.max(a + 1, Math.floor((i + 1) * step)));
    let sum = 0;
    for (let j = a; j < b; j++) sum += raw[j];
    out[i] = sum / Math.max(1, b - a);
  }
  return out;
}

/**
 * Takes the recorder's binary audio messages, PCM (type 2) and Opus (type 3) alike, and gives each
 * as one chunk, { system, callId, talkgroup, samples } as decodeAudioFrame does, in the order it
 * arrived within its call: an Opus frame decodes asynchronously, and a PCM frame that follows it (the
 * recorder sends PCM instead for a call it didn't encode) waits for it.
 *
 *   const audio = new AudioReceiver((chunk) => player.play(chunk));
 *   ws.onmessage = (ev) => typeof ev.data !== "string" && audio.handle(ev.data);
 *
 * One decoder per call, closed when the call has been quiet a while, or by reset().
 */
export class AudioReceiver {
  /** @param {(chunk: {system: number, callId: number, talkgroup: number, samples: Float32Array}) => void} onChunk */
  constructor(onChunk) {
    this.onChunk = onChunk;
    this.calls = new Map();
    this.idleMs = 15000;
  }

  /** One binary message; whether it was audio. */
  handle(buf) {
    if (!buf.byteLength) return false;
    const type = new DataView(buf).getUint8(0);
    const now = Date.now();
    for (const [id, c] of this.calls) if (now - c.seen > this.idleMs) this._drop(id);
    if (type === FRAME.pcm) {
      const chunk = decodeAudioFrame(buf);
      if (!chunk) return false;
      const call = this.calls.get(chunk.callId);
      if (call?.queue.length) {
        call.seen = now;
        call.queue.push({ done: true, chunk });
      } else {
        this.onChunk(chunk);
      }
      return true;
    }
    if (type === FRAME.opus) {
      const f = parseOpusFrame(buf);
      if (!f) return false;
      const call = this._call(f.callId, now);
      if (!call) return true; // no decoder: this one isn't heard (the recorder is asked for PCM when there's none)
      call.queue.push({ done: false, need: f.packets.length * PACKET_SAMPLES, meta: { system: f.system, callId: f.callId, talkgroup: f.talkgroup } });
      try {
        for (const p of f.packets) call.dec.decode(new EncodedAudioChunk({ type: "key", timestamp: (call.ts += 20000), data: p }));
      } catch {
        this._drop(f.callId);
      }
      return true;
    }
    return false;
  }

  /** Forget every call: a new connection starts afresh. */
  reset() {
    for (const id of [...this.calls.keys()]) this._drop(id);
  }

  _call(id, now) {
    let c = this.calls.get(id);
    if (c) {
      c.seen = now;
      return c;
    }
    try {
      c = { dec: null, queue: [], carry: new Float32Array(0), seen: now, ts: 0 };
      c.dec = new AudioDecoder({
        output: (data) => {
          try {
            const s = mono8k(data);
            const all = new Float32Array(c.carry.length + s.length);
            all.set(c.carry);
            all.set(s, c.carry.length);
            c.carry = all;
          } finally {
            data.close();
          }
          this._drain(c);
        },
        error: () => this._drop(id),
      });
      c.dec.configure(OPUS);
    } catch {
      return null;
    }
    this.calls.set(id, c);
    return c;
  }

  /** Give what's decoded to the frames waiting for it, oldest first, and what's behind them that was never Opus. */
  _drain(c) {
    for (;;) {
      const h = c.queue[0];
      if (!h) {
        c.carry = new Float32Array(0);
        return;
      }
      if (h.done) {
        c.queue.shift();
        this.onChunk(h.chunk);
      } else if (c.carry.length >= h.need) {
        const samples = c.carry.slice(0, h.need);
        c.carry = c.carry.slice(h.need);
        c.queue.shift();
        this.onChunk({ ...h.meta, samples });
      } else return;
    }
  }

  _drop(id) {
    const c = this.calls.get(id);
    this.calls.delete(id);
    try {
      c?.dec?.close();
    } catch {}
  }
}

/**
 * Whether to ask a recorder at `server` (host:port) for compressed text (`/api/ws?deflate=1`): when
 * this browser (or Node) can inflate it, and the recorder isn't on this computer, where compressing
 * would cost both ends time and save nothing.
 */
export function deflateWanted(server) {
  if (typeof DecompressionStream !== "function") return false;
  const host = server.replace(/:\d+$/, "").replace(/^\[|\]$/g, "").toLowerCase();
  return !(host === "localhost" || host === "::1" || host.startsWith("127."));
}

/**
 * The WebSocket address of a recorder at `server` (host:port): `/api/ws`, over TLS when `secure`, with an
 * access token's secret (`token`) when signing in needs one, asking for long messages compressed
 * (`deflate`; default deflateWanted(server): when the recorder is on another computer).
 * @param {string} server
 * @param {{ secure?: boolean, token?: string | null, deflate?: boolean }} [opts]
 */
export function socketUrl(server, { secure = false, token = null, deflate = deflateWanted(server) } = {}) {
  const query = [token && `token=${encodeURIComponent(token)}`, deflate && "deflate=1"].filter(Boolean).join("&");
  return `${secure ? "wss" : "ws"}://${server}/api/ws${query ? `?${query}` : ""}`;
}

/** A compressed text message (binary, type 4) → its text, as a Promise; null if it isn't one. */
export function inflateText(buf) {
  if (!buf.byteLength || new DataView(buf).getUint8(0) !== FRAME.deflatedText) return null;
  const raw = new Blob([new Uint8Array(buf, 1)]).stream().pipeThrough(new DecompressionStream("deflate-raw"));
  return new Response(raw).text();
}

const UNREAD = Symbol("unread");

/**
 * A connection's messages, in the order they came: its text, compressed (type 4) or not, to
 * `onText` as a string; any other binary message (live audio) to `onBinary`. Compressed text
 * inflates asynchronously, and whatever came after it waits for it.
 *
 *   const inbox = new Inbox((text) => apply(JSON.parse(text)), (buf) => audio.handle(buf));
 *   ws.onmessage = (ev) => inbox.handle(ev.data);
 *   ws.onclose = (ev) => inbox.drain(() => closed(closedWhy(ev.code)));   // after the last of them
 *
 * Connection does all this, and reconnects.
 */
export class Inbox {
  /**
   * @param {(text: string) => void} onText
   * @param {(buf: ArrayBuffer) => void} onBinary
   */
  constructor(onText, onBinary) {
    this.onText = onText;
    this.onBinary = onBinary;
    this._last = null;
    this._closed = false;
  }

  /** One message's data: a string, or an ArrayBuffer. */
  handle(data) {
    if (this._closed) return;
    const text = typeof data === "string" ? data : inflateText(data);
    if (!this._last && !(text instanceof Promise)) return this._give(data, text);
    // Inflated now, given in turn. (Text that won't inflate is dropped.)
    const ready = Promise.resolve(text).catch(() => UNREAD);
    const last = (this._last ?? Promise.resolve())
      .then(() => ready)
      .then((t) => this._closed || this._give(data, t))
      .catch((e) => console.error(e))
      .finally(() => {
        if (this._last === last) this._last = null;
      });
    this._last = last;
  }

  /**
   * `then`, once every message handled so far has been given: at once with none waiting. For a
   * connection that closed, whose last messages may still be behind a compressed one.
   * @param {() => void} then
   */
  drain(then) {
    if (!this._last) return then();
    this._last.then(then).catch((e) => console.error(e));
  }

  /** Nothing more is given, not even what's still inflating: the connection is done with. */
  close() {
    this._closed = true;
  }

  _give(data, text) {
    if (typeof text === "string") this.onText(text);
    else if (text === null) this.onBinary(data);
  }
}

/**
 * Why the recorder closed a connection: the close's code (protocol.rs's `Closing`), its reason
 * the name here. A close with any other code, or none, is the connection lost ("lost").
 */
export const CLOSING = {
  /** The recorder is exiting (Quit, Ctrl-C, a service stop or restart); it may be back. */
  quit: 4000,
  /** It fell behind (missed messages, or a tab that wasn't running: Connection closes it too). */
  behind: 4001,
  /** Its access changed, or what it signed in with expired: greeted afresh with what it has now. */
  access: 4002,
  /** It may not connect: sign in (session() says how). */
  refused: 4003,
  /** The interface it came through isn't served on its port any more. */
  unserved: 4004,
  /** The recorder is starting again on another version of itself: back in seconds. */
  update: 4005,
};

/** Why a connection closed: a name in CLOSING, or "lost".
 *  @typedef {"quit" | "behind" | "access" | "refused" | "unserved" | "update" | "lost"} ClosedWhy */

/** A close's code → why, a name in CLOSING; "lost" for any other.
 *  @param {number | undefined} code @returns {ClosedWhy} */
export const closedWhy = (code) => /** @type {ClosedWhy | undefined} */ (Object.keys(CLOSING).find((k) => CLOSING[k] === code)) ?? "lost";

/** The recorder sends every connection its host status every 2 s (monitor.rs's `EVERY`): nothing
 *  for this long, and the tab wasn't running (frozen in the background, the computer asleep).
 *  What's queued for it then is old. ms. */
const FROZEN_MS = 30_000;

/** Whether a message at `now` comes too late after the last one (`last`, 0: none yet) to be live. ms. */
export const frozen = (last, now) => last > 0 && now - last > FROZEN_MS;

/** A host status this much later than the most timely one on its connection, and the tab is
 *  taking in a backlog (slowed in the background, never quite stopped). ms. */
const BEHIND_MS = 10_000;

/** Whether a host status lagging the server's clock by `lag` is that far behind the least lag
 *  seen on its connection (`least`: clock skew and latency). ms. */
export const behind = (least, lag) => lag - least > BEHIND_MS;

/**
 * A WebSocket to the recorder that stays connected. Its messages come parsed, in the order they
 * came (compressed ones inflated: Inbox), then the close, after the last of them, saying why
 * (CLOSING's names, or "lost"). Then it reconnects: sooner at first, every 5 s at most, and 5 s
 * after a quit (a restart takes a while). A tab that wasn't running isn't given the backlog it
 * wakes to as if live: that connection closes ("behind") and the next is greeted afresh.
 * A `listen` for audio goes as PCM, which any recorder sends, until the connection's `hello` says
 * the recorder sends Opus and this browser can decode it (opusOffered()); then the last one is
 * sent again as Opus (`codec: "pcm"` in it keeps it PCM). Each new connection starts as PCM again.
 * TrunkClient is made on one; this is for a client of your own.
 *
 *   const conn = new Connection(url, {
 *     open: () => …,          // connected: the greeting comes next
 *     message: (m) => …,      // a message from the recorder
 *     binary: (buf) => …,     // live audio (AudioReceiver)
 *     closed: (why) => …,     // closed, after its last message: "quit", "refused", "lost", …
 *   });
 *   conn.send({ type: "listen", on: true });   // queued until it's open
 *   conn.close();                              // for good: nothing more is given
 */
export class Connection {
  /**
   * @param {string} url
   * @param {{ open?: () => void, message: (m: any) => void, binary?: (buf: ArrayBuffer) => void,
   *   closed?: (why: ClosedWhy) => void }} on
   */
  constructor(url, on) {
    this.url = url;
    this.on = on;
    this._ws = null;
    this._inbox = null;
    this._queue = [];
    this._retryMs = 500;
    this._closed = false;
    /** The last `listen` sent, to send again as Opus once that's known. */
    this._listen = null;
    /** Whether this connection's recorder sends this browser Opus (known a moment after its hello). */
    this._opus = false;
    /** Hellos so far: an Opus probe answers for the connection that asked, not a later one. */
    this._greetings = 0;
    this._connect();
  }

  /** Whether it's open now. */
  get open() {
    return this._ws?.readyState === 1;
  }

  /** Send a command (an object, as JSON); queued while it isn't open. */
  send(msg) {
    if (msg.type === "listen") this._listen = msg;
    if (this.open) this._write(this._ws, msg);
    else this._queue.push(msg);
  }

  /** Stop for good: nothing more is given, not even what's still inflating, and no reconnecting. */
  close() {
    this._closed = true;
    this._inbox?.close();
    this._ws?.close();
  }

  /** `msg` on `ws`, as Opus when it's a listen for audio and this connection can (withOpus). */
  _write(ws, msg) {
    ws.send(JSON.stringify(withOpus(msg, this._opus)));
  }

  /** After a hello: if its recorder sends Opus and this browser decodes it, the last listen again, as Opus. */
  _offerOpus(ws, capabilities) {
    const greeted = ++this._greetings;
    opusOffered(capabilities).then((ok) => {
      if (!ok || greeted !== this._greetings || this._ws !== ws || !this.open) return;
      this._opus = true;
      const l = this._listen;
      if (l && withOpus(l, true) !== l) this._write(ws, l);
    });
  }

  _connect() {
    const ws = new WebSocket(this.url);
    ws.binaryType = "arraybuffer";
    // When the last message came, ms; the least a host status has lagged the server's clock, ms.
    let last = 0;
    let leastLag = Infinity;
    const inbox = new Inbox(
      (text) => {
        const m = JSON.parse(text);
        if (m.type === "host") {
          const lag = Date.now() - m.t * 1000;
          leastLag = Math.min(leastLag, lag);
          if (behind(leastLag, lag)) return this._drop(ws, inbox);
        }
        this.on.message(m);
        if (m.type === "hello") this._offerOpus(ws, m.capabilities);
      },
      (buf) => this.on.binary?.(buf),
    );
    ws.onopen = () => {
      this._retryMs = 500;
      this._opus = false;
      this.on.open?.();
      for (const m of this._queue.splice(0)) this._write(ws, m);
    };
    ws.onmessage = (ev) => {
      // A tab that wasn't running is handed everything it missed at once when it wakes, and one
      // slowed in the background takes it in late: either way it'd be shown as if live.
      const now = Date.now();
      if (frozen(last, now)) return this._drop(ws, inbox);
      last = now;
      inbox.handle(ev.data);
    };
    // After its last messages (a reply may be behind one still inflating), saying why.
    ws.onclose = (ev) => {
      const why = closedWhy(ev?.code);
      inbox.drain(() => {
        if (this._ws === ws) this._ws = null;
        this.on.closed?.(why);
        if (this._closed) return;
        const wait = why === "quit" ? 5000 : this._retryMs;
        setTimeout(() => this._connect(), wait);
        this._retryMs = Math.min(5000, wait * 2);
      });
    };
    this._ws = ws;
    this._inbox = inbox;
  }

  /** What's coming in on `ws` is old: none of it is given, and it reconnects. */
  _drop(ws, inbox) {
    ws.onmessage = null;
    inbox.close();
    ws.close(CLOSING.behind, "behind");
  }
}

/**
 * The connection to a recorder.
 *
 *   const rec = new TrunkClient();                       // the page's own recorder
 *   const rec = new TrunkClient({ server: "pi.local:8080" });
 *   const rec = new TrunkClient({ server: "pi.local:8080", token: "trp_…" }); // signing in is on
 *   rec.on("change", () => draw(rec));                   // anything changed
 *   rec.on("concluded", (m) => console.log(m.entry));    // one message type
 *
 * State (read it, don't change it): connected, version, config, phase
 * ({ phase, error, ended, restartNeeded, appRestart }), status (EngineStatus: the run's
 * now, or the last one's after it stopped; null from Start until the first), sources, calls (on the
 * air now), history (recorded calls, newest first), configVersion, talkgroupRows,
 * capabilities, access ("listen" | "control") and user (the user it signed
 * in as, or null), log (after subscribe(["log"])), aliases, error (also why a
 * setConfig was refused), exited (the recorder quit; it keeps trying to reconnect).
 * "change" fires once, at `hello`, while a connection is being greeted.
 */
export class TrunkClient {
  /**
   * @param {object} [opts]
   * @param {string} [opts.server] host:port; default the page's own host (Node: localhost:8080)
   * @param {boolean} [opts.secure] wss:// (default: when the page is https)
   * @param {number} [opts.historyLimit] recorded calls kept in `history` (default 500)
   * @param {string} [opts.token] an access token's secret ("trp_…"), for a recorder with signing
   *   in on: put on the WebSocket's and the call files' URLs as ?token=. Not needed by a page the
   *   recorder serves once its browser has signed in (the cookie does), nor with signing in off.
   * @param {boolean} [opts.deflate] ask for long messages compressed (`?deflate=1`; default
   *   deflateWanted(server): when the recorder is on another computer)
   */
  constructor(opts = {}) {
    const page = typeof location !== "undefined" && location.protocol.startsWith("http") ? location : null;
    this.server = opts.server ?? (page ? page.host : "localhost:8080");
    const secure = opts.secure ?? page?.protocol === "https:";
    this.httpBase = `${secure ? "https" : "http"}://${this.server}`;
    this.token = opts.token || null;
    this._auth = this.token ? `token=${encodeURIComponent(this.token)}` : "";
    this.wsUrl = socketUrl(this.server, { secure, token: this.token, deflate: opts.deflate });
    this.historyLimit = opts.historyLimit ?? 500;

    this.connected = false;
    this.version = null;
    /** What the recorder can do beyond recording (hello.capabilities: "service", "drivers", "plugins", "interfaces", "host", "keys", "audioOpus", …). */
    this.capabilities = [];
    /** What this connection may do (hello.access): "listen" or "control"; null until greeted. */
    this.access = null;
    /** The user it signed in as, by name (hello.user); null when it didn't. */
    this.user = null;
    this.config = null;
    /** The version of `config`: a `setConfig` names the one it edits. */
    this.configVersion = 0;
    this.phase = { phase: "idle", error: null, ended: false, restartNeeded: false, appRestart: [] };
    this.status = null;
    this.sources = [];
    this.calls = [];
    this.history = [];
    /** Each system's talkgroups as the recorder sent them (`talkgroups` messages: rows of Trunk Recorder's columns), by short name. */
    this.talkgroupRows = {};
    /** Edits of single talkgroups since each system's rows came (`talkgroupEdited`): talkgroups() includes them. */
    this.talkgroupEdits = {};
    /** Each system's own names for its radios (`unitNames` messages, with `unitNameEdited` made: rows { unit, name, origin }, in order), by short name. */
    this.unitNameRows = {};
    this.log = [];
    /** `queryCalls` asked and not answered yet: id → resolve. */
    this._asked = new Map();
    this._nextId = 1;
    /** Talker aliases heard on the air (saved ones, then live): short name → { unit: alias }. */
    this.aliases = {};
    this._unitCache = new WeakMap();
    /** The latest `error` message from the recorder (a command that failed). */
    this.error = null;
    /** The recorder quit (its connection closed saying so); cleared when it's back. */
    this.exited = false;

    this._handlers = new Map();
    this._listen = null;
    this._audio = new AudioReceiver((chunk) => this._emit("audio", chunk));
    this._topics = [];
    this._conn = new Connection(this.wsUrl, {
      open: () => {
        // The greeting says how things are, from nothing; "change" waits for its end (hello).
        this._greeting = true;
        Object.assign(this, { talkgroupRows: {}, talkgroupEdits: {}, aliases: {}, error: null, exited: false });
      },
      message: (m) => {
        this._apply(m);
        this._emit(m.type, m);
        this._emit("message", m);
        if (!this._greeting) this._emit("change", this);
      },
      binary: (buf) => this._audio.handle(buf),
      closed: (why) => this._closedBy(why),
    });
  }

  /**
   * Call `fn` for: a message type ("status", "concluded", … — the message),
   * "message" (every message), "audio" (a decoded live-audio chunk),
   * "connection" (true / false), "change" (state changed: redraw).
   * Returns a function that stops it.
   */
  on(type, fn) {
    if (!this._handlers.has(type)) this._handlers.set(type, new Set());
    this._handlers.get(type).add(fn);
    return () => this._handlers.get(type)?.delete(fn);
  }

  /** Send a command (ToRecorder in protocol.ts); queued while disconnected. */
  send(msg) {
    this._conn.send(msg);
  }

  /**
   * Recorded calls, newest first: `query` has any of system (short name),
   * talkgroup, unit (a radio), from / to (start time, Unix ms), cursor (the
   * previous page's `next`) and limit (1 to 500, 100). Answers
   * `{ entries, next?, error? }`; page on with `cursor` while `next` is there. Needs the
   * `calls` capability; the desktop app answers from its call store. (Not `calls`: that's
   * the calls on the air now.)
   */
  queryCalls(query = {}) {
    const id = this._nextId++;
    return new Promise((resolve) => {
      this._asked.set(id, resolve);
      this.send({ type: "callsQuery", id, ...query });
    });
  }

  start() {
    this.send({ type: "start" });
  }

  stop() {
    this.send({ type: "stop" });
  }

  /** A system (its `id`) switched on or off (`enabled`), as Setup's Record switch: while recording it acts at once, the others recording on. Its radios stay open. */
  setSystemEnabled(system, enabled) {
    this.send({ type: "setSystemEnabled", system, enabled });
  }

  /** Try a system's (its `id`) share with the directory, which failed (status.systems[].share.state "error"), again now. */
  shareNow(system) {
    this.send({ type: "shareNow", system });
  }

  /** While recording: close radio `source` (status.sources[].index) to swap or look at it, the others recording on. Not saved. */
  releaseRadio(source) {
    this.send({ type: "releaseRadio", source });
  }

  /** Open a released radio again, at the centre and gain it had. */
  resumeRadio(source) {
    this.send({ type: "resumeRadio", source });
  }

  /**
   * Costly messages come only when asked for, while you show them:
   * subscribe(["log", "spectrum:0"]) — the control channel log, a radio's
   * waterfall (also "rf:<source>", "decode:<shortName>", "platform", and
   * "unit": unitEvent, what each radio does on the control channel).
   * Replaces the last; kept across reconnects. subscribe([]) stops them.
   */
  subscribe(topics) {
    this._topics = [...topics];
    this.send({ type: "subscribe", topics: this._topics });
  }

  /**
   * Live audio on this connection: listen() every call, listen({ filters: [{ system, talkgroup }, …] })
   * the calls any of them matches (`system`: its `id`, systemId(); leave either out for any), listen(false) none.
   * listen({ system, talkgroup }) is listen({ filters: [{ system, talkgroup }] }). `voice: true` adds the
   * vocoder frames (on("voice", (m) => m.chunk)); `audio: false` leaves out the audio:
   * listen({ voice: true, audio: false }). Kept across reconnects. Chunks come to on("audio", …).
   *
   * The audio is sent as Opus, a tenth of the bytes, when the recorder can (`capabilities` has
   * "audioOpus") and this browser can decode it (opusSupported(); WebCodecs needs https or localhost);
   * otherwise as PCM. Either way a chunk is { system, callId, talkgroup, samples }. `opus: false` asks for PCM.
   */
  listen(want = {}) {
    if (want === false) {
      this._listen = null;
      this._audio.reset();
      this._sendListen();
      return;
    }
    const one = want.system != null || want.talkgroup != null ? [{ system: want.system ?? null, talkgroup: want.talkgroup ?? null }] : [];
    this._listen = { filters: want.filters ?? one, voice: !!want.voice, audio: want.audio ?? true, opus: want.opus ?? true };
    this._sendListen();
  }

  /** The `listen` message as it stands: what's asked for (as Opus when the connection can, unless `opus: false`). */
  _sendListen() {
    if (!this._listen) return this.send({ type: "listen", on: false });
    const { opus, ...want } = this._listen;
    this.send({ type: "listen", on: true, ...want, ...(opus ? {} : { codec: "pcm" }) });
  }

  /**
   * Change the config: `edit` gets a copy of the latest one to change; the
   * whole config is sent back. Everyone gets the new one as a `config`
   * message. Recording uses it from the next start. If the config changed
   * elsewhere meanwhile, the edit isn't saved: the `configSaved` reply says
   * so (`error` is set) and `config` stays the newer one.
   *
   *   rec.setConfig((c) => { c.recording.minCallS = 2; });
   */
  setConfig(edit) {
    if (!this.config) throw new Error("No config yet: wait for the first change event.");
    const next = structuredClone(this.config);
    edit(next);
    this.send({ type: "setConfig", config: next, version: this.configVersion });
  }

  /**
   * A radio's name on system `shortName` (trunked or conventional), as the
   * system's `unitNames.mode` picks it: "user" (the default) its unit names
   * (`unitNameRows`: a unit ID, a range `47000-47999`, a pattern `55*` or a
   * regular expression between slashes `/^1(\d{3})$/`, named `Engine $1`;
   * a radio's own row, else the first match) then the talker alias
   * heard, "ota" the alias first, "user_only", "none". "" when there's none.
   */
  unitName(shortName, unit) {
    const sys = this.config?.systems.find((s) => s.shortName === shortName) ?? this.config?.conventional?.find((s) => s.shortName === shortName);
    const names = sys?.unitNames;
    const user = () => userUnitName(this._unitCache, this.unitNameRows[shortName] ?? [], unit);
    const heard = () => this.aliases[shortName]?.[unit] || undefined;
    const mode = names?.mode || "user";
    const name = mode === "ota" ? heard() ?? user() : mode === "user_only" ? user() : mode === "none" ? undefined : user() ?? heard();
    return name ?? "";
  }

  /**
   * System `shortName`'s talkgroups: Map talkgroup → { talkgroup, alphaTag,
   * description, tag, group, mode, ignore }. A trunked system's from its
   * rows (`talkgroups` messages) with the edits made since
   * (`talkgroupEdited`); a conventional system's from its channels (alphaTag
   * the channel's name).
   */
  talkgroups(shortName) {
    const conv = this.config?.conventional?.find((s) => s.shortName === shortName);
    if (conv) return channelTalkgroups(conv.channels ?? []);
    const rows = this.talkgroupRows[shortName] ?? [];
    const edits = this.talkgroupEdits[shortName] ?? [];
    this._tgCache ??= new Map();
    const hit = this._tgCache.get(shortName);
    if (hit?.rows === rows && hit.edits === edits) return hit.map;
    const map = new Map(rows.map((t) => [t.number, { talkgroup: t.number, alphaTag: t.alphaTag, description: t.description, tag: t.tag, group: t.category, mode: t.mode, ignore: t.ignore }]));
    for (const { talkgroup, edit } of edits) {
      const t = map.get(talkgroup) ?? { talkgroup, alphaTag: "", description: "", tag: "", group: "", mode: "D", ignore: false };
      const { category, ...rest } = edit;
      map.set(talkgroup, { ...t, ...rest, ...(category !== undefined ? { group: category } : {}) });
    }
    this._tgCache.set(shortName, { rows, edits, map });
    return map;
  }

  /**
   * Replace system `shortName`'s talkgroups: rows { number, mode, alphaTag,
   * description, tag, category, priority, preferredNac, preferredSite,
   * ignore } (the protocol's Talkgroup; [] for none). Needs control access.
   */
  setTalkgroups(shortName, rows) {
    this.send({ type: "setTalkgroups", system: shortName, talkgroups: rows });
  }

  /** Change one talkgroup of system `shortName`: `edit` sets any of alphaTag, description, tag, category, ignore. Needs control access. */
  setTalkgroup(shortName, talkgroup, edit) {
    this.send({ type: "setTalkgroup", system: shortName, talkgroup, edit });
  }

  /**
   * Replace system `shortName`'s own names for its radios: rows { unit, name }
   * ([] for none). `from` (optional): where they came from, { kind: "file",
   * name: "units.csv" } — the rows that change get it. Needs control access.
   */
  setUnitNames(shortName, rows, from) {
    this.send({ type: "setUnitNames", system: shortName, unitNames: rows, ...(from ? { from } : {}) });
  }

  /** Name radio `unit` of system `shortName` ("": its own name taken out). Needs control access. */
  setUnitName(shortName, unit, name) {
    this.send({ type: "setUnitName", system: shortName, unit, name });
  }

  /** A recorded call's file: entry (or its path), "wav" | "json" | "m4a". */
  callUrl(entry, ext = "wav") {
    const path = typeof entry === "string" ? entry : entry.path;
    return `${this.httpBase}/calls/${path.split("/").map(encodeURIComponent).join("/")}.${ext}${this._auth ? `?${this._auth}` : ""}`;
  }

  /**
   * Whether signing in is on and what this page may do: { auth, access, user,
   * proxy, passkeys, passkeyOrigin } (GET /api/session; `access` null: it must
   * sign in; `proxy`: the proxy in front signed it in; `passkeys`: they work on
   * this port, the built-in interface's; `passkeyOrigin`: the one origin they
   * work at, whose /signin offers them). A WebSocket that may
   * not connect just closes, so this is how a page tells that from a recorder
   * that's down (which rejects).
   */
  async session() {
    const r = await fetch(`${this.httpBase}/api/session${this._auth ? `?${this._auth}` : ""}`);
    return r.json();
  }

  /** Stop for good. */
  close() {
    this._conn.close();
  }

  // ── internals ──────────────────────────────────────────────────────────────

  _emit(type, value) {
    for (const fn of this._handlers.get(type) ?? []) {
      try {
        fn(value);
      } catch (e) {
        console.error(e);
      }
    }
  }

  /** The connection closed, after its last message: `why` as Connection says it. */
  _closedBy(why) {
    this._audio.reset();
    // The recorder is exiting. It may well be restarted (a service, an update): Connection keeps
    // trying, every 5 s.
    if (why === "quit") this.exited = true;
    this._emit("closed", why);
    if (this.connected) {
      this.connected = false;
      this._emit("connection", false);
    }
    this._emit("change", this);
  }

  _apply(m) {
    switch (m.type) {
      // The greeting's end: every message before it said how things are now.
      case "hello":
        this.version = m.version;
        this.capabilities = m.capabilities ?? [];
        this.access = m.access ?? null;
        this.user = m.user ?? null;
        this._greeting = false;
        if (!this.connected) {
          this.connected = true;
          this._emit("connection", true);
        }
        // Listening is per connection: ask again (as Opus once Connection knows it can).
        if (this._listen) this._sendListen();
        if (this._topics.length) this.send({ type: "subscribe", topics: this._topics });
        break;
      case "state":
        this.phase = { phase: m.phase, error: m.error, ended: m.ended, restartNeeded: m.restartNeeded, appRestart: m.appRestart ?? [] };
        if (m.phase !== "running") this.calls = [];
        // A new run: the last one's status is gone (after Stop it stays, as it ended).
        if (m.phase === "starting") Object.assign(this, { status: null, sources: [] });
        break;
      case "status":
        Object.assign(this, { status: m.status, sources: m.sources, calls: m.calls });
        break;
      case "config":
        this.config = m.config;
        this.configVersion = m.version;
        break;
      case "configSaved":
        if (m.error) this.error = m.error;
        break;
      case "talkgroups":
        if (m.talkgroups.length) this.talkgroupRows = { ...this.talkgroupRows, [m.system]: m.talkgroups };
        else {
          const { [m.system]: _, ...rest } = this.talkgroupRows;
          this.talkgroupRows = rest;
        }
        this.talkgroupEdits = { ...this.talkgroupEdits, [m.system]: [] };
        break;
      case "talkgroupEdited":
        this.talkgroupEdits = { ...this.talkgroupEdits, [m.system]: [...(this.talkgroupEdits[m.system] ?? []), { talkgroup: m.talkgroup, edit: m.edit }] };
        break;
      case "unitNames":
        this.unitNameRows = { ...this.unitNameRows, [m.system]: m.unitNames };
        break;
      case "unitNameEdited":
        this.unitNameRows = { ...this.unitNameRows, [m.system]: withUnitName(this.unitNameRows[m.system] ?? [], m.unit, m.name, m.origin) };
        break;
      case "history":
        this.history = m.entries.slice(0, this.historyLimit);
        break;
      case "units":
        this.aliases = { ...this.aliases, [m.system]: parseUnitAliases(m.csv) };
        break;
      case "concluded":
        this.history = [m.entry, ...this.history].slice(0, this.historyLimit);
        break;
      case "log":
        this.log = [...this.log, ...m.lines].slice(-500);
        break;
      case "unitAlias":
        this.aliases[m.system] = { ...this.aliases[m.system], [m.unit]: m.alias };
        break;
      case "callsResult": {
        const resolve = this._asked.get(m.id);
        this._asked.delete(m.id);
        resolve?.({ entries: m.entries, ...(m.next ? { next: m.next } : {}), ...(m.error ? { error: m.error } : {}) });
        break;
      }
      case "error":
        this.error = m.message;
        break;
    }
  }
}

/** One CSV line → its fields (quotes as in RFC 4180). */
function splitCsv(line) {
  const out = [];
  let cur = "",
    quoted = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quoted && ch === '"' && line[i + 1] === '"') (cur += '"'), i++;
    else if (ch === '"') quoted = !quoted;
    else if (ch === "," && !quoted) out.push(cur.trim()), (cur = "");
    else cur += ch;
  }
  out.push(cur.trim());
  return out;
}

/**
 * Talker aliases as the recorder saves them (a `units` message: Trunk Recorder's
 * unitTagsOTA CSV, `unit,alias,source,time,wacn,sys,tg`) → { unit: alias }; the newest line wins.
 * @param {string} csv @returns {Record<number, string>}
 */
export function parseUnitAliases(csv) {
  const out = {};
  const when = {};
  for (const line of csv.split(/\r?\n/)) {
    if (!line.trim() || line.trim().startsWith("#")) continue;
    const [id, alias, , time] = splitCsv(line);
    const unit = parseInt(id, 10);
    const t = parseInt(time, 10) || 0;
    if (!Number.isFinite(unit) || !alias || (when[unit] ?? -1) > t) continue;
    out[unit] = alias;
    when[unit] = t;
  }
  return out;
}

/** `rows` with radio `unit` named `name` by `origin`, as the recorder edits them: its own row (put ahead of the patterns; it wins anyway), or taken out when `name` is "". */
export function withUnitName(rows, unit, name, origin) {
  name = name.trim();
  const next = [...rows];
  const at = rows.findIndex((r) => r.unit.trim() === String(unit));
  if (at >= 0) {
    if (!name) next.splice(at, 1);
    else if (rows[at].name !== name) next[at] = { ...rows[at], name, origin };
  } else if (name) {
    const many = rows.findIndex((r) => idOf(r.unit.trim()) === undefined);
    next.splice(many < 0 ? rows.length : many, 0, { unit: String(unit), name, origin });
  }
  return next;
}

/** A radio's ID as text → the ID; undefined for anything else, or one past the largest there can be. */
const idOf = (s) => (/^\d+$/.test(s) && Number(s) <= 0xffffffff ? Number(s) : undefined);

/**
 * A regular expression as the recorder reads one (Rust's regex_lite): undefined for what it refuses and
 * JavaScript takes (looking ahead or behind, back references, escapes that mean nothing), and its own
 * spellings read (`(?P<name>…)`, `\-`). What JavaScript can't read (`(?i)`) names nothing here.
 */
function patternOf(src) {
  let refused = false;
  const js = src.replace(/\[(?:\\[^]|[^\\\]])*\]|\\([^])|\(\?(P<|<?[=!])/g, (m, escaped, group) => {
    if (group === "P<") return "(?<";
    if (group || (escaped && /[0-9k]/.test(escaped))) refused = true;
    return escaped && /[-#&~]/.test(escaped) ? escaped : m;
  });
  try {
    return refused ? undefined : new RegExp(js, "u");
  } catch {
    return undefined;
  }
}

/** The radios a row's unit names, as units.rs's `radios` reads it: { id }, { from, to } or { re }; undefined when it can't be read. */
function radiosOf(unit) {
  const u = unit.trim();
  if (u.length > 1 && u.startsWith("/") && u.endsWith("/")) {
    const re = patternOf(u.slice(1, -1));
    return re && { re };
  }
  if (/^[\d?*]*[?*][\d?*]*$/.test(u)) return { re: new RegExp(`^${u.replace(/\*/g, "(\\d*)").replace(/\?+/g, (q) => `(\\d{${q.length}})`)}$`) };
  const ends = u.split("-").map((s) => idOf(s.trim()));
  if (ends.includes(undefined) || ends.length > 2) return undefined;
  return ends.length === 1 ? { id: ends[0] } : { from: Math.min(...ends), to: Math.max(...ends) };
}

/**
 * The name `rows` (a system's unit names) give `unit`, or undefined: its own
 * row's, else the first row of many that takes it — a range (`47000-47999`),
 * a pattern of digits (`55*`, `89?*`: `?` one digit, `*` any, each run of
 * them a group) or a regular expression between slashes — the name taking a
 * pattern's groups as `$1` or `\1`. The recorder's rule (units.rs), kept here because a page with only
 * this file can't load it: `unit_names.json` beside units.rs holds both to the same answers.
 * @param {WeakMap<object, any>} cache  what `names` came to, kept for the next unit
 */
export function userUnitName(cache, names, unit) {
  if (!names.length) return undefined;
  let t = cache.get(names);
  if (!t) {
    t = { ones: new Map(), many: [] };
    for (const { unit: u, name } of names) {
      const radios = radiosOf(u);
      if (radios?.id === undefined) radios && t.many.push({ ...radios, name });
      else if (!t.ones.has(radios.id)) t.ones.set(radios.id, name);
    }
    cache.set(names, t);
  }
  const own = t.ones.get(unit);
  if (own !== undefined) return own;
  const id = String(unit);
  for (const r of t.many) {
    if (!r.re) {
      if (unit >= r.from && unit <= r.to) return r.name;
      continue;
    }
    const m = r.re.exec(id);
    if (m) return r.name.replace(/\$\{(\d+)\}|[$\\](\d+)/g, (_, a, b) => m[Number(a ?? b)] ?? "");
  }
  return undefined;
}

/**
 * A conventional system's channels → Map talkgroup → { talkgroup, alphaTag, … },
 * for the rows whose number is known before a call is heard (the recorder's
 * rule): its TG Number (`talkgroup`), else an analog (FM, AM) row's
 * frequency in kHz, with a digit for a later row on one frequency (1543251 …).
 * A digital row with no TG Number files its calls under the talkgroup the air
 * names, which a call's `talkgroup` and `alphaTag` carry.
 */
function channelTalkgroups(channels) {
  const map = new Map();
  channels.forEach((c, i) => {
    const analog = c.mode === "fm" || c.mode === "am";
    if (c.talkgroup === undefined && !analog) return;
    const kHz = Math.round(c.freqHz / 1000);
    const k = channels.slice(0, i).filter((o) => Math.abs(o.freqHz - c.freqHz) < 1).length;
    const talkgroup = c.talkgroup ?? (k === 0 ? kHz : kHz * 10 + k);
    map.set(talkgroup, { talkgroup, alphaTag: c.name ?? "", description: c.description ?? "", tag: c.tag ?? "", group: c.group ?? "", mode: c.mode });
  });
  return map;
}

let pageAudio = null;

/**
 * The page's audio output: one AudioContext, shared by everything that
 * plays (every LivePlayer, and an interface's own sounds: build on it and
 * pass a node as a player's `output`). Made on first use, so call it (or a
 * player's resume()) from a click or key press: browsers won't start sound
 * before. It is kept for the page's life. A browser can suspend it (Safari:
 * tab switches, output device changes) and only let it resume on a gesture,
 * so any click or key press on the page wakes it.
 */
export function audioOut() {
  if (!pageAudio) {
    pageAudio = new AudioContext();
    const wake = () => {
      if (pageAudio.state !== "running") pageAudio.resume().catch(() => {});
    };
    document.addEventListener("pointerdown", wake, true);
    document.addEventListener("keydown", wake, true);
    document.addEventListener("visibilitychange", wake);
  }
  if (pageAudio.state !== "running") pageAudio.resume().catch(() => {});
  return pageAudio;
}

/** After a gap, playing starts this far ahead: audio comes in bursts (a window at a time). */
const LEAD_S = 0.4;
const clampPan = (v) => Math.max(-1, Math.min(1, Number(v) || 0));

/**
 * Plays live audio: give it the chunks from on("audio", …).
 *
 *   const player = new LivePlayer();
 *   button.onclick = () => { player.resume(); rec.listen(); };  // browsers need a click first
 *   rec.on("audio", (chunk) => player.play(chunk));
 *
 * With `followCall` (the default) it plays one call at a time: the first
 * one heard, until it has been quiet for `quietS`, then the next — calls
 * overlapping it are skipped. Without, every chunk is queued in turn, one
 * after another: for one call at a time. To hear calls at the same time,
 * give each its own player (a call's, a talkgroup's, a system's), each
 * with its `pan`; they mix in the page's output.
 *
 * Its sound goes through a gain and a stereo panner to `output`: the page's
 * output (audioOut()) unless it's given a node of an interface's own, an EQ,
 * a meter, a master volume, to go through first. Chunks are resampled to
 * the output's rate as they come, continuously across them (Safari plays
 * 8 kHz buffers poorly, each clicking at its seams), and dropped rather
 * than piled up while the browser holds the output suspended.
 */
export class LivePlayer {
  /**
   * @param {object} [opts]
   * @param {boolean} [opts.followCall] one call at a time (default true)
   * @param {number} [opts.quietS] a call is over after this long without audio, s (default 1.5)
   * @param {number} [opts.gain] volume (default 2: the vocoders' output is quiet)
   * @param {number} [opts.pan] left (-1) to right (1); default 0, the middle
   * @param {AudioNode} [opts.output] where the sound goes (default: the page's, audioOut().destination)
   * @param {(call: {callId:number, system:number, talkgroup:number} | null) => void} [opts.onNowPlaying]
   */
  constructor(opts = {}) {
    this.followCall = opts.followCall ?? true;
    this.quietS = opts.quietS ?? 1.5;
    /** Where the sound goes, taken at resume(); null: the page's output. */
    this.output = opts.output ?? null;
    this.onNowPlaying = opts.onNowPlaying ?? (() => {});
    /** The call playing: { callId, system, talkgroup }, or null. */
    this.nowPlaying = null;
    this._gainValue = opts.gain ?? 2;
    this._panValue = clampPan(opts.pan ?? 0);
    this._ctx = null;
    this._gain = null;
    this._pan = null;
    this._resampler = null;
    this._sources = new Set();
    this._skipped = new Set();
    this._next = 0;
    this._lastAt = 0;
    this._timer = null;
  }

  /** The volume (0 mutes); a change while playing glides there. */
  get gain() {
    return this._gainValue;
  }
  set gain(v) {
    this._gainValue = v;
    this._glide(this._gain?.gain, v);
  }

  /** Where the sound sits, left (-1) to right (1); a change while playing glides there. */
  get pan() {
    return this._panValue;
  }
  set pan(v) {
    this._panValue = clampPan(v);
    this._glide(this._pan?.pan, this._panValue);
  }

  /** Make or wake the audio output: call it from a click or key press. */
  resume() {
    if (!this._ctx) {
      const to = this.output ?? audioOut().destination;
      const ctx = (this._ctx = to.context);
      this._gain = ctx.createGain();
      this._gain.gain.value = this._gainValue;
      this._pan = ctx.createStereoPanner();
      this._pan.pan.value = this._panValue;
      this._gain.connect(this._pan).connect(to);
    }
    return this._ctx.resume();
  }

  /** Queue a chunk from on("audio", …). */
  play(chunk) {
    const ctx = this._ctx;
    if (!ctx || !chunk.samples.length || this._skipped.has(chunk.callId)) return;
    if (ctx.state !== "running") {
      // Its clock is frozen: queueing now would stack the chunks up and play them all at once when it wakes.
      ctx.resume().catch(() => {});
      return;
    }
    const now = ctx.currentTime;
    if (this.followCall) {
      const over = this.nowPlaying && now - this._lastAt > this.quietS && this._next <= now;
      if (!this.nowPlaying || over) this._setPlaying(chunk);
      else if (chunk.callId !== this.nowPlaying.callId) return;
    } else if (this.nowPlaying?.callId !== chunk.callId) this._setPlaying(chunk);
    this._lastAt = now;
    // Queue after the last chunk. Behind it (a gap), or far ahead (a backlog,
    // dropped), start again a little ahead instead of drifting from real time.
    const behind = this._next < now + 0.02;
    if (behind || this._next > now + 3) {
      if (!behind) this._cut();
      this._resampler = new Resampler(8000, ctx.sampleRate);
      this._next = now + LEAD_S;
    }
    const samples = this._resampler.process(chunk.samples);
    if (samples.length) {
      const buf = ctx.createBuffer(1, samples.length, ctx.sampleRate);
      buf.getChannelData(0).set(samples);
      const src = ctx.createBufferSource();
      src.buffer = buf;
      src.connect(this._gain);
      src.onended = () => this._sources.delete(src);
      this._sources.add(src);
      src.start(this._next);
      this._next += buf.duration;
    }
    clearTimeout(this._timer);
    this._timer = setTimeout(() => this._setPlaying(null), (this._next - now + this.quietS) * 1000);
  }

  /** Drop the call playing, what's queued of it and the rest of it as it comes: the next call heard plays. */
  skip() {
    if (!this.nowPlaying) return;
    this._skipped.add(this.nowPlaying.callId);
    if (this._skipped.size > 64) this._skipped.delete(this._skipped.values().next().value);
    clearTimeout(this._timer);
    this._cut();
    this._setPlaying(null);
  }

  /** Stop, and let go of this player's part of the output (the page's output stays, for the others). */
  stop() {
    clearTimeout(this._timer);
    this._cut();
    this._gain?.disconnect();
    this._pan?.disconnect();
    this._ctx = this._gain = this._pan = this._resampler = null;
    this._setPlaying(null);
  }

  /** Stop what's queued. */
  _cut() {
    for (const src of this._sources) src.stop();
    this._sources.clear();
    this._next = 0;
  }

  /** A change heard while playing glides over ~15 ms: a jump clicks. */
  _glide(param, v) {
    if (param) param.setTargetAtTime(v, this._ctx.currentTime, 0.015);
  }

  _setPlaying(chunk) {
    const next = chunk ? { callId: chunk.callId, system: chunk.system, talkgroup: chunk.talkgroup } : null;
    if (next?.callId === this.nowPlaying?.callId) return;
    this.nowPlaying = next;
    this.onNowPlaying(next);
  }
}

/** Streaming windowed-sinc resampler: its state carries across chunks, so their seams don't click. */
class Resampler {
  constructor(inRate, outRate) {
    this.w = 8; // taps each side
    this.step = inRate / outRate; // input samples per output sample
    this.cutoff = Math.min(1, outRate / inRate) * 0.95; // relative to the input's Nyquist
    this.hist = new Float32Array(this.w);
    this.pos = this.w;
  }

  process(x) {
    const W = this.w;
    const buf = new Float32Array(this.hist.length + x.length);
    buf.set(this.hist);
    buf.set(x, this.hist.length);
    const n = Math.max(0, Math.ceil((buf.length - W - this.pos) / this.step));
    const out = new Float32Array(n);
    let t = this.pos;
    for (let i = 0; i < n; i++, t += this.step) {
      const base = Math.floor(t);
      let acc = 0;
      for (let k = base - W + 1; k <= base + W; k++) {
        if (k < 0 || k >= buf.length) continue;
        acc += buf[k] * this.kernel(t - k);
      }
      out[i] = acc;
    }
    const drop = Math.max(0, Math.floor(t) - W);
    this.hist = buf.slice(drop);
    this.pos = t - drop;
    return out;
  }

  kernel(d) {
    const W = this.w;
    if (Math.abs(d) >= W) return 0;
    const c = this.cutoff;
    const x = Math.PI * d * c;
    const sinc = d === 0 ? c : (c * Math.sin(x)) / x;
    const w = 0.42 + 0.5 * Math.cos((Math.PI * d) / W) + 0.08 * Math.cos((2 * Math.PI * d) / W); // Blackman
    return sinc * w;
  }
}

/** "1:05" for 65 s. */
export const duration = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

/** "155.2000 MHz" for 155200000. */
export const mhz = (hz) => (hz ? `${(hz / 1e6).toFixed(4)} MHz` : "—");

/** Text safe to put in HTML. */
export const escapeHtml = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
