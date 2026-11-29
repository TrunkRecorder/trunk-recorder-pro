// The API's example pages (docs/api/examples/, served at /api/examples/ on the
// recorder's own origin, before any sign-in): what a recorder sends them is
// data, and must reach their markup as text. A page opened with
// ?server=host:port takes its messages from whatever answers there, so any
// field may hold markup, numbers included. `npm test`.
//
// Each page's own script runs here as it is (scanner.html's a classic script
// with its own WebSocket; wall.html's and talkgroup.html's modules against the
// real /api/client.js), with a stand-in WebSocket that delivers the messages
// below and a stand-in document that keeps the string each element's innerHTML
// was set to. The markers are inert elements (<b id="…">x</b>); a test fails if
// one is in that string as markup. (This shows what the page hands the HTML
// parser; no DOM is built and no script runs here: what a browser then does is
// beyond a test without one.)
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const examples = new URL("../../docs/api/examples/", import.meta.url);
const client = (await import(new URL("../../docs/api/client.js", import.meta.url).href)) as Record<string, unknown>;

/** A page's one script: a classic one as it is; a module's one import of /api/client.js as names from `__client`. */
function pageScript(file: string): string {
  const html = readFileSync(new URL(file, examples), "utf8");
  const scripts = [...html.matchAll(/<script( type="module")?>([\s\S]*?)<\/script>/g)];
  assert.equal(scripts.length, 1, `${file}: one script`);
  const [, module, body] = scripts[0];
  if (!module) return body;
  const imports = [...body.matchAll(/^import \{([^}]*)\} from "\/api\/client\.js";$/gm)];
  assert.equal(imports.length, 1, `${file}: one import, of /api/client.js`);
  assert.equal(body.match(/^\s*import\b/gm)?.length, 1, `${file}: no other import`);
  const names = imports[0][1].split(",").map((n) => n.trim().replace(/ as /, ": ")).filter(Boolean);
  return `"use strict";\nconst { ${names.join(", ")} } = __client;\n${body.replace(imports[0][0], "")}`;
}

class Element {
  innerHTML = "";
  textContent = "";
  className = "";
  checked = false;
  disabled = false;
  value = "";
  dataset: Record<string, string> = {};
  onclick: unknown = null;
  onchange: unknown = null;
}

class FakeSocket {
  static readonly OPEN = 1;
  static last: FakeSocket | null = null;
  readyState = 1;
  binaryType = "";
  onopen: (() => void) | null = null;
  onmessage: ((ev: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  constructor(readonly url: string) {
    FakeSocket.last = this;
  }
  send(): void {}
  close(): void {}
  /** The recorder's side: opened, then these messages. */
  deliver(...messages: object[]): void {
    this.onopen?.();
    for (const m of messages) this.onmessage?.({ data: JSON.stringify(m) });
  }
}

class Player {
  nowPlaying = null;
  resume(): Promise<void> {
    return Promise.resolve();
  }
  stop(): void {}
  play(): void {}
}

/** Run `file`'s script; its socket and its elements by id. */
function run(file: string): { socket: FakeSocket; el: (id: string) => Element } {
  const els = new Map<string, Element>();
  const el = (id: string) => els.get(id) ?? (els.set(id, new Element()), els.get(id)!);
  const g = globalThis as Record<string, unknown>;
  Object.assign(g, {
    location: { protocol: "http:", host: "localhost:8080", hostname: "localhost", origin: "http://localhost:8080", search: "", hash: "", pathname: "/api/examples/" + file },
    document: { getElementById: el },
    WebSocket: FakeSocket,
    history: { replaceState() {}, pushState() {} },
  });
  FakeSocket.last = null;
  const none = () => 0;
  // No timers: nothing is left running. The page's audio isn't what's tested.
  new Function("__client", "setInterval", "setTimeout", pageScript(file))({ ...client, LivePlayer: Player }, none, none);
  assert.ok(FakeSocket.last, `${file}: connected`);
  return { socket: FakeSocket.last!, el };
}

/** `html` has `marker`'s text but not as an element. */
function inert(html: string, marker: string, where: string): void {
  assert.ok(html.includes(marker), `${where}: the field is shown at all: ${html}`);
  assert.ok(!html.includes(`<b id="${marker}">`), `${where}: <b id="${marker}"> written as markup: ${html}`);
}

const mark = (id: string) => `<b id="${id}">x</b>`;

test("scanner.html: every field of a status or a recorded call is text, its numbers too", () => {
  const { socket, el } = run("scanner.html");
  socket.deliver(
    {
      type: "status",
      status: { systems: [{ shortName: "sys", callsConcluded: 0, sites: [{ name: "s1", good: 1, bad: 0, controlChannelHz: 851_000_000, callsConcluded: mark("v10scan-sites") }] }] },
      calls: [{ state: "recording", alphaTag: "TG", talkgroup: mark("v10scan-tg"), emergency: false, systemName: "sys", freqHz: 851_000_000, sources: [mark("v10scan-src")] }],
    },
    { type: "history", entries: [{ path: "sys/a", record: { start_time: 0, talkgroup_tag: "", talkgroup: mark("v10scan-rtg"), short_name: "sys", call_length: mark("v10scan-len") } }] },
  );
  inert(el("systems").innerHTML, "v10scan-sites", "#systems");
  inert(el("active").innerHTML, "v10scan-tg", "#active talkgroup");
  inert(el("active").innerHTML, "v10scan-src", "#active source");
  inert(el("recorded").innerHTML, "v10scan-rtg", "#recorded talkgroup");
  inert(el("recorded").innerHTML, "v10scan-len", "#recorded length");
});

test("wall.html: a call's state stays inside its class attribute", () => {
  const { socket, el } = run("wall.html");
  socket.deliver(
    { type: "state", phase: "running", error: null },
    { type: "status", status: { nowS: 10, systemNames: ["sys"] }, sources: [], calls: [{ id: 1, state: `x">${mark("v10wall")}<i class="`, alphaTag: "TG", talkgroup: 1, emergency: false, systemName: "sys", startS: 0, sources: [] }] },
    { type: "hello", version: "test", access: "control", capabilities: [] },
  );
  inert(el("air").innerHTML, "v10wall", "#air");
});

test("talkgroup.html: a talkgroup's number is text in the picker's options, in a value and between them", () => {
  const { socket, el } = run("talkgroup.html");
  const entry = (talkgroup: string) => ({ path: "sys/a", record: { start_time: 0, talkgroup_tag: "", talkgroup, short_name: "sys", call_length: 1, srcList: [], emergency: false } });
  socket.deliver(
    { type: "history", entries: [entry(mark("v10tg")), entry(`</option></select>${mark("v10tgb")}<select>`)] },
    { type: "hello", version: "test", access: "control", capabilities: [] },
  );
  inert(el("pick").innerHTML, "v10tg", "#pick");
  inert(el("pick").innerHTML, "v10tgb", "#pick, out of the select");
});
