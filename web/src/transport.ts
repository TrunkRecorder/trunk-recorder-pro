// How the interface reaches the recorder. The desktop app: a WebSocket to the
// local trunk-pro server (reconnecting). The web build: the recorder in a Web
// Worker (web/src/web/workerTransport.ts).

import { AudioReceiver, Connection, deflateWanted, opusOffered, withOpus } from "../../docs/api/client.js";
import type { ClosedWhy } from "../../docs/api/client.js";
import type { AudioChunk, FromRecorder, ToRecorder } from "./protocol.ts";

export type CallExt = "wav" | "m4a" | "json";


export interface Transport {
  readonly kind: "desktop" | "web";
  send(msg: ToRecorder): void;
  onMessage: (msg: FromRecorder) => void;
  onAudio: (chunk: AudioChunk) => void;
  /** Connected, or not: `why` it closed (client.js's CLOSING names, or "lost"). */
  onConnection: (connected: boolean, why?: ClosedWhy) => void;
  /** Stop for good (the recorder quit): no more reconnecting. */
  close?(): void;
  /** A URL for a recorded file (desktop: the server's /calls/; web: a blob from OPFS). An "m4a" not kept is its WAV. */
  callUrl(path: string, ext: CallExt): Promise<string>;
}

export class WsTransport implements Transport {
  readonly kind = "desktop" as const;
  onMessage: (msg: FromRecorder) => void = () => {};
  onAudio: (chunk: AudioChunk) => void = () => {};
  onConnection: (connected: boolean, why?: ClosedWhy) => void = () => {};
  /** The connection (client.js's, as every interface's): messages in order, the close saying why, reconnecting. */
  private readonly conn: Connection;
  /** The live audio, as the recorder sends it: PCM, or Opus decoded here (client.js, as every interface gets it). */
  private readonly audio = new AudioReceiver((chunk: AudioChunk) => this.onAudio(chunk));
  /** Whether this recorder will send Opus to this browser (known a moment after its hello), so `listen` may ask for it. */
  private opus = false;
  /** Hellos so far: an Opus probe answers for the connection that asked, not a later one. */
  private greetings = 0;
  private connected = false;
  /** The last `listen` said, to say again as Opus once that is known. */
  private listen: ToRecorder | null = null;

  /** Long messages come compressed when the recorder is on another computer (client.js's deflateWanted). */
  constructor(url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/ws${deflateWanted(location.host) ? "?deflate=1" : ""}`) {
    this.conn = new Connection(url, {
      open: () => {
        this.opus = false;
        this.connected = true;
        this.audio.reset();
        this.onConnection(true);
      },
      message: (m: FromRecorder) => {
        this.onMessage(m);
        if (m.type === "hello") this.offerOpus(m.capabilities);
      },
      binary: (buf: ArrayBuffer) => this.audio.handle(buf),
      closed: (why: ClosedWhy) => {
        this.connected = false;
        this.onConnection(false, why);
      },
      // A `listen` for audio asks for Opus once this recorder is known to send it (PCM before: any recorder does).
      encode: (msg: ToRecorder) => withOpus(msg, this.opus),
    });
  }

  close(): void {
    this.connected = false;
    this.conn.close();
  }

  send(msg: ToRecorder): void {
    if (msg.type === "listen") this.listen = msg;
    this.conn.send(msg);
  }

  /** After a hello: if this recorder sends Opus and this browser decodes it, say the `listen` again to ask for it. */
  private offerOpus(capabilities: readonly string[]): void {
    const greeted = ++this.greetings;
    void opusOffered(capabilities).then((ok) => {
      if (!ok || greeted !== this.greetings || !this.connected) return;
      this.opus = true;
      if (this.listen?.type === "listen" && this.listen.on && this.conn.open) this.conn.send(this.listen);
    });
  }

  async callUrl(path: string, ext: CallExt): Promise<string> {
    return `/calls/${path.split("/").map(encodeURIComponent).join("/")}.${ext}`;
  }
}
