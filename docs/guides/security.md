# Keeping the recorder safe

**Don't make Trunk Recorder Pro's web interface reachable from the internet.** Keeping it off the
internet is the first step in securing it, and no setting below makes up for skipping it. Take
reasonable measures to secure the computer it runs on, as you would for anything else that holds
your settings and recordings.

This page says what is at stake, what to do instead, and which settings matter. The
other pages have the details; each section links to them.

## What reaching it allows

**Signing in is off by default.** Until you turn it on, anyone who can reach the built-in
interface's port can change the settings, install plugins, start and stop recording, quit the app,
listen, and download your recordings. A port forward on your router, a container's published port, a
`--bind 0.0.0.0` on a machine with a public address, or a Tailscale Funnel or Cloudflare Tunnel with
no sign-in in front is enough to give that to everyone, and open ports are scanned for all the time.

## Step 1: don't expose it

- **Keep it on this computer or your LAN.** `server.bind` defaults to `"127.0.0.1"`, so the
  interface answers only on the computer it runs on. Set it to `"0.0.0.0"` (or pass `--bind
  0.0.0.0`) only to reach it from other devices on a network you trust.
- **Don't forward the port.** Leave the built-in interface's port (`server.port`, 8080) and each
  interface's port closed on the router: no port forwarding, no DMZ, no UPnP mapping.
- **In Docker**, publish the port on the host only: `"127.0.0.1:8080:8080"` under `ports:`. The image
  listens on every address inside the container, so a plain `"8080:8080"` publishes it on every
  address of the host. See [Docker security](../install/docker.md#security).
- **Check what it's reachable by.** Setup → **Access** lists every way to the recorder it found,
  and marks the ones anyone on the internet can use (a Tailscale Funnel, a Cloudflare Tunnel).

## Step 2: for remote use, don't open a port

From outside your network, use one of these, with [signing in](#step-3-turn-on-signing-in) on:

- **A VPN.** [Tailscale](remote-access.md#tailscale) needs no port opened, and the recorder is
  reachable only by devices on your tailnet. Any VPN you run yourself does the same.
- **An SSH tunnel.** Leave the recorder on `127.0.0.1` and run
  `ssh -L 8080:localhost:8080 you@recorder-host` from your machine
  ([details](remote-access.md#reaching-it-from-another-computer)). Nothing on the recorder changes.
- **A reverse proxy with authentication and TLS**, if it has to be on the web: Authelia, Authentik,
  oauth2-proxy, Caddy or Cloudflare Access in front, signing people in and serving HTTPS. Leave the
  recorder bound to `127.0.0.1` and let the proxy on the same computer reach it, then tell the
  recorder to believe the proxy's sign-in with `server.auth.proxy`
  ([Behind a proxy that signs people in](remote-access.md#behind-a-proxy-that-signs-people-in),
  [Cloudflare Tunnel and Access](remote-access.md#cloudflare-tunnel-and-access)).

Whichever you pick, what faces the internet (if anything does) is the VPN or the proxy, never the
recorder's own port.

## Step 3: turn on signing in

Setup → **Access** → **Sign-in**, or from a terminal:

```bash
trunk-pro access add me    # an Admin user; prints the token's secret once
trunk-pro access on
```

then restart the recorder. Every browser and program then signs in as a user and gets no more than
that user's role allows. Give people who only need to listen an interface with `"access": "listen"`
(or a View user) instead of the built-in interface. See
[Signing in](remote-access.md#signing-in).

On plain HTTP, a token typed on another computer crosses the network readable by anyone on the path.
On your own network or a VPN that's acceptable; anywhere else, serve [HTTPS](remote-access.md#https)
(`server.tls`), or put a proxy that does in front.

## The settings that matter

All are in [Server, log and monitor](../configuration/server-and-log.md).

| Setting | What to set |
|---|---|
| `server.bind` (`--bind`) | `"127.0.0.1"` (the default) unless other devices on a trusted network need it |
| `server.port` | Whatever you like; changing it is not a defence |
| `server.auth.enabled` | `true` whenever anything but this computer can reach it ([Signing in](../configuration/server-and-log.md#signing-in)) |
| `server.auth.anonymous` | Leave unset, or `"listen"` to let anyone who can reach it listen; `"control"` is refused |
| `server.auth.proxy` | Only when a reverse proxy in front signs people in ([Proxy](../configuration/server-and-log.md#proxy)); `from` names the proxy's addresses and never `"0.0.0.0/0"` |
| `server.tls` | `cert` and `key` when the recorder itself serves HTTPS ([HTTPS](../configuration/server-and-log.md#https)) |
| `server.hostname` | The name the certificate is for, when reached by a name |
| `server.allowedOrigins` | Leave empty; `"*"` lets any web page use the interface and is for a private network only |
| `server.interfaces.<id>.access` | `"listen"` (the default) for pages that only play calls; `"control"` only for ones you trust |
| `server.interfaces.<id>.underPath` | Leave off, or `true` only for an interface you'd trust with control: under `/ui/` the browser doesn't keep it from the dashboard ([why](../interfaces/README.md#on-the-recorders-own-port)) |

## See also

- [Remote access and signing in](remote-access.md): every way to reach the recorder, users and roles,
  passkeys, proxies, HTTPS
- [Server, log and monitor](../configuration/server-and-log.md): every `server` key
- [Command line](../command-line.md): `--bind`, `--port` and `trunk-pro access`
