# Trunk Recorder Pro API — build your own interface

Everything Trunk Recorder Pro's built-in web interface does goes through the
API described here, so an interface of your own can do all of it: a
scanner-style listening page, a wall display, a phone view, a dashboard for
one talkgroup, a program that logs calls or forwards them somewhere.

**Two guides:**
- This page is for **developers**: how to serve an interface, the client
  library, the examples, and every message.
- [`llms.txt`](llms.txt) is for an **LLM** building an interface for you:
  the same facts, condensed, with rules and a template. See
  [Having an LLM build an interface](#having-an-llm-build-an-interface).

[`protocol.ts`](../../web/src/protocol.ts) is the exact definition of every
message. Both guides defer to it.

A running recorder serves all of this, on the built-in interface's port and on
every other interface's ([Serving your interface](#serving-your-interface)):

| URL | What |
|---|---|
| `/` | The interface this port is for: the built-in one on the recorder's port (8080), yours on its own |
| `GET /api/docs` | This page (Markdown) |
| `GET /api/llms.txt` | The LLM guide |
| `GET /api/client.js` | The client library ([client.js](#clientjs)) |
| `GET /api/examples/…` | The examples, runnable: e.g. `/api/examples/wall.html` |
| `GET /api/protocol.ts` | Every message, as TypeScript types with comments: **the definition** |
| `GET /api/schema` | The same as JSON Schema (draft-07): `definitions.FromRecorder` / `definitions.ToRecorder`. The config's types (`Config`, `Recording`, `RecordingOverride`, `Conventional`, `Channel`, `Demod`, `StorageSettings`) carry each number's range as `minimum` / `maximum` (the recorder's, `crates/trunk-app/src/limits.rs`) and each closed choice as `enum`: what an editor of the config should hold to. A `setConfig` with a number outside its range isn't refused: the recorder holds it to the nearest end, and the `config` it sends next has that value |
| `GET /api/version` | `{"app": "trunk-pro", "version": "…", "api": 1}` (`api`: the interface API version). Always open, signed in or not |
| `GET /api/session` | `{ auth, access, user, proxy, passkeys, passkeyOrigin, ownPasskeys, appSignIn, apps, app }`: whether signing in is on, what this request may do, whether (and where) passkeys work, the user's own passkeys, whether an app signs in by way of the browser here, and the apps signed in ([Signing in](#signing-in)) |
| `POST /api/login`, `POST /api/logout` | Sign a browser in with an access token (a session cookie; answers `{ access, user }`), and out (`{"all": true}`: everywhere) |
| `POST /api/passkey/login/…`, `/api/passkey/register/…` | Sign a browser in with a passkey, and add one ([Passkeys](#passkeys)) |
| `GET /signin` | The sign-in page, on every port, whether or not a page needs it |
| `GET /app/sign-in`, `POST /api/app/token`, `POST /api/app/revoke`, `GET /api/apps` | Sign an app in by way of the browser (OAuth 2.0 with PKCE), sign it out, and list the apps signed in ([Apps](#apps)) |
| `GET /.well-known/oauth-authorization-server` | Where an OAuth library finds those (RFC 8414), on the built-in interface's port |
| `WS /api/ws` | The connection: JSON messages both ways, plus binary live audio |
| `GET /calls/<path>.wav` / `.json` | A recorded call's audio and details |

The recorder listens on `http://localhost:8080` unless it was started with
`--port` / `--bind` or its config's `server` section says otherwise.

## Contents

1. [Quick start](#quick-start)
2. [Serving your interface](#serving-your-interface)
3. [client.js](#clientjs)
4. [Examples](#examples)
5. [Access from elsewhere](#access-from-elsewhere)
6. [Signing in](#signing-in)
7. [How a connection goes](#how-a-connection-goes)
8. [Concepts](#concepts)
9. [Messages from the recorder](#messages-from-the-recorder)
10. [Commands to the recorder](#commands-to-the-recorder)
11. [Compressed messages](#compressed-messages-deflate1)
12. [Live audio](#live-audio)
13. [Recorded calls](#recorded-calls)
14. [Recipes](#recipes)
15. [Having an LLM build an interface](#having-an-llm-build-an-interface)
16. [Statistics and history](#statistics-and-history)
17. [Compatibility](#compatibility)

## Quick start

Make a folder with this `index.html`:

```html
<!doctype html>
<meta charset="utf-8">
<title>Calls</title>
<button id="listen">Listen live</button>
<ul id="calls"></ul>
<script type="module">
  import { TrunkClient, LivePlayer } from "/api/client.js";

  const rec = new TrunkClient();
  const player = new LivePlayer();

  rec.on("change", () => {
    document.getElementById("calls").innerHTML = rec.history
      .slice(0, 20)
      .map((e) => `<li>${e.record.talkgroup_tag || e.record.talkgroup}: ${e.record.call_length} s
                   <audio controls preload="none" src="${rec.callUrl(e)}"></audio></li>`)
      .join("");
  });

  document.getElementById("listen").onclick = async () => {
    await player.resume(); // browsers only play sound after a click
    rec.listen(); // every call; rec.listen({ talkgroup: 101 }) for one
  };
  rec.on("audio", (chunk) => player.play(chunk));
</script>
```

Then serve it from the recorder:

```bash
trunk-pro --ui ./my-folder      # your page on the next free port, http://localhost:8081/
```

Edit the file and reload: the recorder serves the folder as it is on disk.

Without the library, the protocol is plain JSON over a WebSocket. This prints
each call as it's recorded, in Node 22+ or a browser:

```js
const ws = new WebSocket("ws://localhost:8080/api/ws");
ws.onmessage = (ev) => {
  if (typeof ev.data !== "string") return; // live audio (binary), not asked for here
  const m = JSON.parse(ev.data);
  if (m.type === "hello") console.log(`Connected to ${m.version}`);
  if (m.type === "concluded") {
    const r = m.entry.record;
    console.log(`${r.talkgroup_tag || r.talkgroup} on ${r.short_name}: ${r.call_length} s`);
    console.log(`  audio: http://localhost:8080/calls/${m.entry.path}.wav`);
  }
};
```

## Serving your interface

Let the recorder serve your interface. Each interface gets **a port of its
own** (8081, 8082, … beside the built-in interface's 8080), and the
recorder's API is served on that port too: `/api/client.js`, `/api/ws` and
`/calls/` are right there, on the page's own origin, so it needs no access
settings. And because each port is a site of its own to the browser, your
page can't read the built-in interface's storage, or another interface's,
nor they yours.

An interface is **a folder with an `index.html`**, plus whatever else it uses:
scripts, styles, images, more pages. There's no server side: everything runs
in the browser. There's no build step unless you want one; a bundler's output
folder (`dist/`) works too.

**In Setup > Interfaces > Install** (or `trunk-pro interface add <folder>`): **Add a
folder…** serves it on the next free port, at once. In the config file:

```json
"server": {
  "port": 8080,
  "interfaces": {
    "wall": { "port": 8081, "enabled": true, "access": "listen", "path": "/home/me/wall-display" }
  }
}
```

- The key is its id: lowercase letters, digits and `-`. `path` is the
  folder: absolute, `~/…`, or relative to the config file's folder. Without
  `path`, it's the copy installed from the interface store.
- `access` is what the page may do with the API: `"listen"` (the default)
  or `"control"`. See [Access](#access).
- Changes to ports, `enabled` and `access` take effect at once. No restart.

**For one run:** `trunk-pro --ui <folder>` serves the folder on the next free
port with control access, and opens it. Nothing is saved, which makes it
handy while developing.

**An `interface.json`** beside `index.html` names it and says what it needs.
It's optional for a folder of your own, and required to publish it in the
interface store ([docs/interfaces/publishing.md](../interfaces/publishing.md)):

```json
{ "id": "wall", "name": "Wall display", "version": "1.0.0", "description": "Every system's calls, big.", "api": 1, "access": "listen" }
```

**How files are served:**
- `/` is the folder's `index.html`, and `/app.js` its `app.js`. A subfolder
  serves its own `index.html`.
- A path with no extension that isn't a file (`/settings`) gets the
  folder's `index.html`. Pages that route themselves this way work; hash
  routes (`#/settings`) work anywhere.
- `/api/…` and `/calls/…` are the recorder's: don't put files there.
- Files are read on every request, with `Cache-Control: no-cache`: edit, then
  reload.
- Nothing outside the folder is served, symbolic links included, and no
  hidden files (names starting with `.`).

### Access

What a page may do depends on the port it came from:

| | `listen` (an interface's default) | `control` (the built-in interface) |
|---|---|---|
| Status, calls on the air, recorded calls, live audio, the dashboard's figures and queries | ✓ | ✓ |
| The config | only what its pages show ([what View is sent](../configuration/server-and-log.md#what-view-is-sent)) | all of it |
| `setConfig`, `start`, `stop`, `quit`, plugins, interfaces, keys, the survey, files on the recorder's computer | refused with an `error` | ✓ |

A listen-only connection may send `subscribe`, `statsQuery`, `radioQuery`,
`callsQuery` and `listen`; anything else is answered with an `error`. Its
`hello` has no `configPath`, and it isn't sent `radios`, `plugins`,
`pluginRuntime`, `interfaces`, `store`, `installProgress`, `update` or `keys`. An interface that needs more says
`"access": "control"` in its `interface.json`; the store shows that before
it's installed, and the user can change it either way at any time.

With [signing in](#signing-in) on, a page also gets no more than its user's
role allows: the lower of the two. A `control` user on a `listen`
interface's port listens; a `listen` user on the built-in interface's port
listens too. `hello.access` says what a connection got.

## client.js

`/api/client.js` (in the repository: `docs/api/client.js`) is an ES module
with no dependencies. It works in browsers and in Node 22+. You don't have to
use it, since the protocol is simple, but it takes care of the fiddly parts:
reconnecting, re-sending `listen` after a reconnect, keeping state, safe
config edits, and gapless audio. A client of your own can still use its
`Connection` (below), which reconnects and keeps messages in order.

```js
import { TrunkClient, LivePlayer, decodeAudioFrame, systemName, duration, mhz, escapeHtml } from "/api/client.js";
```

From a page served elsewhere, import it by its full URL and say which
recorder to use. The page's origin must be allowed; see
[Access from elsewhere](#access-from-elsewhere). The import needs no token,
signing in on or not (client.js and the other files under `/api/` are
open); connecting does ([A page on another origin](#a-page-on-another-origin)).

```js
import { TrunkClient } from "http://radio.local:8080/api/client.js";
const rec = new TrunkClient({ server: "radio.local:8080" });
```

### `new TrunkClient(opts?)`

| Option | Default | |
|---|---|---|
| `server` | the page's host; Node: `localhost:8080` | `host:port` of the recorder |
| `secure` | when the page is https | use `wss://` and `https://` |
| `historyLimit` | 500 | recorded calls kept in `history` |
| `token` | none | an access token's secret (`trp_…`), for a recorder with [signing in](#signing-in) on: added to the WebSocket's and `callUrl`'s URLs as `?token=`. Not needed with signing in off, or by a page the recorder serves once its browser is signed in |

**State.** Read these properties; don't change them. They are current
whenever `change` fires.

| Property | |
|---|---|
| `connected` | `true` while connected (from `hello` on) |
| `version` | the recorder's version |
| `capabilities` | what the recorder can do beyond recording (`hello.capabilities`): `service`, `drivers`, `plugins`, `interfaces`, `host`, `keys`, `calls`, `history`, `tuneGain`, `releaseRadio`, `audioOpus`, `deflateText`, `macIcon` (it is the Mac app: `server.macIcon`), `update` (it can install a newer release of itself: `installUpdate`) |
| `access` | what this connection may do (`hello.access`): `"listen"` or `"control"`; `null` before `hello` |
| `user` | the user it signed in as, by name (`hello.user`), or `null` |
| `config` | the config (`Config`) |
| `phase` | `{ phase: "idle" \| "starting" \| "running" \| "stopping", error, ended, restartNeeded, appRestart }` |
| `status` | `EngineStatus`: `nowS`, totals, `systems[]`. The last run's after Stop; `null` from Start until the first |
| `sources` | `SourceStatus[]`: each radio |
| `calls` | `CallView[]`: on the air now (empty when not running) |
| `history` | `CallEntry[]`: recorded calls, newest first |
| `configVersion` | the config's version, which `setConfig` sends |
| `talkgroupRows` | each system's talkgroups as the recorder sent them: short name → `Talkgroup[]` |
| `log` | the latest 500 `LogLine`s |
| `aliases` | talker aliases heard on the air: short name → `{ unit: alias }` (those saved, from `units`, then each `unitAlias`) |
| `error` | the latest `error` message's text, or why a `setConfig` was refused |
| `exited` | the recorder quit (its connection [closed saying so](#why-a-connection-closed)); it keeps trying to reconnect, every 5 s, and this clears when it's back |

**Events.** `rec.on(type, fn)` returns a function that removes the handler.

| `type` | `fn` gets | When |
|---|---|---|
| `"change"` | the client | after any message: redraw. While a connection is being greeted, only once, at `hello` |
| any message type, e.g. `"concluded"` | the message | that message arrived (after the state was updated) |
| `"message"` | the message | every message |
| `"audio"` | `{ system, callId, talkgroup, samples }` | a live-audio chunk (`Float32Array`, 8000 per second) |
| `"connection"` | `true` / `false` | connected (at `hello`) / disconnected |
| `"closed"` | why: `"quit"`, `"behind"`, `"access"`, `"refused"`, `"unserved"`, `"update"` or `"lost"` | the connection closed, after its last message ([why](#why-a-connection-closed)); it reconnects |

**Methods.**

| | |
|---|---|
| `send(msg)` | send a command (queued while disconnected) |
| `start()`, `stop()` | start / stop recording |
| `listen()`, `listen({ filters: [{ system, talkgroup }, …] })`, `listen({ system, talkgroup })`, `listen(false)` | live audio: every call, the calls any filter matches (`system` by its `id`; either may be left out), one filter's, none. Kept across reconnects. Sent as [Opus](#opus-to-save-bandwidth) when the recorder offers it and the browser can decode it (`opus: false` asks for PCM); chunks come to `on("audio")` the same either way |
| `listen({ voice: true, audio: false })` | digital calls' [vocoder frames](#vocoder-frames) as `voice` messages, with or without the audio; mixes with the filters above |
| `subscribe(topics)` | the costly messages to receive: `["log"]` fills `log` (`"log:<shortName>"`: one system's lines); `"spectrum:0"` a waterfall's `spectrum`. Kept across reconnects. |
| `setConfig(edit)` | `edit(copy)` changes a copy of the latest config, and the whole config is sent with `configVersion`. If the config changed elsewhere meanwhile it's refused, and `error` says so |
| `setTalkgroups(shortName, rows)` | replace a system's talkgroups (`Talkgroup` rows; `[]` for none) |
| `setTalkgroup(shortName, talkgroup, edit)` | change one talkgroup's cells (`{ alphaTag, description, tag, category, ignore }`, any of them) |
| `setUnitNames(shortName, rows, from?)` | replace a system's own names for its radios (`{ unit, name }` rows; `[]` for none); `from`: where they came from (`{ kind: "file", name: "units.csv" }`) |
| `setUnitName(shortName, unit, name)` | name one radio (`""`: its own name taken out) |
| `queryCalls(query)` | recorded calls, newest first (a promise): `query` has any of `system` (short name), `talkgroup`, `unit`, `from` / `to` (start time, Unix ms), `cursor`, `limit` (1 to 500, 100). Answers `{ entries, next?, error? }`; page on with `cursor` while `next` is there. Needs the `calls` capability |
| `callUrl(entry, "wav" \| "json" \| "m4a")` | a recorded call's file URL (with `?token=` when the client has a `token`) |
| `session()` | `GET /api/session` (a promise): `{ auth, access, user }`: after a `"closed"` of `"refused"`, or of `"lost"` before it ever connected, whether to sign in and how |
| `talkgroups(shortName)` | the system's talkgroups, from `talkgroupRows` and the edits since: `Map` talkgroup → `{ talkgroup, alphaTag, description, tag, group, mode }`; a conventional system's channels (`alphaTag` the channel's name) |
| `unitName(shortName, unit)` | a radio's name, as the system's `unitNames.mode` says: its unit names (`unitNameRows`, regular-expression rows too) and the alias heard; else `""` |
| `close()` | disconnect for good |

### `new Connection(url, on)`

The WebSocket under `TrunkClient`, for a client of your own: it reconnects (sooner at first, every
5 s at most, and 5 s after a quit), gives the messages parsed and in the order they came
([compressed](#compressed-messages-deflate1) ones inflated), and then the close, after the last
of them, saying [why](#why-a-connection-closed). A tab that wasn't running isn't handed its
backlog as if live: that connection closes (`"behind"`) and the next is greeted afresh.

```js
import { Connection } from "/api/client.js";
const conn = new Connection(`ws://${location.host}/api/ws`, {
  open: () => {},                 // connected: the greeting comes next
  message: (m) => apply(m),       // a message from the recorder
  binary: (buf) => audio.handle(buf), // live audio (AudioReceiver)
  closed: (why) => show(why),     // "quit", "refused", "lost", …; then it reconnects
});
conn.send({ type: "listen", on: true }); // queued until it's open
```

`conn.open` says whether it's open now; `conn.close()` stops for good. A `listen` for audio goes
as PCM until the connection's `hello` says the recorder [sends Opus](#opus-to-save-bandwidth) and
the browser can decode it; then the last one is sent again as Opus (`"codec": "pcm"` in it keeps it PCM).

### `new LivePlayer(opts?)`

Plays the chunks from `on("audio")`: `player.play(chunk)`. Call
`player.resume()` from a click or key press first; browsers won't start
sound otherwise. It's the dashboard's player too.

| Option | Default | |
|---|---|---|
| `followCall` | `true` | one call at a time: the first heard, until quiet for `quietS`; overlapping calls are skipped. `false`: every chunk queued in turn, one after another (so for one call at a time; to hear calls at once, a player each, below) |
| `quietS` | 1.5 | silence that ends a call, s |
| `gain` | 2 | volume (the vocoders' output is quiet) |
| `pan` | 0 | where the sound sits: left (-1) to right (1) |
| `output` | the page's | an `AudioNode` the sound goes to: an interface's own EQ, meter (`AnalyserNode`), master volume… on the page's output (`audioOut()`) |
| `onNowPlaying` | — | `(call \| null) => …` when the call playing changes |

| | |
|---|---|
| `player.nowPlaying` | `{ callId, system, talkgroup }` or `null` |
| `player.gain`, `player.pan` | the volume (0 mutes) and the place; set them while playing (they glide there) or before `resume()` |
| `player.skip()` | drop the call playing, the rest of it too: the next call heard plays |
| `player.stop()` | stop, and let go of this player's part of the output |

Every player plays into the page's one audio output, `audioOut()` (an
`AudioContext`, made on first use, kept for the page's life, woken by any
click or key press when the browser suspends it). Build your own sounds
on it too, and route a player through them with `output`:

```js
const ctx = audioOut();
const meter = ctx.createAnalyser();
meter.connect(ctx.destination);
const player = new LivePlayer({ output: meter });
```

**Several calls at once:** a player each — a call's, a talkgroup's or a
system's, whatever the interface places — each with its `pan`. They mix
in the page's output. `wall.html?stereo` keeps a player per call, made at
its first chunk (`followCall: false`), panned to its talkgroup's place,
and stopped at its `onNowPlaying(null)`, when the call is quiet. A
player per talkgroup can keep `followCall` and stay for good.

**Helpers:** `duration(s)` gives `"1:05"`, `mhz(hz)` gives
`"155.2000 MHz"`, and `escapeHtml(s)`. `systemName(status, system)` turns the `system`
number a call or audio chunk carries into its short name
(`status.systemNames`), and `systemId(status, system)` into its `id`
(`status.systemIds`), which `listen` takes.

## Examples

In [`examples/`](examples/). A recorder serves them at
`/api/examples/<file>`, so they run as they are.

| | |
|---|---|
| [`scanner.html`](examples/scanner.html) | Everything in one file **without** client.js: systems, calls on the air, recorded calls, start / stop, live audio. Read it to see the protocol at work. |
| [`wall.html`](examples/wall.html) | A wall display: calls on the air in large type, emergencies first and red, recent calls, live audio. `?talkgroups=101,202`, `?system=…`, `?stereo` (every call at once, each talkgroup in its own place) |
| [`talkgroup.html`](examples/talkgroup.html) | One talkgroup: pick it, see it on the air, listen live, play its recordings, play each new recording as it arrives. |
| [`call-log.mjs`](examples/call-log.mjs) | A program (Node): append each recorded call to a CSV file, and POST it to a webhook. |

The pages' `?server=` (a page opened from elsewhere, talking to a recorder at another address) works only with signing in off, or with a token the page is given: none of them passes one.

To make one of the pages your own, copy it into a folder as `index.html`
and add the folder as an interface.

## Access from elsewhere

Signing in is **off by default**. Then anyone who can reach the port can
change the config, start and stop recording, and list folders on the
recorder's computer. Three things keep that safe:

- **The recorder only listens on `127.0.0.1`** unless it's told otherwise
  (`--bind 0.0.0.0` or `server.bind` in the config). Only do that on a network
  you trust.
- **[Signing in](#signing-in)**, when it's on: every request needs a user's
  access token, except what its `anonymous` setting allows.
- **Web pages from other sites are refused.** Every web page a browser shows
  could otherwise reach `ws://localhost:8080`. A browser sends the page's
  origin with each request. Each port accepts its own pages and anything that
  isn't a browser (no `Origin` header: scripts, Node, curl). It answers any
  other origin with **403** and logs `Refused a page from …` once. So an
  interface on port 8081 uses the API on 8081, with its own access: it can't
  borrow the built-in interface's by connecting to 8080.

To use the API from a page the recorder **doesn't** serve (a dev server, a
page on another machine, a file), add the page's origin to `allowedOrigins`
in the `server` section of the config, or in Setup > Interfaces under
**Pages served elsewhere**. Such a page gets the access of the port it uses
(control on the recorder's own). With signing in on, being listed only lets
it in the door: it must also send a token ([below](#a-page-on-another-origin)),
because the browser's sign-in cookie doesn't count for another site's page.

```json
"server": {
  "allowedOrigins": ["http://localhost:5173", "null"]
}
```

- An origin is `scheme://host[:port]`, exactly as the browser sends it, e.g.
  `http://192.168.1.50:3000`. It has no path.
- `"null"` is what a page opened from a file (`file://…`) sends. Note that
  browsers don't load ES modules into such pages, so client.js needs a served
  page.
- `"*"` allows every page. Only use it on a recorder nobody else can reach.
- Allowed origins also get CORS headers, so a page can `fetch()` from
  `/calls/` and `/api/`, and import `/api/client.js`.
- Changing the config through the API (`setConfig`) takes effect at once;
  editing the file needs a restart.

On a recorder bound to localhost, the `Host` header must also be a localhost
name. This blocks DNS rebinding, where another site points its name at
127.0.0.1. A reverse proxy that passes its own `Host` therefore needs its
origin listed (e.g. `"https://radio.example.com"`), or its name in
`server.hostname`. Bound to every address (`server.bind` `"0.0.0.0"`, the
Docker image), the `Host` must be an address, a name with no dot, or a name in
a local network's domain (`.local`, `.home.arpa`, `.internal`, `.lan`,
`.localdomain`) or a tailnet's (`.ts.net`); any other name, such as one in a
public domain, the same way. Either way, the names Setup → Access lists under
**Reachable at** (the tailnet's, Tailscale Serve's, a Cloudflare Tunnel's) are
answered too.

## Signing in

Signing in is optional and off unless the recorder's owner turns it on
(`server.auth` in the config; Setup or `trunk-pro access on`, see
[Remote access and signing in](../guides/remote-access.md#signing-in)). With it off, nothing
on this page changes and no token is needed.

With it on, every request needs a user's **access token** (or a browser's
session, signed in with a token or a [passkey](#passkeys)), except
`GET /api/version`, `/api/session`, `/api/login`, `/api/logout`,
`/api/passkey/login/start` and `/finish`, `/signin` and the API's static files (`/api/client.js`, `/api/docs`, `/api/schema`,
`/api/protocol.ts`, `/api/llms.txt`, `/api/examples/…`: nothing of the
recorder's own). A user is a person or program the owner adds: a name and
a role, `listen` or `control` (the same two as an interface's
[Access](#access); the dashboard calls them View and Admin), and an access
token to sign in with, whose secret is `trp_` and 64 hex digits. The
recorder makes the secret and shows it once; the config keeps only its
SHA-256. Ask the recorder's owner for one, `listen` unless your program
changes things.

Without a token, a request gets `anonymous`'s access (none unless set to
`listen`). A token sent (`Authorization: Bearer` or `?token=`) that isn't
one of the recorder's (removed, made again, mistyped) is refused with
**401** and `WWW-Authenticate: Bearer error="invalid_token"`, whatever
`anonymous` allows, so a program finds out rather than quietly getting
`listen`; a WebSocket is refused before it opens. (A browser's session or
a sign-in proxy in front still says who: a proxy may send a bearer token
of its own.) (The routes open to
anyone, below, still answer.) With no access:

- a browser asking for a page gets the recorder's sign-in page in its place,
  at the same URL (`GET /signin` is the same page on purpose: a visitor
  with anonymous `listen` access goes there to sign in, and is sent on to
  `/` after);
- everything else gets **401** with `WWW-Authenticate: Bearer`. A WebSocket
  is refused before it opens, so a browser only sees it close: ask
  `GET /api/session` to tell why.

**Three ways to send the token**, any of them, on any route (the WebSocket
and `/calls/` too):

| How | For |
|---|---|
| `Authorization: Bearer trp_…` | Scripts and programs, in any language, and WebSocket libraries that can set headers |
| The cookie `POST /api/login` sets, body `{"token": "trp_…"}` | Browsers. It holds a signed session, not the secret, and covers the WebSocket and `<audio>` too, on every port of that host name, for 30 days or until `POST /api/logout` |
| `?token=trp_…` in the URL | Browser pages that can't set a header (a WebSocket, an `<audio src>`) and can't use the cookie (another origin's page) |

**Prefer `Authorization: Bearer`.** A `?token=` is part of the URL, so the
secret ends up wherever URLs go: browser history, bookmarks, the logs of
any proxy or tunnel in front, and screenshots of the address bar. (The
recorder's answers carry `Referrer-Policy: no-referrer`, so its own pages
don't pass their URL on to other sites.) Use it only where nothing else
can carry the token. The cookie only counts for requests from the
recorder's own pages (same origin), never from another site's.

**A fourth: a proxy in front that signs people in** (Authelia, oauth2-proxy,
Cloudflare Access, `tailscale serve`; `server.auth.proxy`, see
[Behind a proxy that signs people in](../guides/remote-access.md#behind-a-proxy-that-signs-people-in)).
The proxy says who in a header (`Remote-User` by default), which the
recorder believes from the proxy's addresses alone, and only where the
cookie would count. Cloudflare Access (`proxy.cloudflare`) says who in the
token it signs (`Cf-Access-Jwt-Assertion`), which the recorder checks
against the team's keys, from any address; its plain email header counts
for nothing. A token or the cookie says who first. A program going
through such a proxy signs in at the proxy; a token works there as ever.
`POST /api/logout` doesn't sign out someone the proxy signed in: that's the
proxy's.

**What you get** is the lower of the port's access and the user's role.
`GET /api/session` answers `{ "auth": true, "access": "listen" | "control" | null, "user": "kiosk" | null, "proxy": true | false, "passkeys": true | false, "passkeyOrigin": "https://radio.example.com", "ownPasskeys": [{ "id": "…", "name": "Laptop", "created": 1767225600 }], "appSignIn": true | false, "apps": [{ "id": "…", "name": "Trunk Monitor on Luke's Mac", "user": "luke", "access": "listen", "created": 1767225600, "until": 1769817600 }], "app": { "id": "…", "name": "…", "until": 1769817600 } }`
for the request it's asked with (`proxy`: the proxy in front signed it in; `passkeys`: whether they work on this port, the built-in interface's, for the host it asked at; `passkeyOrigin`, from any port: the one origin they work at, left out where there's none; a page at another origin links there; `ownPasskeys`: the user's own passkeys, never their keys, left out when there are none or it isn't signed in as a user; `appSignIn`: an app signs in by way of the browser here, the built-in interface's port with signing in on, see [Apps](#apps); `apps`: the apps signed in as the user, every user's for one with control access on the built-in interface's port, left out when there are none; `app`: the app asking, when it's one, with when its token ends), and `hello` carries `access` and `user`.
`POST /api/login` answers `{ "access": "listen" | "control", "user": "kiosk" }`
(the user's role and name, whatever the port; signing in on or off) with the
cookie, or 401. When the owner changes access (a user removed, a role or an
interface's access changed, signing in turned on), connections it affects
are closed; reconnect, and the new `hello` says what you have now
(client.js does this). A connection opened with a session (the cookie) or
Cloudflare Access's token is closed when that expires.

**Signing out everywhere.** `POST /api/logout` with `{"all": true}`, on
the built-in interface's port, signs the user this request is out
everywhere: every browser's session of theirs signed in until now ends
(their connections close), this one's cookie too; 204. `{"all": true,
"user": "kiosk"}` does it for another user, with control access. It's
kept beside the config (`access-state.json`), not in it: no `config`
message follows. It ends sessions only: an
access token sent with each request (`Authorization: Bearer`, `?token=`)
still works, so a token that may have been seen is to be made again.

**An interface the recorder serves needs no change.** The browser signs in
once, on the sign-in page, and the cookie covers the dashboard and every
interface's port on that host name.

**Over plain HTTP the token travels in the clear**, like everything else the
recorder sends. That's fine on your own network, a VPN or an SSH tunnel.
Otherwise the owner can turn on HTTPS (`server.tls`, see
[HTTPS](../configuration/server-and-log.md#https)), or put a reverse proxy
that adds it in front; across the internet, use a VPN or tunnel rather than
exposing the port. Over HTTPS, or behind a proxy that sets
`X-Forwarded-Proto: https`, the cookie is marked `Secure`. Sent over plain
HTTP to a recorder that serves HTTPS, a request that carries a token, the
cookie or a sign-in isn't redirected but refused (400): the secret already
crossed the network; make that token again.

### Passkeys

Browsers sign in with a passkey too: the sign-in page and Setup do it, and
another page on the built-in interface's origin can (never another origin's:
these routes have no CORS). Passkeys work where browsers allow them, on
`localhost` or over HTTPS on the recorder's `server.hostname`, and at one
origin there, the dashboard's, which the recorder works out itself
(`passkeyOrigin`; see
[Passkeys](../guides/remote-access.md#passkeys)): an answer made at
any other origin, another port of the same name included, is refused. On
an interface's port these routes answer 403 (an interface's page links to
the dashboard's `/signin` instead); on a host with no passkeys, 400 and
`"passkeys": false`. Each is a WebAuthn ceremony in two steps, all `POST`
and JSON, its binary values base64url (no padding), as webauthn-rs reads them:

| Route | Body | Answer |
|---|---|---|
| `/api/passkey/login/start` | none | `{ id, options }`: `options.publicKey` for `navigator.credentials.get` (no credentials listed: the passkey says whose it is), `options.mediation` `"conditional"` (for autofill; leave it out to ask at once) |
| `/api/passkey/login/finish` | `{ id, credential }`: what `get` answered (`id`, `rawId`, `type`, `response`: `authenticatorData`, `clientDataJSON`, `signature`, `userHandle`) | As `/api/login`: the cookie and `{ access, user }`, or 401 |
| `/api/passkey/register/start` | `{ name }`: what to call it (1–40 characters) | `{ id, options }`: `options.publicKey` for `navigator.credentials.create` |
| `/api/passkey/register/finish` | `{ id, credential }`: what `create` made (`id`, `rawId`, `type`, `response`: `attestationObject`, `clientDataJSON`) | `{ name, id }`: its name (made the user's alone: "iPhone 2") and credential id, saved to the config |

Registering is for a user signed in (a session or a token), and adds the
passkey to that user alone. Signing in needs nothing. A ceremony waits 5
minutes for its finish, and signs in once (a sign-in's `id` is the waiting
state itself, signed by the recorder: nothing's kept for it until it
finishes). A session signed in with a passkey ends when the passkey is
removed from the config.

### Apps

An app (Trunk Monitor, a script with a browser to hand, another site's
page) signs in by way of the browser, so it's never handed the user's
token and needs no passkey of its own: the user signs in on the recorder's
page, as they always do, and allows the app there. It's OAuth 2.0's
authorization code flow with PKCE, as native apps use it (RFC 8252), so an
OAuth library does all of it; `GET /.well-known/oauth-authorization-server`
on the built-in interface's port names the endpoints. Nothing is
registered beforehand: `client_id` is the name the user is shown, and
there's no client secret. `GET /api/session` says whether a recorder does
this (`appSignIn`: the built-in interface's port, signing in on).

1. The app makes a secret, the **verifier** (32 random bytes as base64url
   will do), and opens this in the browser, on the built-in interface's
   port (on a Mac or iPhone, in a web authentication session):

   ```
   /app/sign-in?response_type=code&client_id=<name>&redirect_uri=<return link>
       &code_challenge=<challenge>&code_challenge_method=S256&scope=listen&state=<anything>
   ```

   | Parameter | |
   |---|---|
   | `client_id` | What the page, the log and the Users table call the app ("Trunk Monitor on Luke's Mac"), 64 characters at most |
   | `redirect_uri` | Where the browser takes the code: see below. Left out: the page shows the code, to copy into the app |
   | `code_challenge` | The SHA-256 of the verifier, base64url, no padding (43 characters). `code_challenge_method`: `S256`, the only one |
   | `scope` | The most the app wants: `listen` (the default) or `control`. It never gets more than the user's role, and the user may allow less |
   | `state` | Handed back as it came, for the app to tell its own request by |
   | `response_type` | `code`, or left out |

2. The user signs in if they aren't (a token, a passkey, or the proxy in
   front), and the page asks whether to allow the app, naming it, them,
   what it may do and where it returns. **Allow** sends the browser to
   `<redirect_uri>?code=<code>&state=<state>`; **Cancel** to
   `<redirect_uri>?error=access_denied&state=<state>`.
3. The app posts `{ "code": "…", "code_verifier": "…" }` (JSON, or a form
   as OAuth libraries send it, `grant_type=authorization_code` and
   `redirect_uri` checked if sent) to `POST /api/app/token`, within two
   minutes, and is answered

   ```json
   { "access_token": "trpa_…", "token_type": "Bearer", "expires_in": 2592000, "scope": "listen",
     "user": "luke", "access": "listen", "until": 1769817600, "id": "9f2c…" }
   ```

   or 400 `{ "error": "invalid_grant", "error_description": "…" }`: not a
   code for that verifier, used already, too old, or the user signed out
   everywhere since. A code works once.
4. It sends the token as an access token goes: `Authorization: Bearer
   trpa_…` with every request, `?token=` on the WebSocket where a header
   can't go.

**Where the code may go** (`redirect_uri`), with nothing registered:

| Return link | For | |
|---|---|---|
| `com.example.app:/signin` | An app on a Mac, iPhone, Android or Windows | A scheme of the app's own: a domain name backwards (it has a dot), so it can't be `javascript:`, `file:` or another app's short name |
| `http://127.0.0.1:<port>/…`, `http://[::1]:…`, `http://localhost:…` | A program or script on a computer | The program listens there until the browser arrives. On the device the browser is on, wherever the recorder is |
| `https://site.example/…` | Another site's page | Only an origin in `server.allowedOrigins`, by name (not `*`): the recorder's owner let that site in |
| none | A device with no browser, a terminal over SSH | The page shows the code and a **Copy** button |

Anything else, and the page says why instead of asking. The page says
which it is before the user clicks (**This device**, the other site's
name, or **Copy a code**).

**What the app holds** is a token of its own, not the user's and not a
browser's session: good until `until` (Unix seconds, 30 days on; then the
app signs in again), for what the user allowed and never more than their
role is now. It's the user, less what's theirs alone: an app's token
doesn't allow another app, add a passkey, make an access token, or change
who signs in (`server.auth`). `GET /api/session` asked with it carries
`app: { id, name, until }`.

**Ending it.** The app signs itself out with `POST /api/app/revoke
{ "token": "trpa_…" }` (RFC 7009; 200 whether it was one or not), or
`POST /api/logout` with its token. Its user removes it in the dashboard
(the top bar's key, or Setup → **Access**), which is `POST /api/app/revoke
{ "id": "…" }`; a user with control access removes anyone's, on the
built-in interface's port. It ends too when its user is removed or
[signed out everywhere](#signing-in), or the token or passkey they allowed
it with is made again or removed. Then its connection closes and its
requests answer 401. `GET /api/apps` lists `[{ id, name, user, access,
created, until }]`: an app's own, a user's, or everyone's for control on
the built-in port. Never the tokens: the recorder keeps their SHA-256,
beside the config with the rest of the sign-in state.

The log names each app as it's signed in and removed (`User luke: app
"Trunk Monitor on Luke's Mac" signed in, View (allowed by them, with a
passkey "Laptop")`), and what an app changes says so (`User luke (app
"…")`).

**Why it's safe to leave open.** The code is nothing without the
verifier, so another program that sees the return link gets nothing for
it; it's sealed by the recorder, good for two minutes and once. The page
that allows is the recorder's own, on the built-in interface's port:
`POST /api/app/approve` answers 403 from an interface's port or another
origin, the page isn't shown in a frame, and only a person signed in
allows (not an app, not an anonymous visitor). The return link is checked
when the page opens, again when the user allows, and the code carries it:
a token request that names another is refused.

**The server on one computer, the browser and app on another** is the
ordinary case: nothing in the flow is the recorder's address but the page
the app opens. Two things to know. Passkeys work at one origin
(`passkeyOrigin`); opened anywhere else, the sign-in page's passkey link
goes there with the app's request intact, and the app trades the code at
the address it was given. And over plain HTTP the page says
**Unencrypted**: the code and the token cross the network in the clear, as
everything else does there, so give the app an HTTPS or VPN address
([Remote access](../guides/remote-access.md)).

**Behind a proxy that signs people in**, whoever the proxy says is at the
browser allows the app, as they'd do anything else; the app's token then
ends with the user (removed, signed out everywhere). The app's own
requests still have to get through the proxy: `tailscale serve` passes
them; Cloudflare Access wants a service token's `CF-Access-Client-Id` and
`CF-Access-Client-Secret` headers, which let a program through and sign
nobody in.

### Pairing with a QR code

A phone or tablet app can be set up without typing anything: when the
owner makes a **View** token in Setup → **Access**, the banner that shows
its secret also shows a QR code, **Scan with an app**. The code is a
**pairing link**: the recorder's address, the token and the user's name.
Any app may read it. Nothing is registered, and the recorder makes and
stores nothing new for it: it's the token the banner shows once anyway.

```
trp://pair?url=<address>&token=<secret>&name=<user name>
```

| Field | |
|---|---|
| `url` | The built-in interface's origin, `http://192.168.1.20:8080` or `https://radio.example.com`: scheme, host, port if not the scheme's own, no path. The page offers each address other devices reach (Setup's **Reachable at**), the page's own first unless it's this computer's (`localhost`); the owner picks the one the phone will use |
| `token` | The user's access token, `trp_` and 64 hex digits |
| `name` | The user's name on the recorder (`Joe's iPhone`), to show; the token says who, not this |

Each value is percent-encoded (`encodeURIComponent`), so a URL parser
gets them back exactly. **Ignore any other parameter**: fields may be added
later, and a link with them still pairs.

**Reading it.** Scan with the platform's own reader (AVFoundation's
`AVMetadataObjectTypeQRCode` or VisionKit's `DataScannerViewController` on
iOS, ML Kit or ZXing on Android, `BarcodeDetector` or jsQR in a browser);
the code is byte mode, UTF-8. Then:

1. Parse the text as a URL. It's one when the scheme is `trp` and the host
   is `pair`; anything else isn't a pairing link.
2. Take `url`, `token` and `name` from the query. `url` must parse, with
   scheme `http` or `https`; `token` must match `^trp_[0-9a-f]{64}$`.
3. Ask `GET <url>/api/session` with `Authorization: Bearer <token>`.
   `access` is `"listen"` and `user` the name: it works from here. A 401
   is a token that's been removed or made again. A request that never
   arrives is an address this device can't reach (`localhost`, another
   network): say so, and let the user type another.
4. Keep the token where the platform keeps secrets (the Keychain, Android's
   Keystore), never in plain settings, and send it as any token goes
   (`Authorization: Bearer`, `?token=` on a WebSocket where a header
   can't go; see above).

```js
// A pairing link → { url, token, name }, or null when it isn't one.
function readPairingLink(text) {
  let u;
  try { u = new URL(text); } catch { return null; }
  if (u.protocol !== "trp:" || u.host !== "pair") return null;
  const q = u.searchParams;
  const url = q.get("url") ?? "", token = q.get("token") ?? "", name = q.get("name") ?? "";
  try { if (!/^https?:$/.test(new URL(url).protocol)) return null; } catch { return null; }
  if (!/^trp_[0-9a-f]{64}$/.test(token)) return null;
  return { url, token, name };
}

const p = readPairingLink(scanned);
const session = await fetch(`${p.url}/api/session`, { headers: { Authorization: `Bearer ${p.token}` } });
// 200 { access: "listen", user: "Joe's iPhone", … }: then new TrunkClient({ server: p.url, token: p.token })
```

```swift
// Swift: the same, from the scanned string.
func readPairingLink(_ text: String) -> (url: URL, token: String, name: String)? {
    guard let c = URLComponents(string: text), c.scheme == "trp", c.host == "pair" else { return nil }
    let q = Dictionary((c.queryItems ?? []).map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { a, _ in a })
    guard let s = q["url"], let url = URL(string: s), ["http", "https"].contains(url.scheme ?? ""),
          let token = q["token"], token.range(of: "^trp_[0-9a-f]{64}$", options: .regularExpression) != nil
    else { return nil }
    return (url, token, q["name"] ?? "")
}
```

**Opened by the camera.** An app may register the `trp` scheme, so the
system camera opens the link in it; but any app can claim `trp`, and on
iOS which one opens it is undefined when two do. Scan inside the app; treat
a link that arrives from elsewhere like one scanned, and ask before
adding it ("Add radio.example.com as Joe's iPhone?").

**What it gives, and how it ends.** A user's own token: View, and no
expiry. That's the difference from [Apps](#apps), which signs an app in
through the browser and gives it a token of its own for 30 days (and can
ask for Admin). Pair a phone that's only to look and listen; use the
app sign-in where the person should sign in themselves, or the app needs
more. The token stops working when the owner removes the user or makes
their token again; then requests answer 401, and the app should say so
and offer to scan again.

**The code is the secret.** A photo of it is the token: the page shows it
only for View, and only while the secret itself is on screen (**Done**,
removing the user or leaving the page takes it away; an Admin token never
gets one). Over plain HTTP the token crosses the network in the clear, as
[above](#signing-in); give the phone an HTTPS or VPN address where there
is one.

**Making one yourself**, for a token you already have (a headless
recorder, a kiosk set up by script): the same link, percent-encoded, as
a QR code by any tool, e.g.
`qrencode -t ansiutf8 "trp://pair?url=http%3A%2F%2F192.168.1.20%3A8080&token=trp_…&name=kiosk"`.

### curl

```sh
TOKEN=trp_…   # from the recorder's owner
curl -H "Authorization: Bearer $TOKEN" "http://radio.local:8080/api/v1/calls?limit=5"
curl -H "Authorization: Bearer $TOKEN" -o call.wav "http://radio.local:8080/calls/<path>.wav"
curl http://radio.local:8080/api/session -H "Authorization: Bearer $TOKEN"
```

### Python (WebSocket)

With [`websockets`](https://websockets.readthedocs.io/) 14 or later
(`pip install websockets`; older versions call the argument `extra_headers`):

```python
import asyncio, json, os
from websockets.asyncio.client import connect

async def main():
    headers = {"Authorization": f"Bearer {os.environ['TRP_TOKEN']}"}
    async with connect("ws://radio.local:8080/api/ws", additional_headers=headers) as ws:
        async for text in ws:
            if isinstance(text, bytes):
                continue  # live audio
            m = json.loads(text)
            if m["type"] == "hello":
                print("access:", m["access"], "as", m.get("user"))
            elif m["type"] == "concluded":
                print(m["entry"]["record"]["talkgroup"], m["entry"]["path"])

asyncio.run(main())
```

A wrong token, or a removed user's, fails the handshake with HTTP 401.

### A page on the recorder's own origin

A page the recorder serves is behind the sign-in page already, so by the
time it runs the browser is signed in and `new TrunkClient()` just works. A
page that offers its own sign-in (say, to step up from anonymous `listen` to
`control`) posts the secret, then connects:

```js
import { TrunkClient } from "/api/client.js";

async function signIn(secret) {
  const r = await fetch("/api/login", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ token: secret }) });
  if (!r.ok) throw new Error(await r.text()); // 401: not a token of this recorder
  return r.json(); // { access, user }: who signed in
}

const session = await (await fetch("/api/session")).json();
if (session.access !== "control") console.log(await signIn(prompt("Access token")));
const rec = new TrunkClient();
rec.on("hello", (m) => console.log(`${m.access} access, as ${m.user ?? "nobody"}`));
```

The cookie is `HttpOnly`: the page never reads it back (signing in again
replaces it). Sign in before
making the client; a client already connected keeps the access it was
greeted with until it reconnects. After a sign-out (`POST /api/logout`), the
recorder closes nothing by itself (signing out everywhere does); reload the page. A page that would rather
not ask for the secret itself links to `/signin`, the recorder's sign-in
page, which goes on to `/` once signed in (the dashboard's **Sign in** does
this).

### A page on another origin

A page served by something else (a dev server, another machine) needs its
origin in `server.allowedOrigins` ([above](#access-from-elsewhere)) **and** a
token: the cookie doesn't count for it. Send it as a Bearer header on
`fetch()` (the recorder answers the CORS preflight that brings). A browser
can't put a header on a WebSocket, so client.js puts the token on the
WebSocket's URL, and on `callUrl`'s for `<audio>`:

```js
const server = "radio.local:8080";
const token = localStorage.getItem("trpToken"); // however your page keeps it

const { TrunkClient } = await import(`http://${server}/api/client.js`);
const rec = new TrunkClient({ server, token });
const res = await fetch(`http://${server}/api/v1/calls?limit=20`, { headers: { Authorization: `Bearer ${token}` } });
const { entries } = await res.json();
```

`client.js` and the rest of `/api/`'s static files are open, so the import
needs no token; everything that shows the recorder (the WebSocket,
`/api/v1/`, `/calls/`) does.

### Making users

The owner adds users in Setup (**New token**) or with `trunk-pro access add
<name> [--access listen|control]`. A program with control access can add one
too: `{"type": "createToken", "id": 1, "name": "wall", "access": "listen"}`
makes user `wall` with an access token, answered to it alone with
`tokenCreated` (`id`, `name`, and the token's `secret`, or `error`). It works
with signing in off too. Removing a user is a `setConfig` without them in
`server.auth.users`. A listen-only connection's config has no `server.auth`, nor anything else its pages don't show ([what View is sent](../configuration/server-and-log.md#what-view-is-sent)). Each comes as its default or is left out.

## How a connection goes

1. **Connect** to `ws://<host>:<port>/api/ws` (`wss://` when the recorder
   serves HTTPS: a page served by it uses its own scheme, `wss:` from an
   `https:` page; client.js does this). Set `binaryType = "arraybuffer"`
   if you'll want live audio or [compressed messages](#compressed-messages-deflate1)
   (`?deflate=1`, for a recorder on another computer). With signing in on, bring an access token
   ([Signing in](#signing-in)).
2. **The greeting.** The recorder sends how things are now as ordinary
   messages, the same ones it sends later when they change: `state`,
   `config`, `talkgroups` and `unitNames` (one for each system), `units` and
   `mdcUnits` (each system with some), `heard`, `found`, `history` (the last 300
   recorded calls), `survey`, `monitorEvent` (each recent event), `host`;
   with control access also `radios`, `tune` (the last gain
   tuning, if any), `keys`, `plugins`, `interfaces` and `reach`. **`hello`** comes
   last. It means you're caught up: draw the first screen then, and don't
   treat something missing as missing before it (a system with no
   `talkgroups` message has no talkgroups).
3. Then **messages as things happen**, to every connected client:
   - `state` when recording starts or stops
   - `status` about twice a second while recording: systems, sources and the
     calls on the air
   - `stats` once a second while recording: every measured series' value
     (see [Statistics and history](#statistics-and-history))
   - `host` every 2 s: the computer and the plugins (desktop app)
   - `concluded` for each recorded call
   - `monitorEvent` when something notable happens
   - `config` when anyone changes the config (with its `version`)
   - …the full list is [below](#messages-from-the-recorder).
4. **Subscribe** to what costs the recorder something to make, while you
   show it: `{"type": "subscribe", "topics": ["spectrum:0", "log"]}`. A
   connection gets none of these until it asks; each `subscribe` replaces the
   last. Topics: `spectrum:<source>` (the waterfall, ~7/s), `log` (every
   control channel message as a line; `log:<shortName>` one system's), `rf:<source>` (`rfDetail`, 1/s),
   `decode:<shortName>` (`decodeDetail`, 1/s), `platform` (per-core and
   per-interface figures in `host`), `unit` (`unitEvent`: what each radio
   does, as it happens), `voice` (a call's vocoder frames) and `product` (what plugins make of calls: the
   `product` message). With nobody subscribed the recorder doesn't compute
   them.
5. **Send commands** as JSON text whenever you like. Answers to your own
   commands (`error`, `notice`, `dir`, `trConfig`, `radios`,
   `store`, `configSaved`, `subscribed`, `statsResult`, `radioResult`, `callsResult`,
   `licenseResult`, `callSignResult`, `pluginActionResult`, and `plugins` when you sent
   `plugins`) come to your connection only. A command the recorder can't
   read (a field missing or of the wrong kind, an unknown `type`) is answered with an `error`. Everything else goes to every client: after
   `addPlugin`, `removePlugin` or a plugin's `install` everyone gets `plugins`,
   and after `setConfig` or `channelFile` everyone gets `config`; every
   `setConfig` is answered to its sender with `configSaved`.
6. **Reconnect** when the socket closes: its close code says
   [why](#why-a-connection-closed) (the recorder quit, your access changed, …).
   A new greeting brings you up to date, `hello.access` included.
   Per-connection settings (live audio, subscriptions) must be sent again
   after it.
7. **A quit** (Quit, Ctrl-C, a service stop or restart): the connection closes
   with code `4000`, after whatever was sent before it. The built-in interface stops there. A display
   that should come back after a restart keeps trying, more slowly. client.js
   retries every 5 s and sets `exited`. A recorder that is exiting closes new
   connections the same way. An update of the recorder closes with `4005`.

### Why a connection closed

The recorder's close says why: its code, and its reason the name client.js
gives it (`CLOSING`, and `closedWhy(code)` for the name). Any other code, or
none, is the connection lost (the network, the recorder's process gone):
`"lost"`.

| Code | Reason | | Then |
|---|---|---|---|
| `4000` | `quit` | The recorder is exiting | It may be back: try again, slowly |
| `4001` | `behind` | It fell behind and missed messages (client.js closes with it too, for a tab that wasn't running) | Reconnect: greeted afresh |
| `4002` | `access` | Its access changed (the config's users or interfaces, signed out everywhere) or what it signed in with expired | Reconnect: greeted with what it has now, or refused |
| `4003` | `refused` | It lost its access just as it connected. Rare: see below | Sign in (`GET /api/session` says how) |
| `4004` | `unserved` | The interface it came through isn't served on its port any more | |
| `4005` | `update` | The recorder is starting again on another version of itself | Reconnect: it's back in seconds, and `hello.version` says which version. A page the recorder serves should load itself again |

**A connection that may not connect never opens**: the recorder answers the request itself with HTTP 401, so there's
no close code from it. A program sees the 401; a browser isn't told, and closes with `1006`: `"lost"`, as when the
recorder is off. So after a `"lost"` before `hello`, ask `GET /api/session` (client.js's `session()`): if it
answers, its `access` is null when you must sign in first.

Unknown message types should be ignored: new ones may be added.

## Concepts

**Phase.** The recorder is `idle`, `starting`, `running` or `stopping`.
The `state` message carries it, with `error` (why it stopped
or couldn't start), `ended` (a capture file played to its end) and `restartNeeded` (the config was edited since Start, in what a run reads only when it starts: Stop, then Start, to take it). `appRestart` lists the storage settings saved since Trunk Recorder Pro started that its store reads only then (`lowWrite`, `radioIndex`, …, by their keys under `storage`; left out when none): they take effect when it next starts.

**Systems.** `config.systems` are trunked systems: P25, SmartNet, DMR,
NXDN and EDACS. Each has its own `shortName`, which is also the folder its calls are
saved in, and its `sites`, each a control channel it is recorded from. A call
heard on several sites of a system is one call: every copy is recorded and the best saved (`recording.dropDuplicateCalls` off saves every copy); a call's `site`
(and `alsoOn`, the other sites carrying it) are site names. While running,
`status.status.systems[i].index` is the number that calls and live audio
carry as `system`, and `systems[i].sites[]` has each site's control channel,
identity and decode counts. A site's identity (`nac`, `wacn`, `sysId`, `rfss`, `site`, and for DMR, NXDN and TETRA `colorCode`, `mcc`, `network`, `ran`) leaves out
what hasn't been heard yet, so test a field with `!= null`. It is the system's position among the systems
being **recorded** (enabled, with a site that has a control channel), so
match on `shortName` rather than on positions in the config.

**Conventional systems.** `config.conventional[k]` are groups of fixed
frequencies. Their calls are numbered after the trunked systems' (and
`status.systemNames` names every number, `status.systemIds` has its `id`); while running they're in
`status.systems` too, after the trunked ones, with `sites: []` and
`conventionalOpen` (channels open now). Each channel's calls are filed under
a talkgroup: the channel's `talkgroup` (TG Number); without one, a digital
channel's (P25, DMR, NXDN) the talkgroup the air names, an analog channel's
its frequency in kHz (a later row on one frequency adds a digit: 1543251).

**Calls and transmissions.** A call is usually a talkgroup's conversation, its
transmissions until it has been quiet for the call timeout. A system with
`recording.conversationMode` false (its own `recording` rules) makes each
transmission a call of its own. On a system with several sites every copy is
recorded and the best saved; a copy is dropped only when the saved one holds
all of it, so a few may be saved twice. Copies of one transmission saved share
their `CallRecord.transmission_id`.

**Calls on the air vs. recorded calls.**
- `status.calls` (`CallView[]`) are the calls happening right now. That
  includes ones being followed but not recorded: `state: "monitoring"` with a
  `reason` such as `"encrypted"` or `"unknownTg"`.
- A recorded call arrives once, finished, as `concluded`. Its `entry` is a
  `CallEntry`: `path` (where its files are) and `record`, Trunk Recorder's
  call JSON (`CallRecord`). The same entries make up the `history` message, newest
  first.

**Talkgroups** are numbers. Their names (`alphaTag` / `talkgroup_tag`) come
from each system's talkgroup file (the `talkgroups` message), and are
`""` when the talkgroup isn't in it. **Units** (radios) are numbers too:
`CallView.sources`, `CallRecord.srcList`. Their names come from the
user's unit names (the `unitNames` messages), the talker
aliases heard on the air (the `units` messages, then the `unitAlias` messages),
and `srcList[].tag`.

**Times.** Engine times (`nowS`, `startS`, `timeS`) are seconds since
recording started. Times in call records are Unix seconds / milliseconds.
Frequencies are Hz everywhere.

## Messages from the recorder

Every message is a JSON object with a `type`. Exact fields are in
`FromRecorder` in protocol.ts.

| `type` | When | What's in it |
|---|---|---|
| `hello` | Last of a connection's greeting: you're caught up | `version`, `platform`, `startedAt` (when the recorder started, Unix s: Stop and Start don't change it, an update's restart does; absent in the browser build), `api`, `configPath` (control access only), `surveyBands`, `access` (`"listen"` or `"control"`: what this connection may do), `user` (the user it [signed in](#signing-in) as, by name; absent without one), `capabilities`: what it can do beyond recording, of `service` (a program of its own: quit, files by path, the log, M4A encoding), `drivers` (USRP, Airspy, SoapySDR, finding radios), `plugins`, `interfaces`, `host`, `keys`, `tuneGain` (tuning a radio's gain), `releaseRadio` (releasing a radio while recording, and resuming it), `audioOpus` (live audio as [Opus](#opus-to-save-bandwidth) on request), `deflateText` ([compressed messages](#compressed-messages-deflate1) on request), `update` (installing a newer release of itself: `installUpdate`; only where this copy can be replaced), `calls` (the call store, for `callsQuery`) and `history` (the dashboard's history further back than a week, for `statsQuery`'s `30d`, `90d` and `1y`; the desktop app has all of them, `calls` and `history` while its call store is open, and the browser build none: show only what works, and a command for one it lacks gets an `error`). The rest of the greeting is the messages below, sent first |
| `history` | On connecting | `entries`: the latest calls (≤ 300 `CallEntry`), newest first; `next?`: where older calls go on from (a `callsQuery` `cursor`), present when there are more; `dropped`: this run's calls lost in the last 30 minutes (≤ 200 `DroppedCall`, newest first, each as a `callDropped` without its `type`). Then `concluded` and `callDropped` for each new one |
| `units` | On connecting, for each system with some | `system` (short name), `csv`: the talker aliases saved, as CSV: `unit,alias,source,time,wacn,sys,tg`, the newest line per unit wins. Then `unitAlias` for each new one |
| `talkgroups` | On connecting, for each system with some; whenever they're replaced | `system` (short name), `talkgroups`: its talkgroups, a row each in Trunk Recorder's columns: `number`, `mode`, `alphaTag`, `description`, `tag`, `category`, `priority` (1 unless set; −1 means ignore), `preferredNac` (0: none), `preferredSite`, `ignore`, and `comment` (the `#` lines above its row in the file it came from), `extra` (`[column, value]` pairs of columns Trunk Recorder doesn't know) and `origin` when it has them. `[]`: none now. A row's `origin` is where its names came from — its last change, not its history: `kind` (`"file"`, `"radioReference"`, `"directory"`, `"trunkRecorder"`, `"edited"`), `name` (the file's or directory's), `at` (Unix s) |
| `talkgroupEdited` | One talkgroup of a system's was edited (`setTalkgroup`) | `system`, `talkgroup`, `edit`: the cells it set; `origin`: its origin when the edit changed its names (not for Ignore alone). Make the same edit to the rows you keep: only that row changes, and a row is added when missing and something is set (`client.js` does this) |
| `unitNames` | On connecting, for each system with some; whenever they're replaced | `system`, `unitNames`: the system's own names for its radios (Trunk Recorder's unitTagsFile), in order, a row each: `unit` (a unit ID; or many: a range `47000-47999`, a pattern of digits `55*` (`?` one digit, `*` any, each run of them a group), or a regular expression between slashes, `/^1(\d{3})$/`), `name` (a pattern's groups as `$1` or `\1`: `Engine $1`), `origin`. A radio's own row names it; failing that, the first range or pattern that takes it. `[]`: none now |
| `unitNameEdited` | A radio was named (`setUnitName`) | `system`, `unit`, `name` (`""`: its own row taken out), `origin`. Make the same edit: its own row (`unit` the ID) gets the name, added before the first pattern when it has none (`client.js` does this) |
| `mdcUnits` | On connecting, for each system with some | `system` (short name), `units`: the radios whose IDs came in MDC1200 (the radio registry's; show them in hex). Each call's `srcList` says it after |
| `plugins` | On connecting (control access); after plugin changes; answers `plugins` | `plugins` (`PluginInfo[]`), `encoderFound` |
| `state` | Recording starts / stops, or what waits for a restart changes | `phase`, `error`, `ended`, `restartNeeded`, `appRestart` |
| `status` | ~2/s while running | `status` (`EngineStatus`: totals, `systemNames`: every system's short name by its number, `systemIds`: its `id`, likewise, `systems[]` (trunked, then conventional; each by its config `id`, with `key`, where its series are; `enabled: false` for one switched off while recording goes on) with `share` (a system shared with the directory: `{ state: "needsCallSign" | "waiting" | "shared" | "error", lastShared, error, retryS }`, `retryS` when one that failed is tried again, Unix s (null while it is); else null), and each site (by its config `siteId`, with `key`, where its control channel's series are: `<key>/cc/…`) with its control channel, decode counts `good`/`bad`, site identity, `callsigns` (the FCC call signs a Motorola control channel sends, each with its `freqHz`), `adjacent` (the neighbouring sites it announces, each its address as `identity`, in the fields its kind's sites state (P25 `wacn`, `sysId`, `rfss`, `site`; NXDN `sysId`, `site`; LTR-Net `site`; TETRA `mcc`, `network`, `site`), and `freqHz`: other systems' too); patches and the like are in `decodeDetail`), `sources[]` (each radio: its `id`, its `label` (what it opens), its rate as set and `rateMeasured`, drops (`dropped`; of them `droppedQueue`, for want of room in the queue to its decoder, and `droppedUnreported`, found against the clock), how its decoding keeps up over the last few seconds (`decodingPct`, the share of the time its decoding thread was busy; `queuePct`, its queue at its fullest; `waitedMs`, the longest a block took from its driver to its decoder), errors and the last (`lastError`, `lastErrorS`), while it's down (failed, no samples since) since when (`downS`) and when it's tried again (`retryS`), frequency error measured `errorPpm` and the correction `tunePpm`, `released` while released with `releaseRadio`), `load` (share of real time the decoder is busy), `calls` (`CallView[]`, on the air now) |
| `spectrum` | Topic `spectrum:<source>`: ~7/s while running | `source`, `centerHz`, `rateHz`, `bins`: 512 levels in dBFS, lowest frequency first, spanning `centerHz ± rateHz/2` |
| `stats` | 1/s while running | `t` (Unix s), `values`: series name → value now ([Statistics and history](#statistics-and-history)), `problems`: what the recorder judges wrong with its sources, sites and systems now ([Problems](#problems)); a listen-only connection's without `updateFailing` |
| `host` | Every 2 s (desktop app) | `t`, `values` (the computer's and plugins' series), `platform` (OS, cores, container and its limits, `disks[]` (`{ name, path, mount, totalBytes, freeBytes }`; the RAM spool's as `spool`, with `kind` (`"RAM disk"`, `"tmpfs"` (/dev/shm), `"service"` (systemd's runtime folder) or `"folder"`), calls `overflowed` to disk, times it was `removed` while running, and `missing`: gone and not made again), `folders[]` (the folders calls are written to, `recordings` and, while it's on, `spool`: `{ name, path, ok }`, `ok` null until checked; while one can't be written to, `why` in a few words, `detail` (what was being done and what the system said), `fix`, `since` and `lost`: files not written since), `probes[]` (connectivity checks), `clock` (the clock's health: the operating system's sync and time service, a measured offset from `server`, `driftMs` (the recording's own clock against the wall clock: shown, not judged, since call times are corrected for it), the radio systems' clocks, and `problem`: the recorder's verdict), `spotlight` (macOS: whether Spotlight indexes the recordings folder), `update` (a newer release, `{ version, url, install }`, null without one; `install` says whether `installUpdate` can install it here, and if not why, and what does), `unavailable`: what this platform can't tell and why), `problems`: what the recorder judges wrong with the computer, its disks, folders and clock, and the plugins ([Problems](#problems)). A listen-only connection's `platform` leaves out where on the computer things are kept: the disks' `path` and `mount`, the folders' `path`, `detail` and `fix`, `spotlight`, and `update`'s `install`; and its `problems` the plugins' and `updateFailing`. |
| `reach` | Every 2 s (desktop app); control access only | where the built-in interface can be reached this run: `now`, the address listened on, and `saved`, `server.bind` as saved, each `{ address, listen }` with `listen` `"thisComputer"`, `"every"` or `"one"`; `flag`: `now` is `--bind`'s; `routes[]`, `{ via, url, iface?, public, direct }`, `via` `"local"`, `"network"`, `"tailnet"`, `"tailscaleServe"`, `"funnel"`, `"cloudflare"` or `"hostname"`, `public` from anywhere on the internet, `direct` gone when it listens on this computer only |
| `rfDetail` | Topic `rf:<source>`: 1/s | `source`, `profile` (the noise floor in equal slices across the band, dBFS per FFT bin: 64, fewer under 1.92 MS/s), `channels` (each channel on it: power, floor, SNR, carrier offset, the receiver's eye opening or CQPSK phase error) |
| `decodeDetail` | Topic `decode:<shortName>`: 1/s | `system`, `channels` (the system's channels as received now, each with its `site`), `sites` (each running site's `index`, `name`, and a watched site's (DMR, NXDN, LTR) `watched`: its `kind`, `facts`, `carriers` (each's `role`, `number`, `other` code and `calls`), `channels` and `unknown` numbers, one shape for every protocol), `patches` (the patches standing now, each once: `supergroup` and `members`) |
| `monitorEvent` | Something notable happened | `t`, `level` (a problem's levels: `info`, `warning`, `error`), `kind` and its fields. A trouble that lasts is a [problem](#problems), and its event is its start or its end: `problem` and `problemGone`, each with `problem` (`about`, `level`, `what`, `since`, as the list has it) and what the thing it's about was called then, when it has a name: `system` (short name; a site's and a system's), `site` (a site's own name), `title` (a source's, as `status` has it) and `device` (a source's radio once known: `kind` (its `type`) and `serial`, or `address` for a radio on the network). What it's about is `about`, by id; the names are for words only. A problem becomes news once it has lasted 10 s (one that comes and goes faster isn't sent), its end only if its start was, and its start again if its level rises. A site switched off or a radio released, recording stopped: each problem told ends. The rest happen once: talkgroups and radios (`tgFirstSeen` with `system`, `talkgroup`, `alphaTag`; `unitFirstSeen` with `system`, `unit`, `alias`; `tgActive`, `unitActive`, `unitAffiliated`, `callVolume` with `system` and `watcher`), tones (`tonePattern`: `system`, `talkgroup`, `alphaTag` (its name, as its call has it), `text`, `signals`), the RAM spool full (`spoolFull` with `calls`, `error`), the clock set (`clockStep` with `byMs`, `warning`), and a plugin's alerts (`alert`: `plugin`, `title`, and when it says them `text`, `rule`, `system` (short name) and `systemId`, `talkgroup`, `unit`, the call by `transmissionId` and `path` or, still running, `callId`; [the plugin's `alert`](../developer/plugins/protocol.md#alert)). A problem's start and its end are one episode, by what it's about and its `what.kind` (and `what.service`, when it has one): both carry `episode` (its id) and `sinceS` (when it first started), the end `ends: true`, and `times` once it has started more than once — the same problem back within 15 min at the same level goes on, its start sent again counted. Keep at most one start and one end of an episode: a start replaces the episode's events, an end its end. The recorder keeps the latest 500 of `tgFirstSeen`, `unitFirstSeen` and `tonePattern` and the latest 1000 of the rest, so new radios don't push out the troubles (`web/src/events.gen.ts`). What's going on now is the problems list, not the feed. A plugin's problems' events go to control access only, as its problems do, and so do `updateFailing`'s. The kinds are `MonitorEvent` in protocol.ts |
| `unitEvent` | Topic `unit`: as it happens | `event`: what a radio did, on the control channel or a call, as the `unit` plugin topic has it ([`UnitEvent`](../developer/plugins/events.md#unit)): `system`, `system_id`, `short_name`, `site`, `site_id`, `kind` (`registration`, `deregistration`, `affiliation`, `acknowledge`, `location`, `data_grant`, `answer_request`, `private_call`, `call_alert`, `emergency_alarm`, `position` with `lat` and `lon`, `alias` with `text`), `unit` and its `tag`, `talkgroup` and its `alpha_tag`, `emergency`, `time` (Unix s). Calls (grants) come as `status` and `concluded` |
| `subscribed` | Answers `subscribe` | `topics` |
| `callsResult` | Answers `callsQuery` | `id` (as asked), `entries` (`CallEntry[]`, newest first, ordered by start time then path), `next?` (present only when more calls remain: send it back as `cursor` for the next page), `error?` (the call store is off or failed: the page is the recent calls alone) |
| `keys` | On connecting, and after an unlock, a lock or a config change (control access) | `sources[]`: `{ name, systems, unlocked }`, each key container that waits for a password |
| `statsResult` | Answers `statsQuery` | `id`, `from`, `to`, `loading` (the history files are still being read), `since` (how far back the history goes, Unix s, any series; null: nothing yet: a span longer than a week is worth offering only once the history reaches past the shorter one), `series`: name → `{ t0, stepS, v, lo, hi, n }` |
| `radioResult` | Answers `radioQuery` | `id`, `what`, and by `what`: `rows` (talkgroups / radios / frequencies / tone patterns heard), `outOfBand` (freqs), `row` and its detail, `systems` (summary), `histogram` |
| `pluginActionResult` | Answers `pluginAction`, to its sender | `id`, `ok`, `message`: what the plugin said of it (or why there's no answer: it isn't running, or didn't answer within 15 s) |
| `concluded` | A call was recorded | `entry`: `{ path, record, audio, json, products? }`; `audio` / `json`: whether they stay in the recordings folder once the plugins are done (`audio`: some audio, .wav or .m4a, stays: **Keep .wav** / **Keep .m4a**; `json`: **Keep call JSON**; false: deleted then); `products`: what plugins made of it so far (a `product` each, without its `call`) |
| `product` | A plugin made something of a call (topic `product`) | A [product](../developer/plugins/events.md#products): `transmission_id`, `by`, `time`, `call` (`system_id`, `short_name`, `talkgroup`, `talkgroup_tag`, `freq_hz`, `path`), `kind` and `data` (`transcript`, `page`, `acars`, or a plugin's own; each has a `text`). It belongs to every `CallEntry` whose `record.transmission_id` is its: add it to their `products` |
| `callDropped` | A call was lost, as the recorder decides | A `DroppedCall`: `callNum` (as a saved call's `call_num` and `status.calls[].id`), `system`, `site?`, `talkgroup`, `alphaTag`, `freqHz`, `source?` (the `id` of the source it was recorded on), `startTime` (Unix s), `lengthS` (grant to loss), `stage` and `why`: `notSaved` (recorded, not kept) for `silent` (no voice, **Keep silent calls** off), `short` (under `minCallS`), `encrypted` (the voice turned out encrypted, **Record encrypted** off) or `writeFailed` (its files couldn't be written; `detail` says why) or `noData` (a **Data only** system's call nothing was decoded from) or `noise` (an analog conventional call that held one steady sound, hiss or a whistle, **Hiss and whistles** off); `notRecorded` (never recorded) for `noSource` (no radio's band takes in its frequency) or `noRecorder` (every recorder busy). A recorded one has `signal`, `noise` (dBFS) and, unless its write failed, `voiceFrames`, `badFrames`: strong signal and no frames is a radio keyed without talking, weak or many bad frames a reception problem. Calls passed over on purpose (an encrypted grant, a talkgroup not on the list) aren't lost. Each `notSaved` one is one of `notSaved` |
| `callFiles` | A call's upload plugins are done, and it kept other than its entry said (an upload failed and its files stay) | `path`, `audio`, `json` |
| `log` | Topic `log` (warnings and errors always) | `lines[]`: `{ timeS, kind, text, system?, site?, time?, level? }` — `kind` e.g. `"error"`, `"control"`, `"alias"`, `"plugin"`, `"info"`, or a control-message kind; the decoder's lines have `timeS` (seconds into the recording), the recorder's own `time` (Unix seconds) and `level` |
| `voice` | Live voice, while listening with `voice` | `chunk`: the `voice` plugin topic's chunk ([Vocoder frames](#vocoder-frames)) |
| `unitAlias` | A talker alias was heard | `system` (short name), `unit`, `alias` |
| `heard` | On connecting; conventional codes heard changed | `heard`: frequency (Hz, as a string) → `HeardCode[]` |
| `found` | On connecting; as a survey finds signals, or the recorder while it records (`findSignals`; mere counts at most every 10 s); one is ignored | `signals`: every signal found on the air, kept between runs (`FoundSignal[]`, by frequency): what it is (as a `survey` candidate says it), `heard` (times: once a scan, once a pass of one kept going, and each transmission heard while recording), `firstMs`, `lastMs`, `ignored`, `dry` (listens running that told nothing new) and `code` (a conventional channel's, as found; every code since is in `heard`). Whether one is set up already is the config's to say |
| `config` | On connecting; the config changed (anyone's `setConfig`, a plugin added…) | `config`, `version` (what an edit is sent with) |
| `configSaved` | Answers `setConfig`, to its sender | `version` (the config's now), `error` when the edit wasn't taken (the config changed elsewhere meanwhile, or it's bad) or couldn't be saved |
| `tokenCreated` | Answers `createToken`, to its sender | `id`, `name`, `secret` (the new user's access token's, shown this once: the config keeps its hash) or `error` (a bad or taken name) |
| `radios` | On connecting (control access); answers `listRadios` and `findRadios`; again when a saved config names a radio on the network anew | `radios[]`: every radio found, one record for every kind (`FoundRadio`), each driver's in its order (an RTL-SDR's place among the RTL-SDRs is its index): `kind` (a source's `type`), `by` (`serial`, `args` or `address`: what names it) and `id` (that name, as a source gives it), `label`; `bus` (an RTL-SDR's USB bus), `driver` (a SoapySDR device's), `caps` (what it said it is when last opened or asked: `model`, `rates` or `rateRange`, `oversampleRange`, `gains`), `error` (a radio on the network that didn't answer), `taken` and `openBy` (see below). A radio on the network is one a source names (an RTL-SDR's `rtl_tcp` server, a SpyServer), `by: "address"`. `drivers`: each driver's `available`, `detail` (its library and version, or why it isn't there) and `searched` (its radios were looked for: a USRP's and SoapySDR's wait for `findRadios`), SoapySDR's with its `modules`, `searchPaths` and SoapyRemote `servers`; `null` in the browser build. **`taken`** `{ at, why }`: the last time this recorder tried to open the radio, another program had it (`at`, Unix seconds; `why`, the driver's words). It is a past observation, said with its age, and may no longer hold: don't refuse the radio for it. It's cleared when an open succeeds, when the radio is tried again, and when it's no longer found. Only drivers that can tell "in use" from other failures set it (RTL-SDR, Airspy, HydraSDR, HackRF, SpyServer; bladeRF from libbladeRF's "no device" just after listing it); listing never opens a radio. **`openBy`**: the `id` of the source of this recorder's that has it open now (recording, a survey, a roll-off measurement), there for as long as it does |
| `dir` | Answers `listDir` | a folder: `path`, `parent`, `dirs`, `files` (.json), `home`, `sep`, `error` |
| `trConfig` | Answers `readTrConfig` | a Trunk Recorder config.json's `text`, the `files` it names, or `error` |
| `survey` | The survey's progress | `stage` (`idle` / `scanning` / `monitoring` / `done`), candidates, the channel monitored, the suggested system |
| `licenseResult` | Answers `licenseQuery`, to its sender | `id`, `results[]` of `{ freqHz, historical, licenses[] }` (each license: `callSign`, `licensee`, `serviceCode`, `serviceDesc`, `freqHz`, `emission`, `distanceM`, `bearingDeg`, `bearingCardinal`, `city`, `state`, `status`, `locationKind`; `historical`: none active, so lapsed ones), or `error` |
| `radioReference` | RadioReference as the recorder has it, on connecting and as it changes. Control only | `account?` (`username`, `premiumUntil`; absent: signed out; never the login), `appKey` (this build has RadioReference's app key), `updates` by the system's `id`: `{ sid, subcats?, at, succeededAt, merged: { added, updated, kept, removed }, sitesNamed, error? }`: `at`, when it was last tried; `succeededAt`, when it was last taken (0: never), and `merged` and `sitesNamed` what that did; `error`: why the last try failed |
| `radioReferenceFound` | Answers `radioReferenceFind`, to its sender | `id`, `systems[]` of `{ sid, name, city, updated }`, or `error` |
| `radioReferenceSystem` | Answers `radioReferenceSystem`, to its sender | `id`, `system` (`{ sid, name, city, rrType, kind, nxdnType, sysIds[], sites[], talkgroups[] }`; a site `{ rfss, site, nac, name, lat, lon, freqs[] of { hz, lcn, control, colorCode }, rebanded, splinter }`), or `error` |
| `radioReferencePreview` | Answers `radioReferencePreview`, to its sender | `id`, `preview` (`{ sid, name, city, merged: { added, updated, kept, removed }, changes[], talkgroups[], sites[] }`; a change `{ change, was?, theirs? }`: `change` is `added`, `updated`, `kept` or `removed`, `was` the talkgroup now, `theirs` with RadioReference's names; `talkgroups`: the whole list as it would be, each with its `origin`; `sites`: those it would name, `{ site, was, name }`: the site's `id`, what it's called now and would be), or `error` |
| `radioReferenceDone` | Answers `radioReferenceSignIn`, `radioReferenceSignOut`, `radioReferenceUpdate` and `radioReferenceChannels`, to its sender | `id`, `error` (null: done) |
| `surveySpectrum` | While surveying | like `spectrum` |
| `tune` | A radio's gain being tuned, each time it moves; on connecting, the last (control access); answers `tuneGain` with `check` | `phase` (`planned` / `running` / `done` / `stopped` / `failed`), `source` (its `id`), `radio`, `plan` (its steps, in words), `scored`, `watched`, `start`, `tried[]` (each `candidate`, `against`, `cmp` `{ diff, se, snr? { diff, se } }` (`snr`: the control channel SNR's, dB, the tie-break where decoding is already full) or `why` it was refused, `kept`, `systems[]` figures, `clipPct`), `now`, `estimateS`, `elapsedS`, `best`, `applied`, `outdated` (the radio was changed in Setup since it was done), `error`. A gain setting is `[knob, value][]`: `lna`, `mixer`, `vga`, `amp`, `step` (an Airspy table's), `gain` (dB) |
| `sourceProfile` | Answers `profileSource` | `source`, then `error`, or `centerHz`, `rateHz`, `spectrum` / `floor` (1024 points, dB, −rate/2 … +rate/2), `rows` (a waterfall), `referenceDb`, `lowHz` / `highHz` (how far in the floor is 3 dB down), `lowDropDb` / `highDropDb`, `suggestedGuardHz` |
| `pluginRuntime` | A plugin's totals changed (control access) | `id`, `runtime` (state, counts, recent log, each line with the `copy` that said it; `metrics` — queue, upload time, endpoints — when the plugin reports them; restarts, events dropped, uptime; results per minute for the last hour; all of its copies together). `runtime.copies` is each copy's own: `copy` (its number), `state`, `message`, `ok`, `skipped`, `declined`, `failed`, `unreported`, `lastFailure`, `metrics`, `needs` (what it needs set: `key`, `title`, `perSystem`, and the ids of the `systems` it's needed for; none: the copy's own. Unless `perSystem`, it isn't started without) and `live` (it takes changed settings of its own as it runs; otherwise it restarts). Every copy in the config has one, on or off |
| `interfaces` | On connecting (control access);  after interface changes; answers `interfaces` | `interfaces` (`InterfaceInfo[]`: each one's port, access, whether it's served and why not, `apiFit`: `fits`, `needsUpdate` or `needsNewer`, and `apiWhy`, why it doesn't fit, in words), `api`, `apiOldest` (the oldest interface API it takes) |
| `store` | Answers `store` | `kind` (`plugin`: the plugin registry; `interface`: the interface store), `source`, `fetched`, `problem`, `listings` (a plugin store also says this computer's `target`) |
| `installProgress` | As an install goes (control access) | `kind`, `key` (what was asked for), `id`, `stage` (`finding` … `done` / `failed`), `message` |
| `update` | As an update of the recorder itself goes (control access), after `installUpdate`; on connecting too, the stage it's at, or how the last try failed | `stage`: `finding`, `downloading`, `checking`, `trying` (the new version is run once beside this one, writing nothing), `ready` (`findings` has something to know first: it waits for a second `installUpdate`), `stopping`, `copying` (the call store, when its format changes), `installing`, `restarting`, or `failed`: `message` says why, and the version before is running. `version`: what it's updating to, once found. Recording goes on until `stopping` |
| `iqCaptures` | Answers `iqCaptures`, `iqCaptureStart`, `iqCaptureCancel`, `iqCaptureSend`, `iqCaptureWithdraw` and `iqCaptureDelete` (control access) | `id`, `active` (the capture of every radio being made: `name`, `seconds`, `elapsedS`), `waiting` (captures asked for that wait on the air: `key`, `text`, `seconds?`, `elapsedS`), `captures` (the captures on disk in `root`, newest first), `root`, `recording` (the radios are running), `presets` (the capture rules shipped), `canSend` (there's a corpus service to send captures to), `perSecond` (what a capture takes on disk, bytes a second: `channel`, one channel's, about; `radios`, each radio's whole band by `source`), `error` (why the last request or capture failed) |
| `iqCaptureReview` | Answers `iqCaptureReview` | `id`, `name`, `metadata`, `diagnostics`, `waterfalls`: what capture `name` would publish; `error` |
| `iqRuleChecked` | Answers `iqRuleCheck` | `id`, `error`: why the rule can't run, if so |
| `dataSummary` | Answers `dataSummary` | `id`, `systems[]`: what the store keeps of each system it has (the config's, and those removed from it whose data stayed): `id`, `shortName`, `inConfig`, and counts of `calls`, `talkgroups`, `unitNames`, `talkerAliases`, `radios`, `heardTalkgroups`, `historySeries`; `error` when it couldn't say |
| `dataDeleted` | Answers `deleteData` | `id`, `deleted`: how much went (the same counts); `error`: not all of it did |
| `dataCompacted` | Answers `compactData` | `id`, `beforeBytes`, `afterBytes`: the store's size (SQLite: its files; PostgreSQL: its tables and indexes); `error`: it couldn't |
| `error` | A command failed | `message`, for the user; `save: true` when it is of a change that couldn't be saved (the config, a talkgroup edit) |
| `notice` | A command worked and has something to say | `message` |

## Commands to the recorder

Send JSON text. Exact fields are in `ToRecorder` in protocol.ts. A command that can't be read
(unknown `type`, a field missing or of the wrong kind) is answered with an `error` saying what was
wrong; one a listen-only connection may not send, or the browser build can't do, with an `error`
too.

| `type` | Fields | Does |
|---|---|---|
| `start` | — | Start recording with the saved config. `state` follows; `error` if it can't. |
| `stop` | — | Stop recording. Calls in progress are saved. |
| `listen` | `on`, `filters` (optional, `[]`: [which calls](#which-calls)), `voice` (optional, false), `audio` (optional, true), `codec` (optional: `"opus"`, [when the recorder has `audioOpus`](#opus-to-save-bandwidth)) | Live audio on this connection: the calls any of `filters` matches, every call when there are none. `voice: true` adds digital calls' [vocoder frames](#vocoder-frames); `audio: false` leaves out the audio. `on: false` stops it. |
| `setConfig` | `config`, `version` | Replace the whole config, edited from `version` (the last `config` message's): saved, and sent to everyone as `config`. Refused if the config has changed since (another browser saved). Always answered with `configSaved`. Takes effect at the next `start` (plugin settings at once). |
| `setTalkgroups` | `system` (short name), `talkgroups`: rows as the `talkgroups` message has them; `from` (optional): where they came from, an origin without `at` (`{ kind: "file", name: "dc.csv" }`) | Replace all of a system's talkgroups (`[]` removes them; a number twice: the later row, in the first's place). A row whose names were already there keeps its origin; the others get `from`, at the recorder's time (no `from`: each keeps the `origin` it's sent with). Everyone gets them as `talkgroups`; a recording takes them at once. CSV is only for files: read a talkgroup file yourself and send its rows. |
| `setUnitNames` | `system`, `unitNames`: rows as the `unitNames` message has them; `from` (optional) | Replace all of a system's own names for its radios, as `setTalkgroups` (a unit twice: the later row, in the first's place). Everyone gets them as `unitNames`; a recording names its calls' talkers by them at once. |
| `setUnitName` | `system`, `unit` (number), `name` | Name one radio: its own row (before the patterns; it wins wherever it is) (`""` takes its own row out, so a pattern may name it). Its origin is `edited`. Everyone gets it as `unitNameEdited`; a recording takes it at once. |
| `setTalkgroup` | `system`, `talkgroup`, `edit`: any of `alphaTag`, `description`, `tag`, `category` (text), `ignore` (true/false) | Change one talkgroup's row: only the cells given (a row added when there's none and something is set). An edit that changes its names makes `edited` its origin. Everyone gets it as `talkgroupEdited`; a recording takes it at once. For an Ignore button or a name edit, rather than sending them all. |
| `channelFile` | `index`, `path` | Link conventional system `index`'s channels to a CSV, reload it (same path), or unlink (`""`). |
| `listRadios` | — | List the radios plugged in (→ `radios`): quick, without the USRP and SoapySDR searches or asking radios on the network. |
| `findRadios` | — | List them with the USRP and SoapySDR searches too, and ask the radios on the network the sources name (→ `radios`; takes a few seconds). |
| `listDir` | `path` (`""` = home) | List a folder on the recorder's computer (→ `dir`). |
| `readTrConfig` | `path` | Read a Trunk Recorder config.json and its files, to import (→ `trConfig`). |
| `surveyStart` | `source`, `radio` (optional: a spare radio no source uses, to survey beside the recording), `bands` (ids from `hello.surveyBands`), `ranges` (optional: ranges of one's own, `[{ loHz, hiHz }]`, Hz; neither: the bands on by default), `findGain`, `lookFor` (optional: just its sites' frequencies, `freqsHz`, `sites[]`, `type?`, `listenS?`, `untilFound?`, the sites judged; `untilFound`: once a control channel is heard on one of the frequencies, those scanned with it aren't listened to for all of `listenS`), `repeat` (optional: go on scanning until `surveyStop`, for signals that come and go; they go on `found`, and `progress.pass` counts the passes; not with `lookFor`) | Scan for systems with radio `source` (or `radio`), or look for one (not while recording, unless on a spare `radio`). |
| `surveyListen` | `freqHz` | Monitor this signal. |
| `surveyRescan` / `surveyStop` | — | Scan again / end the survey. What it found stays on the list (`found`). |
| `foundIgnore` | `freqHz`, `ignore` | Dismiss the found signal on this frequency, or (`false`) take that back. It stays dismissed however often it's heard. Everyone gets `found`. |
| `tuneGain` | `source`, and optionally `systems[]`, `protect`, `sliceS`, `settleS`, `rounds`, `maxSteps`, `margin`, `mode`, `try` (a gain setting), `apply`, `check` | While recording: tune the gain of the source numbered `source` (its `id`) by what its systems decode, following the plan for its kind (→ `tune` as it goes). Each candidate goes on the radio as a trial, never saved; at the end it goes back, or `apply` saves the best. `check`: only the plan (→ `tune`, phase `planned`), nothing changed. One at a time; stopping recording, or editing that radio, stops it. See [`trunk-pro tune`](../command-line.md#tune). |
| `tuneStop` | — | Stop tuning: the radio goes back as it was. |
| `setSystemEnabled` | `system` (a system's `id`, trunked or conventional), `enabled` | Turn a system's switch (`enabled`) on or off, as Setup's **Record** does: saved. While recording it acts at once: off, its calls end and are saved and its channels close while the other systems record on (its radios stay open: `releaseRadio` lets one go); on, its sites hunt as at Start. A system that was off at Start waits for the next one (the restart banner says so). |
| `shareNow` | `system` (a system's `id`) | Its share with the directory failed (`status.systems[].share.state` is `error`): try it again now, not at its `retryS`. One that isn't failing isn't sent sooner. |
| `releaseRadio` / `resumeRadio` | `source` | While recording: close the radio of the source numbered `source` (its `id`, as `status.sources[].id`) so it can be swapped or looked at, the other sources recording on, or open it again at the centre and gain it had. To the engine a released radio is one gone quiet, as an unplugged one is. Not saved: Stop or the next Start takes it back. Radios only, not capture files or streams. `status.sources[].released` says which are. |
| `licenseQuery` | `id`, `lat`, `lon`, `radiusM`, `signals[]` of `{ freqHz, widthHz? }` | Who is licensed on these frequencies within `radiusM` (at most 150 km) of the location (→ `licenseResult`). The recorder sends the frequencies and the location to trunkrecorder.pro (`server.trpApi`); only when the user asks. |
| `callSignQuery` | `id`, `callSigns[]` | Who holds these call signs (heard on the air), from trunkrecorder.pro, no location (→ `callSignResult`: `id`, `results[]` of `{ callSign, licensee, serviceCode, serviceDesc, status, city, state }` for each active one, or `error`). |
| `radioReferenceSignIn` | `id`, `username`, `password`, `appKey?` | Sign in to RadioReference with the user's own premium login (and an app key, for a build without one): checked with RadioReference, then kept by the recorder (`radioreference-login.json`, its user's alone), never sent back (→ `radioReferenceDone`). |
| `radioReferenceSignOut` | `id` | Forget the RadioReference login (→ `radioReferenceDone`). |
| `radioReferenceFind` | `id`, `sysId` | The RadioReference trunked systems with this System ID, asked of RadioReference (→ `radioReferenceFound`). |
| `radioReferenceUpdate` | `id`, `system`, `sid` | Link trunked system `system` (its `id`; any kind) to RadioReference system `sid` and take its talkgroups (merged: rows typed in or loaded keep their names) and its sites' names now (→ `radioReferenceDone`). |
| `radioReferencePreview` | `id`, `system`, `sid` | What `radioReferenceUpdate` would do, with nothing linked or saved (→ `radioReferencePreview`). To take all of it, send `radioReferenceUpdate`: within 10 minutes it takes what the preview showed. To take only some rows, send `setTalkgroups` the list you want, without `from`, so each row keeps its `origin`. |
| `radioReferenceSystem` | `id`, `sid` | RadioReference trunked system `sid` as it has it, to add it or to pick sites from: its kind, System IDs, sites and talkgroups (→ `radioReferenceSystem`). |
| `radioReferenceChannels` | `id`, `system`, `subcats[]` | Link conventional system `system` (its `id`) to these RadioReference subcategories and add their channels now; those it has stay (→ `radioReferenceDone`). |
| `profileSource` | `source`, `centerHz` | Look at radio `source`'s band for a couple of seconds, tuned to `centerHz` (a capture keeps its own), and measure how it rolls off at the edges (→ `sourceProfile`; not while recording). |
| `plugins` | — | List plugins again (→ `plugins`). |
| `addPlugin` | `path` | Add a plugin executable of your own. |
| `removePlugin` | `id` | Remove a plugin. |
| `interfaces` | — | List the interfaces again (→ `interfaces`). |
| `store` | `kind` (`plugin` or `interface`), `refresh?` | A store's list (→ `store`). |
| `install` | `kind`, then `id`, or `repository` and `tag?` | Install or update a plugin or an interface from its store or a GitHub release (→ `installProgress` as it goes). A new interface is served at once on the next free port. |
| `addInterface` | `path` | Serve a folder on the recorder's computer as an interface. |
| `removeInterface` | `id` | Stop serving it and forget it; an installed copy is deleted. |
| `subscribe` | `topics` | What this connection watches (replaces the last): `spectrum:<source>`, `log`, `log:<shortName>`, `rf:<source>`, `decode:<shortName>`, `platform`, `unit` (→ `subscribed`). |
| `statsQuery` | `id`, `series` (names, or prefixes ending in `*`), `range` (`10m` / `1h` / `6h` / `24h` / `7d` / `30d` / `90d` / `1y`) or `from` / `to` (Unix s), `points?` | The history of series, averaged down to about `points` steps (→ `statsResult`). Up to a day (a week without a store) is answered from memory by the minute; further back (`7d` with a store, `30d`, `90d`, `1y`, or an older `from`) is the store's hours, needs `history` in `hello.capabilities`, and its steps are whole hours or days, as far back as `storage.statsDays` keeps. |
| `radioQuery` | `id`, `what`, `system?`, `key?`, `hours?`, `limit?` | The radio registry: `summary`, `talkgroups`, `units`, `tg` (`key`: the talkgroup), `sites` (`key`: the talkgroup; where it is heard, by site: `sites`, as `GET /api/v1/talkgroups/{system}/{talkgroup}/sites`; null if never heard), `unit` (`key`: the radio), `freqs`, `lengths`, `tones` (→ `radioResult`). `hours` (default 24) is how far back a row must have been heard; `limit` (default 500) is the most rows returned, up to the registry's cap (`summary` answers it as `caps`: `storage.registryRadios`, 20,000 by default; null for none, with `days`, `storage.registryDays`), so a `limit` of `caps.radios` is every radio heard. |
| `pluginAction` | `id`, `plugin`, `action`, `value` | Press one of a plugin's buttons (its settings schema's `x-actions`) on `value`, the settings object it's on as edited (→ `pluginActionResult`, once the plugin answers). Control access; plugins run only while recording. |
| `callsQuery` | `id`, `system?` (short name), `talkgroup?`, `unit?` (a radio), `from?` / `to?` (start time, Unix ms: `from` inclusive, `to` exclusive), `cursor?` (the previous page's `next`), `limit?` (1 to 500, default 100), `path?` (the call filed at this path alone: a tones row's `callPath`, an alert's `path`) | Recorded calls, newest first (→ `callsResult`). Talkgroup and radio numbers are a system's own: asked without `system`, each configured system's calls are searched. The desktop app answers from its call store with the latest calls included; the browser build from its own list. Listen-only connections may send it. |
| `unlockKeys` | `source`, `password` | Open a key container that has no password file; the password is kept in memory only. `keys` follows. |
| `lockKeys` | `source` | Forget a container's keys: its systems stop decrypting at once. |
| `createToken` | `id`, `name` (1–64 characters, not taken), `access` (`"listen"` or `"control"`) | Add a user with an access token for [signing in](#signing-in), saved in `server.auth.users` (control access, signing in on or off). Answered with `tokenCreated`, its secret in it. |
| `iqCaptures` | `id` | The radios' captures on disk (→ `iqCaptures`). Control access. |
| `iqCaptureStart` | `id`, `seconds`, `note?`, `what?`, `problem?` | Record `what` (every radio by default; `{ kind: "radios" }`, `{ kind: "control", site }` or `{ kind: "call", system, talkgroup? }`) to files, nothing sent anywhere: for `seconds` (every radio: 5 to 300; a control channel: 5 to 60; the next call: as long as it is), showing a problem (`problem`) or everything working (→ `iqCaptures`). |
| `iqCaptureCancel` | `id`, `key` | Give up capture `key`, asked for and still waiting or running (→ `iqCaptures`). |
| `iqCaptureReview` | `id`, `name` | What capture `name` would publish (→ `iqCaptureReview`). |
| `iqCaptureSend` | `id`, `name` | Send capture `name`, reviewed, to the public corpus (→ `iqCaptures`). |
| `iqCaptureWithdraw` | `id`, `name` | Withdraw capture `name` from the corpus (→ `iqCaptures`). |
| `iqRuleCheck` | `id`, `rule` | Whether capture rule `rule` could run (→ `iqRuleChecked`). |
| `iqCaptureDelete` | `id`, `name` | Delete capture `name` (→ `iqCaptures`). |
| `dataSummary` | `id` | What the store keeps of each system (→ `dataSummary`). A table's CSV is `GET /api/v1/export/{table}`. |
| `deleteData` | `id`, `kinds` (of `calls`, `talkgroups`, `unitNames`, `talkerAliases`, `registry`, `dashboardHistory`), `system?` (its id; none: every system's) | Delete these kinds of data from the store and from what the recorder holds; recordings stay on disk (→ `dataDeleted`). |
| `compactData` | `id` | Give the space deleted data left in the store back to the disk (SQLite: VACUUM; PostgreSQL: VACUUM FULL); writes wait meanwhile (→ `dataCompacted`). |
| `installUpdate` | — | Install the latest release of the recorder itself, and start again on it: recording stops, the calls in progress are saved, and it records again once it's back (→ `update` as it goes, then the connection closes with `4005`). Control access; for a recorder with the `update` capability, else answered with an `error` saying why. There's no version or address to give: it installs the latest release of the project it was made by, or nothing. At stage `ready`, send it again to go on. |
| `quit` | — | Stop recording and exit the recorder. |

A listening-only interface needs nothing but `listen` (and `subscribe` and the queries). `start` and `stop` need `"access": "control"`.

## Compressed messages (`?deflate=1`)

For a phone or a link to another computer: most of what a busy recorder sends isn't audio but
its repeated `status`, `stats` and `host`, and a greeting of a megabyte or more. Connect to
`/api/ws?deflate=1` (beside a `token=`: `?token=…&deflate=1`) and text messages over 1 KB, the
greeting's included, arrive as **binary** messages: one byte, `4`, then the JSON as raw deflate
(RFC 1951). Each message is compressed by itself. Shorter messages stay text, and without the
option everything is text. A recorder that has it says `deflateText` in `hello.capabilities`; an
older one ignores the option, so ask any recorder and take both.

A binary message's first byte says what it is: `2` and `3` are [live audio](#live-audio), `4`
compressed text. Inflating is asynchronous in a browser (`DecompressionStream("deflate-raw")`),
so keep the messages in the order they came, and the close after the last of them (a reply may be
behind one still inflating), as client.js's `Inbox` does. `Connection` does that for you:

```js
import { Connection, socketUrl } from "/api/client.js";
const conn = new Connection(socketUrl(host, { secure: true }), {
  message: (m) => apply(m),
  binary: (buf) => audio.handle(buf),
});
```

By hand, with your own socket:

```js
import { Inbox, closedWhy } from "/api/client.js";
const inbox = new Inbox((text) => apply(JSON.parse(text)), (buf) => audio.handle(buf));
ws.binaryType = "arraybuffer";
ws.onmessage = (ev) => inbox.handle(ev.data);
ws.onclose = (ev) => inbox.drain(() => closed(closedWhy(ev.code)));
```

`socketUrl(host, { secure, token, deflate })` is the address, asking for it when the recorder isn't on the same
computer (`deflateWanted`), as `TrunkClient` and the built-in interface do; `new TrunkClient({ deflate: false })` doesn't.

## Live audio

After `{"type": "listen", "on": true}`,
the recorder sends each call's audio as it's decoded, as **binary** WebSocket
messages:

| Bytes | Type | |
|---|---|---|
| 0 | u8 | version: `2` |
| 1–2 | u16 LE | `system`: the system's number this run (as in `CallView.system`; `status.systems[].index`) — `status.systemNames` has its short name, `status.systemIds` its `id` |
| 3–6 | u32 LE | call id (`CallView.id`) |
| 7–10 | u32 LE | talkgroup |
| 11– | i16 LE … | samples: mono, 8000 per second |

```js
function decode(buf) {
  const v = new DataView(buf);
  if (v.getUint8(0) !== 2) return null;
  const samples = new Float32Array((buf.byteLength - 11) >> 1);
  for (let i = 0; i < samples.length; i++) samples[i] = v.getInt16(11 + 2 * i, true) / 32768;
  return { system: v.getUint16(1, true), callId: v.getUint32(3, true), talkgroup: v.getUint32(7, true), samples };
}
```

### Opus, to save bandwidth

PCM is 128 kbit/s a call, more than a cellular link wants for several talkgroups. A recorder
whose `hello.capabilities` has `audioOpus` sends it as Opus (about a tenth of the bytes) to a
connection that sends `"codec": "opus"` in `listen`:

```json
{"type": "listen", "on": true,
 "filters": [{"system": 3, "talkgroup": 101}, {"system": 3, "talkgroup": 205}], "codec": "opus"}
```

It's a second kind of binary message, `3`, in place of the `2` for the same chunk:

| Bytes | Type | |
|---|---|---|
| 0 | u8 | version: `3` |
| 1–10 | | `system`, call id, talkgroup: as above |
| 11–12 | u16 LE | `n`: the packets that follow |
| 13– | `n` × (u16 LE `length`, then `length` bytes) | Opus packets: each 20 ms of the call, 8 kHz mono, one Opus frame (RFC 6716), nothing else around it (no Ogg) |

Decode each call with a decoder of its own (its first packets may be a little rough when you join it
mid-call), and play the samples as you would the PCM's. In a browser that's WebCodecs'
`AudioDecoder` (`{ codec: "opus", sampleRate: 8000, numberOfChannels: 1 }`, which a browser has only on
`https:` or `localhost`; ask `AudioDecoder.isConfigSupported` first); client.js's `AudioReceiver` does it,
and `listen()` asks for Opus when the recorder offers it and the browser can decode it (client.js's
`Connection` does that for any `listen` sent on it).

Ask only when both are so; otherwise ask for nothing (or `"codec": "pcm"`), and PCM is sent. A `codec` the recorder
doesn't know is PCM too, not an error, and so is a call the recorder doesn't encode (it
encodes at most 64 at a time, only while a connection wants Opus): a connection that asked for
Opus can be sent type `2` frames for any call, among the `3`s, so handle both for every call,
in the order they arrive.

### Which calls

`filters` is a list of `{ "system", "talkgroup" }`: a call is heard when any of them matches it. `system` is
a system's `id` (the config's, any of its sites; the same across renames); either may be left out (or `null`) for any.
No filters, `[]` or left out: every call. With DCFD's `id` 3 and WMATA's 5, `[{"system": 3, "talkgroup": 101}, {"system": 5}]`
is DCFD's talkgroup 101 and all of WMATA. A short name in `system` is an `error`, and the `listen` isn't taken. A new
`listen` replaces the last.

Audio arrives in bursts (digital voice is decoded a fraction of a second at a
time), and calls on different talkgroups can interleave. To play it, queue
each chunk right after the previous one on an `AudioContext`, a little ahead
of `currentTime`. After a gap, start again a little ahead. To follow one call
at a time, keep playing the `callId` you started with until it goes quiet.
client.js's `LivePlayer` does all this; `examples/scanner.html` shows the
simplest version by hand.

Browsers only start audio after a click or key press: create or `resume()`
the `AudioContext` in a click handler. Listening is per connection and off
after a reconnect, so send `listen` again after `hello`.

### Vocoder frames

With `"voice": true` in `listen`, digital calls (P25, DMR, NXDN, ProVoice)
also come as the vocoder frames their audio was made from, in a `voice`
message just before each audio chunk: `chunk` is the `voice` plugin topic's
chunk, as plugins get it. Add `"audio": false` for the frames alone. Analog
calls have none.

```json
{"type":"voice","chunk":{"call_id":42,"system":0,"system_id":3,"short_name":"dcfd","talkgroup":101,"unit":1234,"unit_name":"E1","decrypted":false,
 "frames":[{"codec":"imbe","bits":"a1b2c3d4e5f60718293a4b","e0":0,"errs":2,"erased":false,"kind":"voice","lost":0}]}}
```

Each frame (`VoiceFrame`, a line of the `voice.frames` signal tap's sidecar too) is 20 ms
(ACELP 30 ms): `codec` (`imbe`: P25 Phase 1, ProVoice, 88 bits; `ambe`: AMBE+2 half rate,
P25 Phase 2, DMR, NXDN, 49 bits; `acelp`: TETRA, 137 bits), its information `bits` after FEC as hex
(MSB first, the last byte zero-padded), the bit errors corrected (`errs`,
and IMBE's `e0`), `erased` when it was lost, what the vocoder made of it
(`kind`: `voice`, `repeat`, `muted`, `erasure`, `tone`), an AMBE+2 frame's
`tone`, and `lost`: how many frames sent just before it never arrived
(a fade), so are in neither the audio nor the frames. 0 is none known to be
missing; left out, it isn't known ([how it's worked out](../developer/plugins/events.md#voice)). The talker is on each chunk, so a change of talker shows as the
next chunk's `unit`.

## Recorded calls

The call store is a database of every recorded call, kept beside the config (`trunk-pro.sqlite`). `callsQuery` searches it by system, talkgroup, radio and time, as far back as it keeps calls (`storage.retentionDays`); `history`, `GET /api/v1/calls` and plugins' `calls.query` are the same query. Every answer includes the latest calls, the store's not-yet-committed ones too. `hello.capabilities` has `calls` while the store is open; when it's off, the same messages answer from the recent calls alone (`callsResult.error` says so).

Each recorded call's files are under the recordings folder at
`CallEntry.path`:

- `/calls/<path>.wav`: the audio, 8 kHz mono
- `/calls/<path>.json`: the same `CallRecord` that came in `concluded`
- `/calls/<path>.m4a`: when an .m4a was kept (`recording.archiveM4a`). The server falls back
  between the `.wav` and the `.m4a` for whichever exists

URL-encode each segment of the path:
`path.split("/").map(encodeURIComponent).join("/")`. An `<audio>` element can
play the `.wav` directly. Range requests are answered (206), so an `<audio>` element can seek; any other file under the recordings folder (or the RAM spool) is served too. The files can be deleted once the plugins are done
with them (`recording.archiveWav` and `archiveM4a` off), so older calls in the history
may have no files.

`CallRecord` is Trunk Recorder's call JSON, so tools written for Trunk
Recorder's files read it too. The fields you'll want most: `talkgroup`,
`talkgroup_tag`, `short_name`, `start_time` (Unix s), `call_length` (s),
`freq`, `emergency`, `encrypted`, `srcList` (the radios that talked, with
names in `tag`), and the reception fields `signal` / `noise` / `snr` (dB).
Beyond Trunk Recorder's: `transmission_id` (the same on every copy of one
transmission saved, [above](#concepts)), `end_reason` (why it ended: `terminator`, `squelch`,
`nextTransmission`, `timeout`, `tooLong`, `reassigned`, `moved`, `released`, `stopped` or `decoderFailed`), `site`, `system_id` and `site_id`
(its system's and site's ids, the same across renames and runs), `sites` (every
site it was recorded on, `{ id, name }` each, `site` first), `system_type` and
`voice_mode`, `vocoder`, `clean_voice_pct`, `lost_frames` (voice frames that never arrived; absent: not known), `nac` (hex), `color_code` / `ran`,
`talkgroup_ota` (a conventional call's talkgroup as the air named it),
`decrypted` with `algid` / `key_id`, `clock_off`, and the call's in-band
`tones`, the `tone_patterns` they make up (each with `text` in words) and the
system's `signals` it carried. docs/guides/recordings.md lists every field.

### The call store over HTTP

The same store answers plain HTTP `GET`s, for a plugin or an interface on
another machine that has no WebSocket to keep. Every door that serves the API
serves these (the built-in interface and each interface's port), to a
connection with listen or control access, as `callsQuery` is; a door that is
off answers 404. All answers are JSON. When the call store could not be
opened, `GET /api/v1/storage` answers 503 `{"error": "the call store is off"}`; the calls routes answer from the recent calls alone (below). (Plugins ask
over their own channel instead: `calls.query`, in the plugin SDK.)

| Route | Answers |
|---|---|
| `GET /api/v1/calls` | `{ entries, next?, error? }`, the page `callsResult` has: `CallEntry`s, newest first. With the call store off it answers 200 with the recent calls and an `error`, "the call store is off: only the recent calls". Parameters, all optional: `system` (short name; its sites' old names too), `talkgroup`, `unit` (a radio), `from` (start time, Unix ms, inclusive), `to` (exclusive), `cursor` (pass the last answer's `next` for the next page), `limit` (1 to 500, default 100), `path` (one call, as `/api/v1/calls/<path>`). A parameter given empty counts as not given; a bad number answers 400 `{"error": "<name> must be a number"}`. |
| `GET /api/v1/calls/<path>` | One `CallEntry`: `{ path, record, audio, json, products? }`, for the `path` its entry has (slashes stay slashes; the same query as `callsQuery`'s `path`); 404 `{"error": "no such call"}` when there is none. With the call store off it answers a recent call if it has it, else 404. |
| `GET /api/v1/storage` | `{ backend, path, schemaVersion, calls, oldestMs, newestMs, retentionDays, commitSeconds }`: which backend (`sqlite`, `postgres`) and, to a caller with control access (`path` is left out for the rest), where the store is (a PostgreSQL database without its password), how many calls it holds and the start times of the oldest and newest committed (`null` when empty), and the settings `storage.retentionDays` and `storage.commitSeconds` it opened with (a change to either waits for the next start of Trunk Recorder Pro). |
| `GET /api/v1/problems` | `{ problems }`: what's wrong now, the list the dashboard shows ([Problems](#problems)): the recording's sources, sites and systems (none while it isn't recording), then the computer's, the call store's and the plugins'. A caller with listen access isn't told the plugins', nor `updateFailing`. For a status board or an alert that goes by the recorder's judgement, not lines of its own. A plugin has the same list on its `status` topic, with no token. |
| `GET /api/v1/talkgroups/{system}/{talkgroup}/sites` | `{ system, talkgroup, hours, sites }`: where the talkgroup is heard on system `system` (its short name), the most active first: `[{ site, siteId, calls, secs, share, last, affiliated, top }]` (`site` its name now, `siteId` its id, which a rename keeps). `calls` and `secs` are the site's grants of it in the last `hours` (1 to 168, default 24; past 24, counted by day, so up to a day more at the far end), whether or not recorded and whichever site's copy was kept, so over its sites they can exceed the talkgroup's calls; `share` is its percentage of the sites' airtime together; `last` when it was last heard there (Unix s, ever); `affiliated` the radios affiliated with it at that site now; `top` the most active. `sites` is empty for a system of one site; 404 for a talkgroup never heard on that system, 400 for a bad number. The same as `radioQuery` `sites`. |
| `GET /api/v1/export/{table}` | A table as a CSV file (Setup → Data's Export), control access only: `calls`, `transmissions`, `talkgroups`, `unit-names`, `talker-aliases`, `radios`, `heard-talkgroups` or `dashboard-history`; `?system=<id>` (the config's system `id`) for one system's. Times are local; it's named `<system or all>-<table>-<date>-<time>.csv`. `dataSummary` says what each system has, `deleteData` deletes it. |

The routes are described in
[calls.openapi.yaml](calls.openapi.yaml) (OpenAPI 3.0).

## Recipes

Each recipe shows the raw protocol, then the client.js equivalent.

**Show what's on the air.** Redraw from each `status`: `m.calls` is the
complete list each time. A call with `state: "recording"` is being recorded.
With client.js: `rec.calls`, on `change`.

**How long a call has been going.** `status.nowS - call.startS` (both engine
seconds). With client.js: `rec.status.nowS - c.startS`.

**A call log.** Start from the `history` message and put each `concluded.entry` at
the front. It's the same shape either way. With client.js: `rec.history`.

**Listen to one talkgroup.** Send `{"type": "listen", "on": true, "filters":
[{"talkgroup": 1234}]}`. Add `system` (its `id`) when talkgroup numbers repeat across
systems. With client.js: `rec.listen({ talkgroup: 1234 })`. For several,
[more filters](#which-calls): `rec.listen({ filters: [{ system: 3, talkgroup: 101 }, { system: 3, talkgroup: 205 }] })`.

**Play new recordings one after another** (no live audio needed): on each
`concluded`, queue `/calls/<path>.wav`, and play the queue with one `<audio>`
element. `examples/talkgroup.html` does this.

**Change a setting.** Take the latest `config` message, change it, and send
the **whole** object back with `setConfig`, with that message's `version`.
Then wait for the `config` message that everyone gets, and the `configSaved`
that answers you: if its `error` is set the edit wasn't taken (the config
changed elsewhere meanwhile: take the new one and make the change again).
Never build a config from scratch: fields you leave out are reset to defaults.

```js
const next = structuredClone(config);
next.recording.minCallS = 2;
send({ type: "setConfig", config: next, version });
// client.js:
rec.setConfig((c) => { c.recording.minCallS = 2; });
```

**Start and stop.** Send `start` / `stop` and draw from `state`. Don't assume
the command worked: `error` says why it didn't.

**A talkgroup's name.** In a call: `alphaTag` (live) or `talkgroup_tag`
(recorded). Otherwise, each system's talkgroup file comes in a
`talkgroups` message (Trunk Recorder's CSV format); change one with
`setTalkgroups`. With
client.js: `rec.talkgroups(shortName).get(1234)?.alphaTag`.

**A radio's name.** In a recorded call: `srcList[].tag`. Live: the user's
names come in a `unitNames` message for each system (then
`unitNameEdited`): rows of `unit` and `name`; a unit between slashes is a
regular expression whose groups (`$1` or `\1`) may appear in the name
(`/^1(\d{3})$/`, `Engine $1`); the first matching row wins. The aliases heard on the air are in
the `units` message for the system (Trunk Recorder's unitTagsOTA CSV:
`unit,alias,source,time,wacn,sys,tg`, the newest line per unit wins), then
in the `unitAlias` messages. `unitNames.mode` says which to use:
`"user"` (the default) the user's name first, then the alias; `"ota"` the
alias first; `"user_only"`; `"none"`.
With client.js: `rec.unitName(shortName, unit)`.

## Having an LLM build an interface

[`llms.txt`](llms.txt) (served at `/api/llms.txt`) is written for an LLM. It
covers what to build, how to deliver it, client.js, the data, the messages,
the rules that trip people up, and a template. Give it that, plus
`protocol.ts` for exact field names, and describe what you want:

> Read llms.txt and protocol.ts (attached). Build me an interface for
> Trunk Recorder Pro: a single index.html, no build step, using
> /api/client.js. It should show the calls on the air in large text for a
> wall display: the talkgroup's name, the system, and how long it's been
> going, with emergencies in red at the top. Under it, list the last 20
> recorded calls with a play button each. Add a toggle for live audio of
> one talkgroup, chosen from the talkgroups heard.

More ideas to ask for:
- A phone page: a big **Listen** button, the talkgroup now playing, skip and
  mute buttons for talkgroups.
- A daily summary: calls per talkgroup per hour, from `history`, as a
  heatmap.
- A monitor for one incident: a list of talkgroups to follow, live audio of
  those only, and a transcript-ready list of their calls with unit names.
- A status board for the recorder: each system's decode rate, each radio's
  dropped samples and frequency error, the recorder's load.

An agent that can run commands (Claude Code, for example) can do the whole
loop:

1. Make the folder.
2. Run `trunk-pro --ui <folder>`, or add the folder as an interface.
3. Open the address it prints (`http://localhost:8081/`), check it, and iterate.

The recorder serves the files as they are on disk, so a reload shows each
change.

## Statistics and history

While recording, the recorder measures itself once a second and keeps the
last day of it in memory, a minute at a time (a week when the call store is
off); the call store keeps each series' hours for `storage.statsDays` (365 by
default). The live values come in `stats` (and `host`); the history answers
`statsQuery`. Each value has a name:

| Series | What |
|---|---|
| `<source>/noise`, `peak`, `clipPct`, `quiet` | A radio's noise floor (dBFS per FFT bin), its peaks (dBFS), the share of samples at full scale, and 1 while its samples are too small (gain may be low: the last minute's peaks under −30 dBFS on an 8-bit radio, −50 dBFS on others, and in the last day no call on it, trunked or conventional, and no control channel that decoded well; absent otherwise) |
| `<source>/samples`, `dropped`, `errors` | Samples a second, samples lost a second, driver errors |
| `<source>/ppm`, `tune` | Its frequency error as measured on the control channels, and the correction applied (ppm) |
| `<source>/lateMs` | A radio over the network (`rtl_tcp`, SpyServer, SoapyRemote; not a stream): how late its samples came in the second, ms, against its sample clock, which follows the link at its best. Late is not lost: a delay that lasts fades from it as the clock follows it (over 30 s to 10 min), or the clock re-anchors to it (over 1 s). Absent for a radio on this computer |
| `sys/<short>/cc/good`, `bad` | Control messages decoded / lost a second |
| `sys/<short>/cc/locked`, `snr`, `signal`, `noise`, `offset`, `sep`, `phaseErr` | Decoding (1/0), the channel's SNR and levels, its carrier offset (Hz), the C4FM receiver's eye opening, the CQPSK receiver's phase error (RMS degrees: under 10 clean, ~25 noise) |
| `sys/<short>/cc/syncs`, `nidFails`, `flywheels`, `eqResets` | P25 framing: syncs found, headers failed, frames carried over a missed sync, equaliser resets (a second) |
| `sys/<short>/cc/airSym`, `coverage` | P25: symbols of control channel air decoded a second, and over its symbol rate, the share of its air decoded (%, the Decode page's figure and the gain tuner's score) |
| `sys/<short>/calls`, `airMs`, `audioBytes`, `active`, `recording`, `notSaved`, `dup` | Calls ending a second, airtime (ms a second, counted while the calls are on the air), audio written, calls on the air and being recorded now, calls not saved, duplicate copies dropped (a second) |
| `sys/<short>/notSaved/why/<why>` | Calls not saved a second, by why: `silent`, `short`, `encrypted`, `writeFailed`, `noData`, `noise`; together, `notSaved` |
| `<site>/calls/started`, `recorded`, `skipped` | Each copy of a call, where it was heard: started, recorded, skipped (a second) |
| `<site>/calls/why/<reason>` | Calls not recorded a second, by why: `ignored`, `unknownTg`, `encrypted`, `noSource`, `noRecorder`, `noFrequency`, `noDecoder`, `decoderFailed` |
| `<site>/notSaved`, `<site>/notSaved/why/<why>` | Calls recorded there and not saved a second, by why: `silent`, `short`, `encrypted`, `writeFailed`, `noData`, `noise`: counted once, where the call was heard, and a system's figure is their sum |
| `<site>/voice/<imbe\|ambe\|acelp>/frames`, `bad`, `errors` | Voice frames decoded, frames lost, bit errors corrected (a second) |
| `all/…`, `day/…`, `eng/…` | Every system together; this run's totals today; the decoder's load and recorders |
| `plat/cpu`, `proCpu`, `mem`, `memAvail`, `swap`, `memPsi`, `memLevel`, `temp`, `disk/<name>/free`, `freePct` (the RAM spool's as `disk/spool/…`), … | The computer (desktop app) |
| `net/up`, `rtt`, `dns`, `rx`, `tx`, `errors`, `probe/<target>` | Connectivity checks (share answering, connect time, each target's), name lookup time, traffic |
| `clock/synced`, `maxErrMs`, `offsetMs`, `delayMs`, `driftMs`, `radioMs` | The clock: synchronized (1/0) and the OS's error bound, the offset measured from the time server and its round trip, the recording's own clock's drift (call times are corrected for it), the radio systems' clocks against the calls' times |
| `plg/<id>/ok`, `failed`, `queued`, `latency`, `state` | Each plugin |

`<source>` is a source's `key` in `status` (`SourceStatus.key`): its radio's, `src/<kind>-<serial>` (`src/rtlsdr-00000200`), or for a radio on the network `src/<kind>-<address>` (`src/spyserver-pi.local:5555`, a stream's host and path, never a login), so a radio's history follows it to another row or order, and another radio put in the row starts its own. It is `src/<id>` (the source's `id`) for a capture file, a radio that gives no serial, and every source whose radio says the same serial as another's (two dongles left at `00000001`). A radio on USB has its key once it opens (none before: it has nothing to measure yet); one resumed onto another radio has that radio's from then on.

Running totals arrive as rates (per second); everything else as it is.
`<site>` is `sys/<short>` for a
site named as its system (a system of one site), `sys/<short>/site/<site>` for the
others, and `sys/<short>/ch/<Hz>` for a conventional channel; the
`sys/<short>/cc/…` series are a site's too (`<site>/cc/…`). In a `statsResult`, `v`
is each step's average, `lo` / `hi` its lowest and highest minute, and `n`
the minutes measured in it — so a rate's amount over a step is `v × n × 60`.

### Problems

The recorder judges what's wrong, and the dashboard only shows it: an interface
or app reads the same list rather than drawing its own lines through the
series. Each problem is `{ about, level, what, since }`: `about` names what it
is about by id (`{ "of": "source", "id": 1 }`, a source's `id`; `{ "of": "site", "id": 2 }`
and `{ "of": "system", "id": 3 }`, the config's ids), `level` is `info` (a
suggestion), `warning` or `error`, `what` is its `kind` with its figures, and
`since` when it began (Unix s). Each one's start and end, once it has lasted 10 s, is also a
`monitorEvent` (`problem`, `problemGone`). `GET /api/v1/problems` answers the whole list
([The call store over HTTP](#the-call-store-over-http)). While recording, each
`stats` carries the session's:

| `about` | `kind` and figures | When |
|---|---|---|
| source | `dropping` `perS` (error) | Samples lost, over the last 10 s |
| source | `radioError` `error` (error) | Its radio's error, until it sends samples again and for at least a minute |
| source | `clipping` `pct`; else `fullScale` `peakDb` (warning) | Over 0.5% of samples at full scale over the last 10 s; else peaks over −1 dBFS |
| source | `gainLow` `peakDb` (info) | `<source>/quiet` (below), unless **Tune gain** found no better gain for it and it wasn't changed since |
| source | `ppmOff` `ppm`, `apply` (warning) | AutoTune off and its error over 2 ppm from what's applied; `apply`: the ppm that removes it |
| source | `rateOff` `measuredHz`, `rateHz` (warning) | Delivering its samples over 5% off its rate (measured over 5 s; a stream's over 30 s) |
| site | `decoderStopped` `hz` (`[]`) (error) | Its control channel decoding panicked, was reset three times and is left off until recording starts again |
| site | `noControlChannel` (error) | No control channel in any source's band |
| site | `otherSystem` `why`, `controlLost` `hz` (error) | The control channel heard is another's; or it stopped decoding (hunting; `hz`: the control channel it's on, as it hunts the one it tries, or `null`). A Capacity Plus or XPT site that has decoded isn't lost while it's quiet (an LTR site, for 30 s), only when it keys up and nothing decodes |
| site | `controlElsewhere` `hz` (warning) | A TETRA carrier whose site's control channel is on this frequency, Hz, which no source receives |
| site | `underUsual` `rate`, `usual` (warning) | Decoding under 60% of its usual (the same quarter hour of the day on earlier days, from the dashboard's history: with the call store its last day, earlier runs' included; without, this run's, up to a week; over 5 msg/s), over the last 30 s; both a second on the air (`cc/onAirMs`), so a quiet Capacity Plus, XPT or LTR site isn't under it, and one on the air under 5 s of them isn't judged |
| site | `controlPoor` `lostPct` (warning over 10%, error over 30%) | Control messages lost over the last minute |
| system | `noRecorder`, `outOfBand` (warning) | A call lost in the last 5 minutes for want of a free recorder, or outside every source's band |
| system | `updateFailing` `service` `"directory"`, `error` (info) | Its share with the directory failed 3 times in a row or more, until the next is taken; `error`: what was last said. Control access only |
| system | `decoderStopped` `hz` (error) | Its voice or conventional channels on these frequencies, Hz, panicked three times and are left off until recording starts again (no call recorded there) |

A site has its worst problem only; a source or a system can have several. A
released radio and its sites have none.

The desktop app judges the computer and the plugins, recording or not, into
each `host`. A plugin's are each copy's: `about.id` is the copy's label (the
plugin's id for its first copy, `id#N` for copy N, as `pluginAction` names it),
and a copy has its worst only:

| `about` | `kind` and figures | When |
|---|---|---|
| folder (`recordings`, `spool`) | `unwritable` `why`, `lost` (error) | It takes no files (`host.platform.folders` has the detail and the fix) |
| disk (`recordings`, `data`) | `diskFull` `usedPct` | Under 10% free (warning), under 5% (error) |
| disk `spool` | `spoolGone` (error); `spoolRemoved` `times` (warning); `spoolFilling` `usedPct` | Gone and not made again; deleted while running, the last time within a day; under 25% free (warning: uploads aren't keeping up), under 10% (error) |
| computer | `memoryShort` `usedPct` | Over 90% used, the OS's pressure stall over 10% or its word low (warning); over 97% or its word critical (error) |
| computer | `cpuBusy` `pct`, `throttled`, `hot` `celsius` (warning) | CPU over 90%, averaged over a minute; a Raspberry Pi throttled; over 80 °C, averaged over a minute |
| computer | `hostsDown` `upPct`, `down` | Some of the hosts checked (`monitor.checkHosts`) don't answer (warning), none do (error); `down`: those that don't (`host:port`) |
| clock | `clockOff` `why` | The clock's verdict (`host.platform.clock.problem`): warning, or error when badly off |
| computer | `noEncoder` `off` (warning) | Calls are to be kept as M4A (`archiveM4a`, or a plugin that's on takes it) and can't be: encoding off (`m4a.encoder` `none`), or no encoder found; they're kept as WAV |
| system | `noCodec` (warning) | A system that's on whose voice needs a codec that doesn't come with the app (TETRA's tables, `host.platform.tetraCodec`) and isn't set up: its calls are followed, not recorded |
| system | `updateFailing` `service` `"radioReference"`, `error` (info) | Its daily update from RadioReference (`keepUpdated`) failed 3 times in a row or more, until the next is taken; `error`: what was last said ("RadioReference didn't take the login: …"). Control access only |
| store | `storeOff` `error`; `writerStopped` (error) | The call store couldn't be opened (nothing is kept until it opens); its writer stopped |
| store | `writeFailed` `error` (error); `backupFailed` `error`, `retentionFailed` `error` (warning) | Its last batch of writes, its daily backup, or cutting calls past `retentionDays` failed, until the next succeeds |
| plugin | `pluginProblem` `why` (error) | One that's on can't be run |
| plugin | `serviceDown` `name`, `error` (error); `pluginState` `message` | A service it talks to isn't answering; it says it isn't well (its warning or error) |
| plugin | `callsUnreported` `calls` (warning) | Calls it was given in the last hour that it never reported on, and the recorder gave up on: neither done nor failed |
| plugin | `callsFailing` `failed`, `tries` (warning) | Over 5% of its last hour's calls failed (10 or more tried) |

The **radio registry** (`radioQuery`) is what the recorder has heard of each
system: talkgroups (first and last heard, calls and airtime by hour, whether
in the talkgroup file or ignored), radios (transmissions, affiliation, the
talkgroups they use, the radios heard with them), and each frequency's voice
quality and calls out of band (`freqs`: `rows`, the frequencies with a call
recorded; `outOfBand`, those granted calls no source covered; each with
its `sites`, the names of those its calls were on, the latest heard first: empty for a system of one site). It is kept in the call store between runs (`storage.registryRadios` and `storage.registryDays` bound it); with the store off it isn't kept.

## Compatibility

protocol.ts is the definition. The recorder's tests check what it actually
sends against the schema generated from protocol.ts: every message type in
both directions, and the shapes of the main messages (`hello`, `status`,
`concluded`, `config`, the survey's, the plugins'…). So this page and the
types stay true to the recorder you're running.

The protocol can grow: new message types, new fields. Write clients that
ignore what they don't know. Fields may be removed or renamed between
versions; the changes are noted in CHANGELOG.md, and
[Updating a plugin or an app](../developer/updating.md) says what a client changes for each. `hello.version` (or
`GET /api/version`) says which version you're talking to, and `hello.api`
(`/api/version`'s `api`) the interface API version an `interface.json`'s
`api` is checked against: an interface that needs a newer one isn't
installed, and one older than the oldest the recorder takes (`interfaces`'s
`apiOldest`) is marked as needing an update from its author
([API versions](../interfaces/publishing.md#api-versions)). It covers client.js's calls and the
names of capabilities, not the messages: those change as above.

`spectrum` and the control channel `log` lines come only to
connections that `subscribe` to them.

The **browser version** of Trunk Recorder Pro (WebAssembly, no server) speaks
the same messages between its page and a worker, but has no network API for
other pages to use.
