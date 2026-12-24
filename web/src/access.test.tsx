// Signing in, as the dashboard shows it: a View connection (listen) sees
// every page but those that change the recorder, on the config it is given
// (no plugins, keys, store URL or users), and none of the controls; an
// Admin one (control) sees them all. Setup's Access section lists the users,
// shows a new one's token secret once, and turns signing in on only once
// this browser has signed in as an Admin. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { App } from "./App.tsx";
import { AccessSection, enableWith, pairAddresses, pairingLink, unencrypted } from "./Access.tsx";
import { QrCode } from "./qr.ts";
import { defaultConfig, newSystem } from "./config.ts";
import { mayEdit, passkeyName, passkeysHere, type OwnPasskey, type SignedInApp, setSetupTab, setView, snapshot, transport, type View } from "./controller.ts";
import { IgnoreToggle, NameButton } from "./dash/Radio.tsx";
import { InterfaceSetupPanel } from "./Interfaces.tsx";
import { day, UserPasskeys } from "./Passkeys.tsx";
import type { ApiAccess, Config, EngineStatus, FromRecorder, Phase, PlatformInfo, Reach, TgRow, ToRecorder } from "./protocol.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");
const nav = (html: string) => text(/<nav class="rail-nav"[\s\S]*?<\/nav>/.exec(html)?.[0] ?? "");

/** A config of one system, signing in on with an Admin user and a View one. */
function full(): Config {
  const c = defaultConfig();
  c.systems.push(newSystem(c, { shortName: "dcfd", controlChannelsHz: [851_000_000] }));
  c.plugins = { openmhz: { nextCopyId: 2, copies: [{ id: 1, enabled: true, settings: { apiKey: "secret" } }] } };
  c.keys = { fleet: { file: "/keys.ekc", passwordFile: "/pw" } };
  c.storage = { backend: "postgres", url: "postgres://u:p@db/trp", retentionDays: 120, commitSeconds: 300 };
  c.server.auth = { enabled: true, users: { luke: { access: "control", token: { hash: "aa", created: 1_763_000_000 } }, kiosk: { access: "listen", token: { hash: "bb", created: 1_763_100_000 } } } };
  return c;
}

/** What a View connection is given: `full()` without what only control sees. */
function redacted(): Config {
  const c = full();
  delete c.plugins;
  delete c.keys;
  delete c.storage!.url;
  delete c.server.auth;
  for (const s of c.systems) delete s.plugins;
  return c;
}

/** The recorder's greeting to a connection with `access` (signed in as `user`), in `phase`. */
function hello(c: Config, access: ApiAccess, user?: string, phase: Phase = "idle"): void {
  const greeting: FromRecorder[] = [
    { type: "state", phase, error: null, ended: false, restartNeeded: false },
    { type: "config", config: c, version: 1 },
    { type: "history", entries: [], dropped: [] },
    { type: "hello", version: "test", platform: "test", api: 1, access, ...(user ? { user } : {}), surveyBands: [], capabilities: ["service", "drivers", "plugins", "interfaces", "host", "keys", "history"] },
  ];
  transport.onConnection(true);
  for (const m of greeting) transport.onMessage(m);
  transport.onMessage({ type: "status", status: { systems: [], recording: 0 } as unknown as EngineStatus, sources: [], load: 0, calls: [] });
}

const ROUTES: [View, ...string[]][] = [["overview"], ["listen"], ["rf"], ["decode"], ["decode", "dcfd"], ["radio"], ["radio", "dcfd"], ["radio", "dcfd", "tg", "101"], ["radio", "dcfd", "unit", "5"], ["events"], ["events", "dcfd"], ["plugin", "openmhz"], ["plugins"], ["interfaces"], ["platform"], ["platform", "storage"], ["setup"]];
const row = { tg: 101, alphaTag: "Fire Dispatch", ignore: false } as TgRow;
const sys = { name: "dcfd", key: "sys/dcfd", kind: "p25" as const, status: null, sites: [], scopes: [], enabled: true };

test("View: every page renders on the config it's given, without setup, plugins, interfaces, Start or editors", () => {
  hello(redacted(), "listen", "kiosk");
  assert.equal(mayEdit(), false);
  for (const [view, ...path] of ROUTES) {
    setView(view, ...path);
    const html = renderToString(<App />);
    const page = text(html);
    assert.doesNotMatch(nav(html), /Setup|Plugins|Interfaces/, `${view}: no editing pages in the navigation`);
    assert.doesNotMatch(html, />(Start|Stop|Quit|Restart|Setup|Setup guide|Open setup|Setup → Data|Signals in Setup|Review in Setup)</, `${view}: nothing that runs the recorder`);
    if (["plugin", "plugins", "interfaces", "setup"].includes(view)) assert.match(html, /<h1>Overview<\/h1>/, `${view}: the Overview in its place`);
    assert.doesNotMatch(page, /Allowed origins|Hosts to check|Record the control channel/, view);
  }
  assert.equal(renderToString(<NameButton named open={false} onClick={() => {}} />), "", "no names editor");
  assert.equal(renderToString(<IgnoreToggle sys={sys} r={row} />), "", "no Ignore");
});

