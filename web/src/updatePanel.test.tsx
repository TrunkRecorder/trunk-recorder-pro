// A newer release: the sidebar's badge, and what it opens (UpdatePanel.tsx). `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { App } from "./App.tsx";
import { UpdatePanel } from "./UpdatePanel.tsx";
import { transport } from "./controller.ts";
import type { NewerRelease, PlatformInfo } from "./protocol.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&amp;/g, "&").replace(/\s+/g, " ");
const update: NewerRelease = { version: "0.9.0", url: "https://github.com/TrunkRecorder/trunk-recorder-pro/releases/tag/v0.9.0" };
const panel = (docker: boolean, more: Partial<NewerRelease> = {}) => renderToString(<UpdatePanel running="0.8.1" update={{ ...update, ...more }} docker={docker} onClose={() => {}} />);

test("The sidebar says a newer release is out, and nothing when there's none", () => {
  const host = (newer: NewerRelease | null) => transport.onMessage({ type: "host", t: 1, values: {}, platform: { container: null, update: newer } as PlatformInfo, problems: [] });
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

test("Its file for the recorder's computer is a click away, and where it is once the updater has it", () => {
  const file = { name: "trunk-pro-0.9.0-macos.dmg", url: "https://github.com/TrunkRecorder/trunk-recorder-pro/releases/download/v0.9.0/trunk-pro-0.9.0-macos.dmg" };
  const link = panel(false, { file });
  assert.ok(link.includes(`href="${file.url}"`) && link.includes(`href="${update.url}"`));
  assert.match(text(link), /Download for the recorder(&#x27;|')s computer Release notes Close/);
  const downloaded = "/Users/me/Library/Application Support/trunk-pro/updates/trunk-pro-0.9.0-macos.dmg";
  const ready = panel(false, { file, downloaded });
  assert.ok(text(ready).includes(`${downloaded} Copy Release notes Close`) && !ready.includes(file.url), "not to be downloaded twice");
  const failed = panel(false, { file, notDownloaded: "No answer." });
  assert.ok(failed.includes(file.url) && /couldn(&#x27;|')t download it: No answer\./.test(text(failed)));
  assert.ok(!panel(true, { file }).includes(file.url), "a container isn't updated with a download");
});
