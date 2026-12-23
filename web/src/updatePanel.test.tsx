// A newer release: the sidebar's badge, and what it opens (UpdatePanel.tsx). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { App } from "./App.tsx";
import { UpdatePanel } from "./UpdatePanel.tsx";
import { transport } from "./controller.ts";
import type { PlatformInfo } from "./protocol.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&amp;/g, "&").replace(/\s+/g, " ");
const update = { version: "0.9.0", url: "https://github.com/TrunkRecorder/trunk-recorder-pro/releases/tag/v0.9.0" };
const panel = (docker: boolean) => renderToString(<UpdatePanel running="0.8.1" update={update} docker={docker} onClose={() => {}} />);

test("The sidebar says a newer release is out, and nothing when there's none", () => {
  const host = (newer: typeof update | null) => transport.onMessage({ type: "host", t: 1, values: {}, platform: { container: null, update: newer } as PlatformInfo, problems: [] });
  host(null);
  assert.doesNotMatch(renderToString(<App />), /badge update/);
  host(update);
  assert.match(text(renderToString(<App />)), /v0\.9\.0 available/);
});

test("In Docker the panel has the command to run; elsewhere the downloads", () => {
  const docker = panel(true);
  assert.match(text(docker), /v0\.9\.0 is available This recorder runs v0\.8\.1\./);
  assert.match(text(docker), /docker compose pull && docker compose up -d Copy Release notes Close/);
  const other = panel(false);
  assert.doesNotMatch(other, /docker/i);
  assert.match(text(other), /Release notes and downloads/);
  for (const html of [docker, other]) assert.ok(html.includes(`href="${update.url}"`));
});