test("View: signed in, the user's name and Sign out (not when the proxy in front signed them in); not signed in, with signing in on, Sign in", async () => {
  hello(redacted(), "listen", "kiosk");
  setView("overview");
  assert.match(text(renderToString(<App />)), /kiosk Sign out/);
  const fetch0 = globalThis.fetch;
  const session = (auth: boolean, user: string | null = null, proxy = false) =>
    (globalThis.fetch = (async (url: string) => {
      assert.equal(url, "/api/session");
      return new Response(JSON.stringify({ auth, access: "listen", user, proxy }), { status: 200 });
    }) as typeof fetch);
  try {
    // Anonymous View: the session says signing in is on (the config it's given doesn't).
    session(true);
    hello(redacted(), "listen");
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(snapshot().signingIn, true);
    const html = renderToString(<App />);
    assert.match(html, /<a class="btn ghost small" href="\/signin">Sign in<\/a>/);
    assert.doesNotMatch(text(html), /Sign out/);
    // Signed in by the proxy: their name, and signing out is the proxy's.
    session(true, "kiosk", true);
    hello(redacted(), "listen", "kiosk");
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(snapshot().proxied, true);
    const page = text(renderToString(<App />));
    assert.match(page, /kiosk/);
    assert.doesNotMatch(page, /Sign (out|in)/);
    session(false);
    hello(full(), "control");
    await new Promise((r) => setTimeout(r, 20));
    assert.doesNotMatch(text(renderToString(<App />)), /Sign (out|in)/, "signing in off: nothing");
  } finally {
    globalThis.fetch = fetch0;
  }
});

test("Admin: the editing pages, Start and the editors are all there", () => {
  hello(full(), "control", "luke");
  assert.equal(mayEdit(), true);
  setView("overview");
  const html = renderToString(<App />);
  assert.match(nav(html), /Plugins .*Interfaces .*Setup/);
  assert.match(html, />Start</);
  assert.match(html, />Quit</);
  setView("setup");
  assert.match(renderToString(<App />), /<h1>Setup<\/h1>/);
  assert.match(renderToString(<NameButton named open={false} onClick={() => {}} />), /Edit names/);
  assert.match(renderToString(<IgnoreToggle sys={sys} r={row} />), /Ignore/);
});

test("Access: the users, each's role and when their token was made; the last Admin can't be removed while on", () => {
  hello(full(), "control", "luke");
  setSetupTab("access");
  setView("setup");
  const page = text(renderToString(<App />));
  assert.match(page, /Access Tokens, passkeys/);
  assert.match(renderToString(<App />), /role="tab"[^>]*>(<svg[\s\S]*?<\/svg>)?<span>Access<\/span>/, "its own tab: it guards everything, not only recording");
  setSetupTab("recording");
  assert.doesNotMatch(text(renderToString(<App />)), /Access Tokens, passkeys/, "not under Recording");
  setSetupTab("access");
  const html = renderToString(<AccessSection c={full()} />);
  assert.match(text(html), /Name Role Token Passkeys luke .* kiosk/);
  assert.match(html, /aria-label="Role of luke" disabled=""/, "the only Admin stays Admin");
  assert.doesNotMatch(html, /aria-label="Remove luke"/);
  assert.match(html, /aria-label="Remove kiosk"/);
  assert.match(html, /role="switch" checked=""/);
  const off = full();
  off.server.auth!.enabled = false;
  assert.match(renderToString(<AccessSection c={off} />), /aria-label="Remove luke"/, "off: any can go");
  assert.match(text(renderToString(<AccessSection c={{ ...off, server: { ...off.server, auth: undefined } }} />)), /No users/);
  // An Admin with nothing to sign in with can't turn it off again: the one who can stays.
  const both = full();
  both.server.auth!.users!.ann = { access: "control" };
  const two = renderToString(<AccessSection c={both} />);
  assert.match(two, /aria-label="Role of luke" disabled=""/);
  assert.match(two, /aria-label="Remove ann"/);
  assert.match(text(two), /ann .*—/, "no token: no date");
});

/** `hello` as `user`, the session saying whether passkeys work here. */
async function helloWithPasskeys(c: Config, user: string, passkeys: boolean): Promise<void> {
  const fetch0 = globalThis.fetch;
  globalThis.fetch = (async () => new Response(JSON.stringify({ auth: true, access: "control", user, passkeys, ...(passkeys ? { passkeyOrigin: location.origin } : {}) }), { status: 200 })) as typeof fetch;
  try {
    hello(c, "control", user);
    await new Promise((r) => setTimeout(r, 20));
  } finally {
    globalThis.fetch = fetch0;
  }
}

