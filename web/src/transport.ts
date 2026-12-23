// How the interface reaches the recorder. The desktop app: a WebSocket to the
// local trunk-pro server (reconnecting). The web build: the recorder in a Web
// Worker (web/src/web/workerTransport.ts).

import { AudioReceiver, Inbox, deflateWanted, opusOffered, withOpus } from "../../docs/api/client.js";
import type { AudioChunk, FromRecorder, ToRecorder } from "./protocol.ts";

export type CallExt = "wav" | "m4a" | "json";

export interface Transport {
  readonly kind: "desktop" | "web";
  send(msg: ToRecorder): void;
  onMessage: (msg: FromRecorder) => void;
  onAudio: (chunk: AudioChunk) => void;
  onConnection: (connected: boolean) => void;
  /** Stop for good (the recorder quit): no more reconnecting. */
  close?(): void;
  /** A URL for a recorded file (desktop: the server's /calls/; web: a blob from OPFS). An "m4a" not kept is its WAV. */
  callUrl(path: string, ext: CallExt): Promise<string>;
}

/** The recorder sends every connection its host status every 2 s (monitor.rs's `EVERY`):
 *  nothing for this long, and the tab wasn't running (frozen in the background, the
 *  computer asleep). What's queued for it then is old. */
const FROZEN_MS = 30_000;

/** Whether a message at `now` comes too late after the last one (`last`, 0: none yet) to be live. ms. */
export const frozen = (last: number, now: number): boolean => last > 0 && now - last > FROZEN_MS;

/** A host status this much later than the most timely one on this connection, and the tab is
 *  taking in a backlog (slowed in the background, never quite stopped). ms. */
const BEHIND_MS = 10_000;

/** Whether a host status lagging the server's clock by `lag` is that far behind the least lag
 *  seen on this connection (`least`: clock skew and latency). ms. */
export const behind = (least: number, lag: number): boolean => lag - least > BEHIND_MS;

export class WsTransport implements Transport {
  readonly kind = "desktop" as const;
  onMessage: (msg: FromRecorder) => void = () => {};
  onAudio: (chunk: AudioChunk) => void = () => {};
  onConnection: (connected: boolean) => void = () => {};
  private ws: WebSocket | null = null;
  /** The connection's messages in the order they came (some come compressed, and inflate first). */
  private inbox: Inbox | null = null;
  private queue: ToRecorder[] = [];
  /** The live audio, as the recorder sends it: PCM, or Opus decoded here (client.js, as every interface gets it). */
  private readonly audio = new AudioReceiver((chunk: AudioChunk) => this.onAudio(chunk));
  /** Whether this recorder will send Opus to this browser (known a moment after its hello), so `listen` may ask for it. */
  private opus = false;
  /** The last `listen` said, to say again as Opus once that is known. */
  private listen: ToRecorder | null = null;
  private retryMs = 500;
  private closed = false;
  /** When the last message came, ms. */
  private lastMessage = 0;
  /** The least a host status has lagged the server's clock on this connection, ms: clock skew and latency. */
  private leastLag = Infinity;

  /** Long messages come compressed when the recorder is on another computer (client.js's deflateWanted). */
  constructor(private readonly url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/ws${deflateWanted(location.host) ? "?deflate=1" : ""}`) {
    this.connect();
  }

  private connect(): void {
    const ws = new WebSocket(this.url);
    ws.binaryType = "arraybuffer";
    const inbox = new Inbox(
      (text: string) => this.text(ws, text),
      (buf: ArrayBuffer) => this.audio.handle(buf),
    );
    this.inbox = inbox;
    ws.onopen = () => {
      this.retryMs = 500;
      this.lastMessage = 0;
      this.leastLag = Infinity;
      this.opus = false;
      this.audio.reset();
      this.onConnection(true);
      for (const m of this.queue.splice(0)) this.write(ws, m);
    };
    ws.onmessage = (ev) => {
      // A tab that wasn't running is handed everything it missed at once when it wakes, and one
      // slowed in the background takes it in late: either way it'd be shown as if live.
      // Reconnected instead, it's told how things are now.
      const now = Date.now();
      if (frozen(this.lastMessage, now)) return this.stale(ws);
      this.lastMessage = now;
      inbox.handle(ev.data);
    };
    // After the last messages: a `quit` behind one still inflating isn't lost to the close.
    ws.onclose = () =>
      inbox.drain(() => {
        this.ws = null;
        if (this.closed) return;
        this.onConnection(false);
        setTimeout(() => this.connect(), this.retryMs);
        this.retryMs = Math.min(5000, this.retryMs * 2);
      });
    this.ws = ws;
  }

  /** A text message on `ws`, in the order it came. */
  private text(ws: WebSocket, text: string): void {
    const m = JSON.parse(text) as FromRecorder;
    if (m.type === "host") {
      const lag = Date.now() - m.t * 1000;
      this.leastLag = Math.min(this.leastLag, lag);
      if (behind(this.leastLag, lag)) return this.stale(ws);
    }
    this.onMessage(m);
    if (m.type === "hello") this.offerOpus(ws, m.capabilities);
  }

  /** What's coming in on `ws` is old: none of it is shown, and it reconnects. */
  private stale(ws: WebSocket): void {
    ws.onmessage = null;
    if (this.ws === ws) this.inbox?.close();
    ws.close();
  }

  close(): void {
    this.closed = true;
    this.inbox?.close();
    this.ws?.close();
  }

  send(msg: ToRecorder): void {
    if (this.ws?.readyState === WebSocket.OPEN) this.write(this.ws, msg);
    else this.queue.push(msg);
  }

  /** `msg` on `ws`. A `listen` for audio asks for Opus once this recorder is known to send it (PCM before: any recorder does). */
  private write(ws: WebSocket, msg: ToRecorder): void {
    if (msg.type === "listen") this.listen = msg;
    ws.send(JSON.stringify(withOpus(msg, this.opus)));
  }

  /** After a hello: if this recorder sends Opus and this browser decodes it, say the `listen` again to ask for it. */
  private offerOpus(ws: WebSocket, capabilities: readonly string[]): void {
    void opusOffered(capabilities).then((ok) => {
      if (!ok || this.ws !== ws || this.closed) return;
      this.opus = true;
      if (this.listen?.type === "listen" && this.listen.on && ws.readyState === WebSocket.OPEN) this.write(ws, this.listen);
    });
  }

  async callUrl(path: string, ext: CallExt): Promise<string> {
    return `/calls/${path.split("/").map(encodeURIComponent).join("/")}.${ext}`;
  }
}
