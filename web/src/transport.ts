// How the interface reaches the recorder. The desktop app: a WebSocket to the
// local trunk-pro server (reconnecting). The web build: the recorder in a Web
// Worker (web/src/web/workerTransport.ts).

import { AudioReceiver, Connection, deflateWanted } from "../../docs/api/client.js";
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
  /** The connection (client.js's, as every interface's): messages in order, the close saying why,
   *  reconnecting, and live audio asked for as Opus once this recorder and browser can. */
  private readonly conn: Connection;
  /** The live audio, as the recorder sends it: PCM, or Opus decoded here (client.js, as every interface gets it). */
  private readonly audio = new AudioReceiver((chunk: AudioChunk) => this.onAudio(chunk));

  /** Long messages come compressed when the recorder is on another computer (client.js's deflateWanted). */
  constructor(url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/ws${deflateWanted(location.host) ? "?deflate=1" : ""}`) {
    this.conn = new Connection(url, {
      open: () => {
        this.audio.reset();
        this.onConnection(true);
      },
      message: (m: FromRecorder) => this.onMessage(m),
      binary: (buf: ArrayBuffer) => this.audio.handle(buf),
      closed: (why: ClosedWhy) => this.onConnection(false, why),
    });
  }

  close(): void {
    this.conn.close();
  }

  send(msg: ToRecorder): void {
    this.conn.send(msg);
  }

  async callUrl(path: string, ext: CallExt): Promise<string> {
    return `/calls/${path.split("/").map(encodeURIComponent).join("/")}.${ext}`;
  }
}