test("Access: each user's passkeys by name, to remove; Add passkey for this browser's user alone, where passkeys work", async () => {
  const c = full();
  c.server.auth!.users!.kiosk.passkeys = [{ name: "Wall tablet", created: 1_763_200_000, id: "AQID", key: {} }];
  c.server.auth!.users!.luke.passkeys = [{ name: "Mac Safari", created: 1_763_200_000, id: "BAUG", key: {} }, { name: "iPhone", created: 1_763_300_000, id: "BwgJ", key: {} }];
  await helloWithPasskeys(c, "luke", true);
  assert.equal(snapshot().passkeys, true);
  const html = renderToString(<AccessSection c={c} />);
  assert.match(text(html), /luke .*Mac Safari .*iPhone .*Add passkey .*kiosk .*Wall tablet/);
  // Each passkey's day beside its name: one added unnoticed (a stolen session's) shows when.
  const added = day;
  for (const [name, t] of [["Mac Safari", 1_763_200_000], ["iPhone", 1_763_300_000], ["Wall tablet", 1_763_200_000]] as const) assert.ok(text(html).includes(`${name} ${added(t)}`), `${name}: ${added(t)}`);
  assert.equal(html.match(/>Add passkey</g)?.length, 1, "only for luke, signed in here");
  for (const l of ["Remove luke's passkey Mac Safari", "Remove luke's passkey iPhone", "Remove kiosk's passkey Wall tablet", "Remove luke's token", "Remove kiosk's token"]) assert.match(html, new RegExp(`aria-label="${l.replace("'", "&#x27;")}"`), l);
  // Passkeys don't work where this page is (an IP address, plain HTTP on a name): no Add passkey.
  await helloWithPasskeys(c, "luke", false);
  assert.doesNotMatch(renderToString(<AccessSection c={c} />), />Add passkey</);
  // The last Admin keeps a way in: with a passkey and no token, that passkey stays; with one of each, neither's last.
  const one = full();
  delete one.server.auth!.users!.luke.token;
  one.server.auth!.users!.luke.passkeys = [{ name: "iPhone", created: 1, id: "AQID", key: {} }];
  const last = renderToString(<AccessSection c={one} />);
  assert.doesNotMatch(last, /aria-label="Remove luke&#x27;s passkey iPhone"/);
  assert.match(last, /aria-label="Role of luke" disabled=""/, "a passkey alone makes them an Admin who can sign in");
  assert.doesNotMatch(renderToString(<AccessSection c={full()} />), /aria-label="Remove luke&#x27;s token"/, "a token alone: it stays");
});

/** `hello` with `access` as `user` (none: not signed in), the session saying whether passkeys work here and whether the proxy signed them in. */
async function helloSession(c: Config, access: ApiAccess, user: string | null, passkeys: boolean, proxy = false, ownPasskeys?: OwnPasskey[], apps?: SignedInApp[]): Promise<void> {
  const fetch0 = globalThis.fetch;
  globalThis.fetch = (async () => new Response(JSON.stringify({ auth: true, access, user, passkeys, proxy, ...(passkeys ? { passkeyOrigin: location.origin } : {}), ...(ownPasskeys ? { ownPasskeys } : {}), ...(apps ? { apps } : {}) }), { status: 200 })) as typeof fetch;
  try {
    hello(c, access, user ?? undefined);
    await new Promise((r) => setTimeout(r, 20));
  } finally {
    globalThis.fetch = fetch0;
  }
}

test("Passkeys here: the recorder says so, and this page is at their one origin (not a tunnel's other port)", () => {
  assert.equal(passkeysHere({ passkeys: true, passkeyOrigin: "http://localhost:8080" }, "http://localhost:8080"), true);
  assert.equal(passkeysHere({ passkeys: true, passkeyOrigin: "http://localhost:8080" }, "http://localhost:9000"), false, "an SSH tunnel's port");
  assert.equal(passkeysHere({ passkeys: false, passkeyOrigin: "https://radio.example.com" }, "https://radio.example.com:8081"), false, "an interface's port");
  assert.equal(passkeysHere({ passkeys: true }, "http://localhost"), false, "no origin said");
});

/** The signed-in name's button that opens their passkeys (closed). */
const NAME_BUTTON = /<button type="button" class="btn ghost small" title="Signed in (as|by the proxy)" aria-expanded="false" aria-haspopup="dialog">(\w+)<\/button>/;

