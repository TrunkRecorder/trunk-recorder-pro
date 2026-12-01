// The restart banner's Undo changes (#300): beside Restart while a change waits for the
// next Start, for whoever may edit, from the greeting alone (a page opened after the
// change); it asks the recorder to put that back (undoRestart, Config::undo_restart),
// after this browser's edit not sent yet. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { App } from "./App.tsx";
import { defaultConfig } from "./config.ts";
import { transport, undoRestartChanges, updateConfig } from "./controller.ts";
import type { ApiAccess, EngineStatus, FromRecorder, ToRecorder } from "./protocol.ts";

/** A recorder recording, greeting this page as it greets one opened (or reloaded) at any time. */
function connect(access: ApiAccess, restartNeeded: boolean): void {
  const greeting: FromRecorder[] = [
    { type: "state", phase: "running", error: null, ended: false, restartNeeded },
    { type: "config", config: defaultConfig(), version: 1 },
    { type: "hello", version: "test", platform: "test", api: 1, access, surveyBands: [], capabilities: [] },
  ];
  transport.onConnection(true);
  for (const m of greeting) transport.onMessage(m);
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
}

const buttons = (html: string) => [...html.matchAll(/<button[^>]*>([^<]*)<\/button>/g)].map((m) => m[1]);

/** Sent to the recorder while `f` runs. */
function sent(f: () => void): ToRecorder[] {
  const out: ToRecorder[] = [];
  const send = transport.send.bind(transport);
  transport.send = (m) => void out.push(m);
  try {
    f();
  } finally {
    transport.send = send;
  }
  return out;
}

test("Undo changes is beside Restart while a change waits for the next Start, for whoever may edit", () => {
  connect("control", true);
  const html = renderToString(<App />);
  assert.ok(buttons(html).includes("Undo changes") && buttons(html).includes("Restart"), buttons(html).join(", "));
  connect("control", false);
  assert.ok(!buttons(renderToString(<App />)).includes("Undo changes"), "nothing waits: no Undo");
  connect("listen", true);
  assert.ok(!buttons(renderToString(<App />)).includes("Undo changes"), "listening only: no Undo");
});

test("Undo asks the recorder, after this browser's edit not sent yet", () => {
  connect("control", true);
  const out = sent(() => {
    updateConfig((c) => void (c.recording.minCallS = 7));
    undoRestartChanges();
  });
  assert.deepEqual(
    out.map((m) => m.type),
    ["setConfig", "undoRestart"],
  );
  transport.onMessage({ type: "configSaved", version: 2 });
  connect("control", false);
  assert.deepEqual(sent(undoRestartChanges), [], "nothing waits: nothing sent");
});