test("Top bar: the signed-in name opens their passkeys where passkeys work, any role, and Sign out everywhere; nothing passkey-related elsewhere or signed out", async () => {
  setView("overview");
  const added = day(1_763_200_000);
  // View, signed in, passkeys work here: the name opens them; Sign out beside it.
  await helloSession(redacted(), "listen", "kiosk", true, false, [{ id: "AQID", name: "Wall tablet", created: 1_763_200_000 }]);
  let html = renderToString(<App />);
  assert.equal(NAME_BUTTON.exec(html)?.[2], "kiosk");
  assert.match(text(html), /kiosk Sign out/);
  // Their config is redacted: their list from the session.
  let pop = text(renderToString(<UserPasskeys passkeys proxied={false} />));
  assert.equal(pop.trim(), `Passkeys Wall tablet ${added} Add passkey Sign out everywhere`);
  await helloSession(redacted(), "listen", "kiosk", true);
  assert.equal(text(renderToString(<UserPasskeys passkeys proxied={false} />)).trim(), "Passkeys None Add passkey Sign out everywhere", "none: the session leaves them out");
  // Passkeys don't work here: the name opens Sign out everywhere alone, nothing about passkeys.
  await helloSession(redacted(), "listen", "kiosk", false);
  html = renderToString(<App />);
  assert.equal(NAME_BUTTON.exec(html)?.[2], "kiosk");
  assert.doesNotMatch(html, /[Pp]asskey/);
  assert.match(text(html), /kiosk Sign out/);
  assert.equal(text(renderToString(<UserPasskeys passkeys={false} proxied={false} />)).trim(), "Sign out everywhere");
  // Not signed in: no name, no passkeys.
  await helloSession(redacted(), "listen", null, true);
  html = renderToString(<App />);
  assert.doesNotMatch(html, /aria-haspopup|[Pp]asskey|Sign out/);
  // Signed in by the proxy: the name opens their passkeys, and no Sign out (nor everywhere: the proxy's); no passkeys either, nothing to open.
  await helloSession(redacted(), "listen", "kiosk", true, true);
  html = renderToString(<App />);
  assert.equal(NAME_BUTTON.exec(html)?.[1], "by the proxy");
  assert.doesNotMatch(text(html), /Sign (out|in)/);
  assert.doesNotMatch(text(renderToString(<UserPasskeys passkeys proxied />)), /Sign out/);
  await helloSession(redacted(), "listen", "kiosk", false, true);
  assert.doesNotMatch(renderToString(<App />), /aria-haspopup/);
  // Admin: the name opens them too, their own (the session's) listed with when each was added.
  await helloSession(full(), "control", "luke", true, false, [{ id: "BAUG", name: "Mac Safari", created: 1_763_200_000 }]);
  html = renderToString(<App />);
  assert.equal(NAME_BUTTON.exec(html)?.[2], "luke");
  pop = text(renderToString(<UserPasskeys passkeys proxied={false} />));
  assert.equal(pop.trim(), `Passkeys Mac Safari ${added} Add passkey Sign out everywhere`);
});

test("Apps signed in by way of the browser: a user's own by their name in the top bar, every user's in the Users table, each with Remove", async () => {
  setView("overview");
  const app = (id: string, user: string, name: string, access: ApiAccess): SignedInApp => ({ id, user, name, access, created: 1_763_200_000, until: 1_765_792_000 });
  const apps = [app("a1", "kiosk", "Trunk Monitor", "listen"), app("a2", "luke", "Script", "control")];
  // A View user, where passkeys don't work: the name still opens, on their own app alone.
  await helloSession(redacted(), "listen", "kiosk", false, false, undefined, [apps[0]]);
  assert.equal(text(renderToString(<UserPasskeys passkeys={false} proxied={false} />)).trim(), "Apps Trunk Monitor View × Sign out everywhere");
  // Signed in by the proxy: nothing else to open, but their apps.
  await helloSession(redacted(), "listen", "kiosk", false, true, undefined, [apps[0]]);
  assert.equal(NAME_BUTTON.exec(renderToString(<App />))?.[1], "by the proxy");
  assert.equal(text(renderToString(<UserPasskeys passkeys={false} proxied />)).trim(), "Apps Trunk Monitor View ×");
  // An Admin: their own by their name; everyone's in the table, removable.
  await helloSession(full(), "control", "luke", false, false, undefined, apps);
  const pop = renderToString(<UserPasskeys passkeys={false} proxied={false} />);
  assert.match(pop, /aria-label="Remove luke&#x27;s app Script"/);
  assert.doesNotMatch(pop, /Trunk Monitor/);
  const table = renderToString(<AccessSection c={full()} />);
  assert.match(text(table), /Passkeys Apps/);
  assert.match(table, /aria-label="Remove luke&#x27;s app Script"/);
  // None: no column.
  await helloSession(full(), "control", "luke", false);
  assert.doesNotMatch(text(renderToString(<AccessSection c={full()} />)), /Apps/);
});

test("Access: the proxy in front, set up with its addresses and header; then From, Header, Others and how many names are mapped", () => {
  const c = full();
  const none = text(renderToString(<AccessSection c={c} />));
  assert.match(none, /Proxy None/);
  assert.match(renderToString(<AccessSection c={c} />), />Set up</);
  c.server.auth!.proxy = { from: ["127.0.0.1", "10.0.0.0/8"], header: "X-Forwarded-User", users: { "luke@example.com": "luke" }, other: "listen" };
  const html = renderToString(<AccessSection c={c} />);
  assert.match(text(html), /Proxy Signs people in/);
  assert.match(html, /aria-label="Proxy addresses"[^>]*value="127.0.0.1, 10.0.0.0\/8"/);
  assert.match(html, /aria-label="Proxy header"[^>]*value="X-Forwarded-User"/);
  assert.match(html, /role="radio" aria-checked="true" class="on">View</);
  assert.match(text(html), /1 mapped/);
  assert.match(html, />Remove</);
  assert.doesNotMatch(html, />Set up</);
});

test("Access: Cloudflare Access in front: its Team and Audience in place of From and Header, and Others", () => {
  const c = full();
  c.server.auth!.proxy = { from: [], header: "Remote-User", cloudflare: { team: "radio", aud: "4714c1358e65" }, other: "listen" };
  const html = renderToString(<AccessSection c={c} />);
  assert.match(text(html), /Proxy Cloudflare Access/);
  assert.match(html, /aria-label="Cloudflare team"[^>]*value="radio"/);
  assert.match(html, /aria-label="Cloudflare audience"[^>]*value="4714c1358e65"/);
  assert.doesNotMatch(html, /aria-label="Proxy addresses"|aria-label="Proxy header"/, "the token is the proof: no addresses, no header");
  assert.match(html, /role="radio" aria-checked="true" class="on">View</);
  assert.match(html, />Remove</);
});

test("Access: a passkey's default name is the system and browser", () => {
  assert.equal(passkeyName("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15"), "Mac Safari");
  assert.equal(passkeyName("Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1"), "iPhone Safari");
  assert.equal(passkeyName("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0"), "Windows Edge");
  assert.equal(passkeyName("Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"), "Android Chrome");
  assert.equal(passkeyName("Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0"), "Linux Firefox");
  assert.equal(passkeyName(""), "Passkey");
});

test("Access: a user just made shows their token's secret once, to copy", () => {
  const made = { type: "tokenCreated" as const, id: 1, name: "wall", secret: "trp_0123abcd" };
  const page = text(renderToString(<AccessSection c={full()} made={{ name: made.name, access: "listen", secret: made.secret }} />));
  assert.match(page, /wall View trp_0123abcd Copy Shown once/);
  assert.doesNotMatch(text(renderToString(<AccessSection c={full()} />)), /trp_/, "nowhere else");
});

test("Access: a View token's banner has a QR code any app pairs with, at an address other devices reach; an Admin's has none", () => {
  const secret = "trp_" + "0123abcd".repeat(8);
  const made = { name: "Joe's iPhone", access: "listen" as const, secret };
  // Setup opened on the recorder's own computer, which listens there only: no address a phone could use.
  const route = (via: Reach["routes"][number]["via"], url: string) => ({ via, url, public: false, direct: via === "network" });
  const bind = { address: "0.0.0.0", listen: "every" as const };
  hosted({ now: bind, saved: bind, flag: false, routes: [route("local", "http://localhost:8080")] });
  const none = text(renderToString(<AccessSection c={full()} made={made} />));
  assert.match(none, /Scan with an app/);
  assert.match(none, /No other device reaches this recorder/);
  assert.doesNotMatch(renderToString(<AccessSection c={full()} made={made} />), /class="qr"/, "no code for an address only this computer has");
  // Reached on the LAN and over Tailscale Serve: the first is the code's, the other offered.
  hosted({ now: bind, saved: bind, flag: false, routes: [route("local", "http://localhost:8080"), route("network", "http://192.168.1.20:8080"), route("tailscaleServe", "https://radio.tail1.ts.net")] });
  assert.deepEqual(pairAddresses({ origin: "http://localhost:8080", hostname: "localhost" }, snapshot().reach), ["http://192.168.1.20:8080", "https://radio.tail1.ts.net"]);
  assert.deepEqual(pairAddresses({ origin: "https://radio.tail1.ts.net", hostname: "radio.tail1.ts.net" }, snapshot().reach), ["https://radio.tail1.ts.net", "http://192.168.1.20:8080"], "the page's own address first, once");
  const html = renderToString(<AccessSection c={full()} made={made} />);
  assert.match(html, /<svg class="qr"[^>]*aria-label="QR code: this recorder&#x27;s address and the token"/);
  assert.match(html, /<option value="https:\/\/radio.tail1.ts.net">/);
  // The payload: the address, the secret and the name, each percent-encoded (docs/api/README.md, Pairing with a QR code).
  const link = pairingLink("http://192.168.1.20:8080", secret, "Joe's iPhone");
  assert.equal(link, `trp://pair?url=http%3A%2F%2F192.168.1.20%3A8080&token=${secret}&name=Joe's%20iPhone`);
  const url = new URL(link);
  assert.equal(url.protocol, "trp:");
  assert.equal(url.host, "pair");
  assert.equal(url.searchParams.get("url"), "http://192.168.1.20:8080");
  assert.equal(url.searchParams.get("token"), secret);
  assert.equal(url.searchParams.get("name"), "Joe's iPhone");
  assert.equal(pairingLink("https://t.example:8443", "trp_x", "a&b=c#d").split("&").length, 3, "no name can add a field");
  // The code on screen is that link: the size the link needs.
  const qr = QrCode.encodeText(link)!;
  assert.match(html, new RegExp(`viewBox="0 0 ${qr.size + 8} ${qr.size + 8}"`));
  assert.equal(text(renderToString(<AccessSection c={full()} made={{ name: "luke", access: "control", secret }} />)).includes("Scan with"), false);
  assert.doesNotMatch(renderToString(<AccessSection c={full()} />), /class="qr"/, "only while the secret is on screen");
});

test("Access: signing in turns on only after this browser signed in as an Admin", async () => {
  const off = full();
  off.server.auth = { enabled: false };
  hello(off, "control");
  const log: string[] = [];
  const sent: ToRecorder[] = [];
  const send = transport.send;
  const fetch0 = globalThis.fetch;
  transport.send = (m) => {
    sent.push(m);
    if (m.type === "setConfig") log.push(`setConfig enabled=${m.config.server.auth?.enabled}`);
  };
  // The recorder's answer to POST /api/login: who signed in, by the secret.
  const users: Record<string, { access: ApiAccess; user: string }> = { trp_luke: { access: "control", user: "luke" }, trp_kiosk: { access: "listen", user: "kiosk" } };
  globalThis.fetch = (async (url: string, init?: RequestInit) => {
    const who = url === "/api/login" ? users[JSON.parse(String(init?.body)).token] : undefined;
    log.push(`${url} ${url === "/api/login" ? (who ? 200 : 401) : 204}`);
    return who ? new Response(JSON.stringify(who), { status: 200 }) : new Response(null, { status: url === "/api/login" ? 401 : 204 });
  }) as typeof fetch;
  try {
    assert.equal(await enableWith("trp_nope"), "Not a token here");
    assert.equal(await enableWith("trp_kiosk"), "Not an Admin token");
    await new Promise((r) => setTimeout(r, 400));
    assert.deepEqual(log, ["/api/login 401", "/api/login 200", "/api/logout 204"], "refused: nothing saved, and a View user's cookie out again");
    // The user is made (createToken), and the config with them comes after.
    const on = enableWith("trp_luke");
    setTimeout(() => transport.onMessage({ type: "config", config: { ...off, server: { ...off.server, auth: { enabled: false, users: { luke: { access: "control", token: { hash: "aa", created: 1 } } } } } }, version: 2 }), 50);
    assert.equal(await on, null);
    await new Promise((r) => setTimeout(r, 400));
    assert.deepEqual(log.slice(3), ["/api/login 200", "setConfig enabled=true"]);
    const saved = sent.findLast((m) => m.type === "setConfig");
    assert.ok(saved?.type === "setConfig" && saved.config.server.auth?.users?.luke, "the user kept");
    transport.onMessage({ type: "configSaved", version: 3 });
  } finally {
    transport.send = send;
    globalThis.fetch = fetch0;
  }
});

test("Interfaces: with signing in on, an allowed origin needs an Admin's token too", () => {
  hello(full(), "control", "luke");
  transport.onMessage({ type: "interfaces", interfaces: [], api: 1, apiOldest: 1 });
  assert.match(text(renderToString(<InterfaceSetupPanel />)), /Allowed origins \(control, with an Admin token\)/);
  const off = full();
  off.server.auth!.enabled = false;
  hello(off, "control");
  assert.match(text(renderToString(<InterfaceSetupPanel />)), /Allowed origins \(with control\)/);
  assert.equal(snapshot().user, null);
});

test("Interfaces: one written for an API this recorder no longer takes says it needs an update; one too new, a newer recorder", () => {
  const c = full();
  c.server.interfaces = { old: { port: 8081, enabled: true, access: "listen", path: "" }, next: { port: 8082, enabled: true, access: "listen", path: "" }, ok: { port: 8083, enabled: true, access: "listen", path: "" } };
  hello(c, "control");
  const row = (id: string, api: number, apiFit: "fits" | "needsUpdate" | "needsNewer", apiWhy: string | null = null) => ({
    id, folder: `/i/${id}`, installed: true, dev: false, repository: null, reviewed: false, port: 8081, access: "listen" as const, serving: true, underPath: null, problem: null, apiFit, apiWhy,
    manifest: { id, name: `Iface ${id}`, version: "1.0.0", description: "", api, access: "listen" as const },
  });
  transport.onMessage({ type: "interfaces", interfaces: [row("old", 1, "needsUpdate", "Needs an update from its author (interface API 1)"), row("next", 3, "needsNewer", "Needs a newer Trunk Recorder Pro (interface API 3)"), row("ok", 2, "fits")], api: 2, apiOldest: 2 });
  const html = renderToString(<InterfaceSetupPanel />);
  const page = text(html);
  assert.match(page, /Iface old\s*v1\.0\.0\s*Not reviewed\s*Needs an update/);
  assert.match(page, /Iface next\s*v1\.0\.0\s*Not reviewed\s*Needs a newer recorder/);
  assert.doesNotMatch(page, /Iface ok\s*v1\.0\.0\s*Not reviewed\s*Needs/);
  assert.match(html, /title="Needs an update from its author \(interface API 1\)">Needs an update</, "why, in the recorder's words");
  assert.match(html, /title="Needs a newer Trunk Recorder Pro \(interface API 3\)">/);
});

test("Interfaces: one under this page's address opens there, its own port taken or not", () => {
  const c = full();
  c.server.interfaces = { wall: { port: 8081, enabled: true, access: "listen", underPath: true }, plain: { port: 8082, enabled: true, access: "listen" } };
  hello(c, "control");
  const row = (id: string, port: number, more: object) => ({
    id, folder: `/i/${id}`, installed: true, dev: false, manifest: null, repository: null, reviewed: false, port, access: "listen" as const, serving: true, underPath: null, problem: null, apiFit: "fits" as const, apiWhy: null, ...more,
  });
  const show = (more: object) => {
    transport.onMessage({ type: "interfaces", interfaces: [row("wall", 8081, more), row("plain", 8082, {})], api: 1, apiOldest: 1 });
    return renderToString(<InterfaceSetupPanel />);
  };
  const html = show({ underPath: "/ui/wall/" });
  assert.match(html, /<a class="btn primary" href="\/ui\/wall\/"/);
  assert.match(html, /<a class="btn primary" href="[^"]*:8082\/"/, "the other, on its port");
  assert.match(html, /<input type="checkbox" role="switch" checked=""\/><span class="switch-track" aria-hidden="true"><\/span><span>Also at \/ui\/wall\//);
  assert.match(html, /<input type="checkbox" role="switch"\/><span class="switch-track" aria-hidden="true"><\/span><span>Also at \/ui\/plain\//);
  assert.match(text(html), /Serving on port 8081 and at \/ui\/wall\//);
  const taken = show({ underPath: "/ui/wall/", serving: false, problem: "Port 8081 is in use by another program." });
  assert.match(taken, /<a class="btn primary" href="\/ui\/wall\/"/);
  assert.match(text(taken), /Serving at \/ui\/wall\/.*Port 8081 is in use/);
});

test("Access: each user signed out everywhere from their row, signing in on; Unencrypted over plain HTTP from another computer", () => {
  const html = renderToString(<AccessSection c={full()} />);
  for (const u of ["luke", "kiosk"]) assert.match(html, new RegExp(`aria-label="Sign ${u} out everywhere"`), u);
  const off = full();
  off.server.auth!.enabled = false;
  assert.doesNotMatch(renderToString(<AccessSection c={off} />), /out everywhere/, "off: no sessions to end");
  // Where this page is.
  assert.equal(unencrypted({ protocol: "http:", hostname: "localhost" }), false);
  assert.equal(unencrypted({ protocol: "http:", hostname: "127.0.0.1" }), false);
  assert.equal(unencrypted({ protocol: "http:", hostname: "[::1]" }), false);
  assert.equal(unencrypted({ protocol: "https:", hostname: "radio.example.com" }), false);
  assert.equal(unencrypted({ protocol: "http:", hostname: "192.168.1.5" }), true);
  assert.equal(unencrypted({ protocol: "http:", hostname: "radiobox.tail1234.ts.net" }), true, "a VPN's name too: the notice says it's fine there");
  assert.doesNotMatch(text(html), /Unencrypted/, "localhost");
  const loc = globalThis.location;
  (globalThis as Record<string, unknown>).location = { ...loc, hostname: "192.168.1.5", host: "192.168.1.5:8080", origin: "http://192.168.1.5:8080" };
  try {
    assert.match(text(renderToString(<AccessSection c={full()} />)), /Access Unencrypted/);
    assert.doesNotMatch(text(renderToString(<AccessSection c={off} />)), /Unencrypted/, "signing in off: nothing to say");
  } finally {
    (globalThis as Record<string, unknown>).location = loc;
  }
});

test("Interfaces: HTTPS's certificate and key, and the host name, beside the ports", () => {
  const c = full();
  hello(c, "control", "luke");
  transport.onMessage({ type: "interfaces", interfaces: [], api: 1, apiOldest: 1 });
  assert.match(text(renderToString(<InterfaceSetupPanel />)), /HTTPS every port .* Off/);
  c.server.tls = { cert: "/etc/ssl/radiobox.crt", key: "/etc/ssl/radiobox.key" };
  hello(c, "control", "luke");
  const html = renderToString(<InterfaceSetupPanel />);
  assert.match(html, /aria-label="Certificate" [^>]*value="\/etc\/ssl\/radiobox.crt"/);
  assert.match(html, /aria-label="Key" [^>]*value="\/etc\/ssl\/radiobox.key"/);
  assert.match(text(html), /From next restart/, "served over plain HTTP until then");
  assert.match(text(html), /HSTS a year .* Off/, "HSTS: off unless set");
  c.server.tls.hsts = true;
  hello(c, "control", "luke");
  assert.match(text(renderToString(<InterfaceSetupPanel />)), /HSTS a year .* On Once HTTPS/, "sent over HTTPS alone");
  assert.match(text(html), /Host name passkeys .* None/);
  c.server.hostname = "radiobox.tail1234.ts.net";
  hello(c, "control", "luke");
  assert.match(renderToString(<InterfaceSetupPanel />), /aria-label="Host name" [^>]*value="radiobox.tail1234.ts.net"/);
});

/** The recorder's `host` message (`container`: inside one), and its `reach` message, where it can be reached (to control access alone). */
function hosted(reach: Reach, container: string | null = null): void {
  transport.onMessage({ type: "host", t: 1, values: {}, platform: { container } as unknown as PlatformInfo, problems: [] });
  transport.onMessage({ type: "reach", ...reach });
}

test("Access: Direct connections, this computer only or other devices too (server.bind), and every way it can be reached (forum: can you access from other devices?)", () => {
  const off = full();
  off.server.auth!.enabled = false;
  hello(off, "control");
  const local: Reach = { now: { address: "127.0.0.1", listen: "thisComputer" }, saved: { address: "127.0.0.1", listen: "thisComputer" }, flag: false, routes: [{ via: "local", url: "http://localhost:8080", public: false, direct: false }] };
  hosted(local);
  const html = renderToString(<AccessSection c={off} />).replace(/<!-- -->/g, "");
  assert.match(html, /aria-label="Direct connections"><button role="radio" aria-checked="true" class="on">This computer only<\/button><button role="radio" aria-checked="false" class="">Other devices too/);
  assert.match(text(html), /Only programs on this computer: a browser here, or a tunnel or proxy here \(Tailscale Serve, Cloudflare Tunnel\)/);
  assert.doesNotMatch(text(html), /Sign-in is off|Restart to apply/, "this computer alone: nothing to warn of");

  // Saved as every address, still listening on localhost: from the next start. Its tunnels reach it already.
  const lan = { ...off, server: { ...off.server, bind: "0.0.0.0" } };
  hosted({ ...local, saved: { address: "0.0.0.0", listen: "every" }, routes: [...local.routes, { via: "funnel", url: "https://radio.tail1234.ts.net", public: true, direct: false }] });
  const pending = text(renderToString(<AccessSection c={lan} />));
  assert.match(pending, /Restart to apply/);
  assert.match(pending, /Any device that reaches one of this computer's addresses, if its firewall lets port 8080 through/);
  assert.match(pending, /Tailscale Funnel .*Internet .*https:\/\/radio\.tail1234\.ts\.net/);
  assert.match(pending, /Sign-in is off: anyone on the internet can change settings/);

  // Listening on every address: each network's and the tailnet's.
  const every: Reach = {
    now: { address: "0.0.0.0", listen: "every" },
    saved: { address: "0.0.0.0", listen: "every" },
    flag: false,
    routes: [...local.routes, { via: "network", url: "http://192.168.1.100:8080", iface: "en0", public: false, direct: true }, { via: "tailnet", url: "http://radio.tail1234.ts.net:8080", iface: "utun4", public: false, direct: true }],
  };
  hosted(every);
  const open = text(renderToString(<AccessSection c={lan} />));
  assert.match(open, /Network en0 .*http:\/\/192\.168\.1\.100:8080 .*Tailnet utun4 .*http:\/\/radio\.tail1234\.ts\.net:8080/);
  assert.match(open, /Sign-in is off: anyone who can open these can change settings/);
  assert.doesNotMatch(open, /Restart to apply/);
  assert.doesNotMatch(text(html), /Announce on this network/, "this computer alone: nothing to announce");
  assert.match(open, /Announce on this network .*Once it listens on other devices' network/);
  hosted({ ...every, advertised: "Luke's Mac mini (2)" });
  const announced = renderToString(<AccessSection c={{ ...lan, server: { ...lan.server, name: "Shack" } }} />);
  assert.match(text(announced), /Apps list it as “Luke's Mac mini \(2\)”/, "the name in use, renamed when another recorder has it");
  assert.match(announced, /aria-label="Recorder name" [^>]*value="Shack"/);
  assert.match(text(announced), /Tabs say “Shack · Trunk Recorder Pro”/, "the name is the tab title's too (#382)");
  const quiet = text(renderToString(<AccessSection c={{ ...lan, server: { ...lan.server, advertise: false } }} />));
  assert.match(quiet, /Off: apps list it only by an address typed in/);
  assert.match(quiet, /Name .*Browser tabs and apps on the network\. Empty: this computer's name/, "named whether announced or not: the tab title");
  const on = { ...lan, server: { ...lan.server, auth: full().server.auth } };
  assert.doesNotMatch(text(renderToString(<AccessSection c={on} />)), /Sign-in is off/, "not with sign-in on");

  // Started with --bind: the setting is the next start's without it. In Docker, the host's address.
  hosted({ ...every, flag: true, saved: local.saved }, "docker");
  const flagged = text(renderToString(<AccessSection c={off} />));
  assert.match(flagged, /--bind 0\.0\.0\.0/);
  assert.doesNotMatch(flagged, /Restart to apply/, "--bind, not the setting, says what's listened on");
  assert.match(flagged, /Only programs in this container: the port Docker publishes doesn't reach it/);
  assert.match(flagged, /Docker host Its address, at the port it publishes/);

  hosted({ ...local, saved: { address: "192.168.1.20", listen: "one" } });
  assert.match(text(renderToString(<AccessSection c={{ ...off, server: { ...off.server, bind: "192.168.1.20" } }} />)), /Devices that reach 192\.168\.1\.20, as the config says/);
  hosted(every);
  assert.match(text(renderToString(<InterfaceSetupPanel />)), /Listening on 0\.0\.0\.0 , every address/);
});
