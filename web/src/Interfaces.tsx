// Interfaces (desktop app): pages besides this one, for people who listen
// rather than run the recorder. Each is served on a port of its own, a site
// of its own to the browser, with the recorder's API beside it and the
// access the config gives it (docs/interfaces). The Interfaces page is the
// installed ones as tiles, to open. Everything that's changed is in Setup, on
// its Interfaces tab: Settings (the ports and HTTPS's files, each interface on
// or off, its access, updates, removing, and the pages elsewhere allowed to
// use this interface's API) and Install (the interface store, a folder of
// one's own). All of it is in the config's `server`, saved as it's changed;
// the recorder serves the changes at once (this interface's own port takes a
// restart).

import { useEffect, useState } from "react";
import { addInterface, installFromStore, openSetup, removeInterface, setInterface, setSetupTab, updateConfig, useApp, type StoreTab } from "./controller.ts";
import { Info } from "./charts.tsx";
import { SubTabs, Switch } from "./SetupLayout.tsx";
import { Author, InstallStage, newer, Screenshots, STAGES, StoreCard, StorePanel, TierChip, webUrl, type StoreWords } from "./StoreParts.tsx";
import { useReach } from "./Reach.tsx";
import type { ApiAccess, ApiFit, Config, InstallProgress, InterfaceInfo, InterfaceListing, InterfacesList } from "./protocol.ts";
import { confirmed } from "./asking.ts";

/** Where interface `port` is, from this browser. */
const urlOf = (port: number) => `${location.protocol}//${location.hostname}:${port}/`;

/** Where to open an interface: under this page's address when it's served there (a proxy in front may forward no other port), else its port; null when it isn't served. */
const openAt = (i: InterfaceInfo) => i.underPath ?? (i.serving ? urlOf(i.port) : null);

const CONTROL_WARNING =
  "With control it can do anything this interface can: change settings, start and stop recording, install plugins (programs that run on this computer) and quit the recorder. Give control only to interfaces you trust.";

const UNDER_PATH_WARNING =
  "At this address the browser takes its pages for part of this interface. Opened by an Admin, or by anyone while signing in is off, they could do anything this interface can, even with Listen access. Do it only for interfaces you'd trust with control.";

export function IconWindow() {
  return (
    <svg className="icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
      <rect x="2.5" y="3.5" width="15" height="13" rx="2" />
      <path d="M2.5 7.5h15M5 5.5h.01M7 5.5h.01" />
    </svg>
  );
}

/** Why a port can't be used for interface `id` (or the built-in one, ""): the config's, or --ui's this run. */
function portProblem(c: Config, id: string, port: number | undefined, list: InterfaceInfo[]): string | null {
  if (!port || port < 1 || port > 65535 || !Number.isInteger(port)) return "A port is a number from 1 to 65535.";
  const here = Number(location.port);
  if (id && (port === c.server.port || port === here)) return "That's this interface's port.";
  const other = Object.entries(c.server.interfaces ?? {}).find(([o, i]) => o !== id && i.port === port);
  if (other) return `That's ${other[0]}'s port.`;
  const dev = list.find((i) => i.dev && i.port === port);
  return dev ? `That's ${dev.id}'s port this run (--ui).` : null;
}

/** A port, saved when it's left (or Enter): each keystroke would move the interface. */
function PortInput(props: { id: string; value: number; c: Config; list: InterfaceInfo[]; onSave: (p: number) => void; label: string }) {
  const [text, setText] = useState(String(props.value));
  useEffect(() => setText(String(props.value)), [props.value]);
  const n = Number(text);
  const problem = text === String(props.value) ? null : portProblem(props.c, props.id, n, props.list);
  const save = () => {
    if (!problem && n !== props.value) props.onSave(n);
    else setText(String(props.value));
  };
  return (
    <span className="iface-port">
      <input
        className="mono narrow"
        inputMode="numeric"
        aria-label={props.label}
        aria-invalid={!!problem}
        value={text}
        onChange={(e) => setText(e.target.value.trim())}
        onBlur={save}
        onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
      />
      {problem && <span className="small bad-text">{problem}</span>}
    </span>
  );
}

/** An interface written for an API this recorder no longer takes, or doesn't yet: a mark, the why on hover. */
function ApiChip({ fit, api, list }: { fit: ApiFit; api: number; list: InterfacesList | null }) {
  if (fit === "fits") return null;
  const takes = list ? (list.apiOldest === list.api ? `${list.api}` : `${list.apiOldest}–${list.api}`) : "?";
  return fit === "needsUpdate" ? (
    <span className="chip warn" title={`Written for interface API ${api}; this recorder takes ${takes}. Its author has to release an update; until then parts of it may not work.`}>
      Needs an update
    </span>
  ) : (
    <span className="chip warn" title={`Written for interface API ${api}; this recorder takes ${takes}. Update Trunk Recorder Pro.`}>
      Needs a newer recorder
    </span>
  );
}

function stateOf(i: InterfaceInfo, on: boolean): { tone: string; text: string } {
  if (!on) return { tone: "off", text: "Off" };
  if (i.underPath) return { tone: "ok", text: i.serving ? `Serving on port ${i.port} and at ${i.underPath}` : `Serving at ${i.underPath}` };
  if (i.problem) return { tone: "bad", text: "Not served" };
  if (i.serving) return { tone: "ok", text: `Serving on port ${i.port}` };
  return { tone: "warn", text: "Starting…" };
}

/** One of this recorder's interfaces: what it is, how it's doing, and what it may do. */
function InterfaceCard(props: { i: InterfaceInfo; listing?: InterfaceListing; install?: InstallProgress }) {
  const { i, listing, install } = props;
  const s = useApp();
  const c = s.config;
  const setup = c?.server.interfaces?.[i.id];
  const on = i.dev || !!setup?.enabled;
  const m = i.manifest;
  const name = m?.name ?? i.id;
  const st = stateOf(i, on);
  const update = listing && m && i.installed && i.reviewed && !listing.unavailable && newer(listing.version, m.version) ? listing : null;
  const setAccess = async (a: ApiAccess) => {
    if (a === "control" && !(await confirmed({ title: `Give ${name} control?`, question: CONTROL_WARNING, action: "Give control" }))) return;
    setInterface(i.id, { access: a });
  };
  const setUnderPath = async (v: boolean) => {
    if (v && !(await confirmed({ title: `Serve ${name} at this address too?`, question: UNDER_PATH_WARNING, action: "Serve it here" }))) return;
    setInterface(i.id, { underPath: v || undefined });
  };
  return (
    <article className={`plugin-card${on ? "" : " off"}`} aria-labelledby={`if-${i.id}`}>
      <div className="plugin-head">
        <span className={`plugin-icon tone-${st.tone}`} aria-hidden="true">
          <IconWindow />
        </span>
        <div className="plugin-title">
          <div className="row">
            <strong id={`if-${i.id}`}>{name}</strong>
            {m && <span className="chip">v{m.version}</span>}
            {i.dev ? (
              <span className="chip" title={i.folder}>
                this run only
              </span>
            ) : !i.installed ? (
              <span className="chip" title={i.folder}>
                your folder
              </span>
            ) : i.reviewed ? (
              listing && <TierChip tier={listing.tier} />
            ) : (
              <TierChip tier="unreviewed" title={i.repository ? `From ${i.repository}; unreviewed` : undefined} />
            )}
            {m && <ApiChip fit={i.apiFit} api={m.api} list={s.interfaces} />}
            {update && <span className="chip warn">v{update.version} available</span>}
            <Author repository={i.repository ?? m?.repository} />
          </div>
          <span className={`plugin-state tone-${st.tone}`}>{st.text}</span>
        </div>
        {!i.dev && setup && <Switch label={on ? "On" : "Off"} checked={on} onChange={(v) => setInterface(i.id, { enabled: v })} />}
      </div>
      {m?.description && <p className="plugin-desc">{m.description}</p>}
      {on && i.problem && <p className="small bad-text">{i.problem}</p>}
      <p className="small muted plugin-meta">
        {i.access === "control" ? <span className="warn-text">Control: can change anything</span> : <span title="It sees and plays, and changes nothing">Listen only</span>}
        {m?.access === "control" && i.access === "listen" && " (it asks for control)"}
        {" · "}
        {i.installed ? (
          webUrl(m?.homepage || i.repository || m?.repository) && (
            <a href={webUrl(m?.homepage || i.repository || m?.repository)} target="_blank" rel="noreferrer">
              {m?.homepage ? "Website" : "Source"}
            </a>
          )
        ) : (
          <span className="mono">{i.folder}</span>
        )}
      </p>
      <div className="row plugin-actions">
        {on && openAt(i) && (
          <a className="btn primary" href={openAt(i)!} target="_blank" rel="noreferrer">
            Open
          </a>
        )}
        {!i.dev && setup && (
          <label className="iface-access">
            <span className="small muted">Access</span>
            <select value={setup.access} onChange={(e) => setAccess(e.target.value as ApiAccess)}>
              <option value="listen">Listen</option>
              <option value="control">Control</option>
            </select>
          </label>
        )}
        {!i.dev && setup && (
          <span className="iface-access">
            <Switch label={`Also at /ui/${i.id}/`} checked={!!setup.underPath} onChange={setUnderPath} />
            <Info>On this interface&apos;s port as well as its own, so a reverse proxy only has to forward this one. {UNDER_PATH_WARNING}</Info>
          </span>
        )}
        {install ? (
          <span className="small muted install-stage" role="status">
            {STAGES[install.stage]}
          </span>
        ) : (
          update && (
            <button className="btn" onClick={() => installFromStore("interface", i.id)}>
              Update to v{update.version}
            </button>
          )
        )}
        <span className="spacer" />
        {!i.dev && (
          <button
            className="btn ghost small danger"
            disabled={!!install}
            onClick={async () => {
              const ask = i.installed
                ? { title: `Uninstall ${name}?`, question: "Its pages stop being served.", action: "Uninstall" }
                : { title: `Stop serving ${name}?`, question: `${i.folder} stays.`, action: "Remove" };
              if (await confirmed(ask)) removeInterface(i.id);
            }}
          >
            {i.installed ? "Uninstall" : "Remove"}
          </button>
        )}
      </div>
    </article>
  );
}

function AddFolder() {
  const [open, setOpen] = useState(false);
  const [path, setPath] = useState("");
  if (!open)
    return (
      <button className="btn ghost" onClick={() => setOpen(true)}>
        Add a folder…
      </button>
    );
  return (
    <form
      className="add-plugin"
      onSubmit={(e) => {
        e.preventDefault();
        if (path.trim()) addInterface(path.trim());
        setPath("");
        setOpen(false);
      }}
    >
      <div className="field wide">
        <label className="field-label" htmlFor="add-iface-path">
          Folder with an index.html
          <Info>On the recorder&apos;s computer. Its interface.json, if it has one, names it and says what access it needs. Edits show when its page is reloaded.</Info>
        </label>
        <input id="add-iface-path" className="mono" autoFocus value={path} placeholder="~/scanner-page" onChange={(e) => setPath(e.target.value)} />
      </div>
      <div className="row">
        <button className="btn primary" type="submit" disabled={!path.trim()}>
          Add
        </button>
        <button className="btn ghost" type="button" onClick={() => setOpen(false)}>
          Cancel
        </button>
      </div>
    </form>
  );
}

/** The ports: this interface's and every other's. */
function PortsPanel(props: { c: Config; list: InterfaceInfo[] }) {
  const { c, list } = props;
  const here = Number(location.port) || (location.protocol === "https:" ? 443 : 80);
  return (
    <section className="panel" aria-labelledby="ports-title">
      <header className="panel-head">
        <h2 id="ports-title">Ports</h2>
      </header>
      <p className="muted small plugins-intro">
        One site per port; changes move it at once
        <Info>Each interface is its own site, at this computer&apos;s address and its port. Open pages reconnect at the new port.</Info>
      </p>
      <div className="iface-ports" role="table">
        <div className="iface-ports-row" role="row">
          <span role="cell">
            <strong>Trunk Recorder Pro</strong> <span className="muted small">this interface</span>
          </span>
          <span role="cell">
            <PortInput id="" value={c.server.port} c={c} list={list} label="This interface's port" onSave={(p) => updateConfig((x) => void (x.server.port = p))} />
          </span>
          <span role="cell" className="small muted">
            {c.server.port !== here && location.port ? `From next restart (now ${here})` : "From next restart"}
          </span>
        </div>
        {list
          .filter((i) => !i.dev)
          .map((i) => {
            const setup = c.server.interfaces?.[i.id];
            if (!setup) return null;
            return (
              <div key={i.id} className="iface-ports-row" role="row">
                <span role="cell">
                  <strong>{i.manifest?.name ?? i.id}</strong>
                </span>
                <span role="cell">
                  <PortInput id={i.id} value={setup.port} c={c} list={list} label={`${i.manifest?.name ?? i.id}'s port`} onSave={(p) => setInterface(i.id, { port: p })} />
                </span>
                <span role="cell" className="small">
                  {!setup.enabled ? (
                    <span className="muted">Off</span>
                  ) : i.serving ? (
                    <a href={urlOf(i.port)} target="_blank" rel="noreferrer">
                      {urlOf(i.port)}
                    </a>
                  ) : (
                    <span className="bad-text">{i.problem ?? "Not served"}</span>
                  )}
                </span>
              </div>
            );
          })}
        <TlsRow c={c} />
        {c.server.tls && <HstsRow c={c} />}
        <HostnameRow c={c} />
      </div>
      <ListeningOn />
    </section>
  );
}

/** The address every port listens on this run, and who that lets connect directly. */
function ListeningOn() {
  const reach = useReach();
  if (!reach) return null;
  const who = reach.now.listen === "thisComputer" ? "this computer only" : reach.now.listen === "every" ? "every address" : "this address only";
  return (
    <p className="muted small">
      Listening on <code>{reach.now.address}</code>, {who}
      <Info>
        Other devices connect directly only when the recorder listens on every address (Setup → Access → <strong>Direct connections</strong>: Other devices too), and the ports are open in the firewall. A tunnel or proxy on
        this computer reaches them either way.
      </Info>
    </p>
  );
}

/** HTTPS on every port: the certificate's and key's files, saved once both are given (or both cleared). */
function TlsRow(props: { c: Config }) {
  const tls = props.c.server.tls;
  const [cert, setCert] = useState(tls?.cert ?? "");
  const [key, setKey] = useState(tls?.key ?? "");
  useEffect(() => {
    setCert(tls?.cert ?? "");
    setKey(tls?.key ?? "");
  }, [tls?.cert, tls?.key]);
  const half = !cert.trim() !== !key.trim();
  const save = () => {
    const [c, k] = [cert.trim(), key.trim()];
    if (half || (c === (tls?.cert ?? "") && k === (tls?.key ?? ""))) return;
    updateConfig((x) => void (x.server.tls = c ? { ...x.server.tls, cert: c, key: k } : undefined));
  };
  const input = (label: string, value: string, set: (v: string) => void, placeholder: string) => (
    <input
      className="mono"
      aria-label={label}
      aria-invalid={half && !value.trim()}
      value={value}
      placeholder={placeholder}
      onChange={(e) => set(e.target.value)}
      onBlur={save}
      onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
    />
  );
  return (
    <div className="iface-ports-row" role="row">
      <span role="cell">
        <strong>HTTPS</strong> <span className="muted small">every port</span>
        <Info>PEM files on the recorder&apos;s computer: tailscale cert, Let&apos;s Encrypt (fullchain.pem, privkey.pem) or mkcert. Renewals are picked up without a restart.</Info>
      </span>
      <span role="cell" className="iface-tls">
        {input("Certificate", cert, setCert, "cert.pem")}
        {input("Key", key, setKey, "key.pem")}
      </span>
      <span role="cell" className="small muted">
        {half ? <span className="bad-text">Needs both</span> : !tls ? "Off" : location.protocol === "https:" ? "On" : "From next restart"}
      </span>
    </div>
  );
}

/** HSTS (server.tls.hsts): browsers told to keep to HTTPS on this host name, every port of it. Off unless set. */
function HstsRow(props: { c: Config }) {
  const on = !!props.c.server.tls?.hsts;
  return (
    <div className="iface-ports-row" role="row">
      <span role="cell">
        <strong>HSTS</strong> <span className="muted small">a year</span>
        <Info>
          Browsers that have been here over HTTPS refuse plain HTTP to this host name for a year, every port of it: other programs&apos; plain HTTP pages on this computer&apos;s name stop opening too. Off
          leaves a typed http:// address open to a redirect.
        </Info>
      </span>
      <span role="cell">
        <Switch label={on ? "On" : "Off"} checked={on} onChange={(v) => updateConfig((x) => void (x.server.tls && (v ? (x.server.tls.hsts = true) : delete x.server.tls.hsts)))} />
      </span>
      <span role="cell" className="small muted">
        {on && (location.protocol === "https:" ? "Sent" : "Once HTTPS")}
      </span>
    </div>
  );
}

/** The name the recorder is reached by over HTTPS (server.hostname, a port after it when a proxy in front serves the dashboard elsewhere): passkeys there, and the URLs it logs. */
function HostnameRow(props: { c: Config }) {
  const saved = props.c.server.hostname ?? "";
  const [name, setName] = useState(saved);
  useEffect(() => setName(saved), [saved]);
  const save = () => {
    const n = name.trim();
    if (n !== saved) updateConfig((x) => void (x.server.hostname = n || undefined));
  };
  return (
    <div className="iface-ports-row" role="row">
      <span role="cell">
        <strong>Host name</strong> <span className="muted small">passkeys</span>
        <Info>
          The name the certificate is for (radio.tail1234.ts.net). Passkeys work there over HTTPS, and on localhost; never on an IP address. A port after it (radio.example.com:8443): where a proxy in front serves this
          page; none, 443 (or this port, served over HTTPS here).
        </Info>
      </span>
      <span role="cell" className="iface-tls">
        <input className="mono" aria-label="Host name" value={name} placeholder="radio.tail1234.ts.net" onChange={(e) => setName(e.target.value)} onBlur={save} onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()} />
      </span>
      <span role="cell" className="small muted">
        {!saved ? "None" : location.hostname === saved.toLowerCase().replace(/:\d+$/, "").replace(/\.$/, "") ? "This page" : "Set"}
      </span>
    </div>
  );
}

/** What the interface store says of an interface on this page. */
const INTERFACE_STORE: StoreWords = {
  title: "Find interfaces",
  searchHint: "player, wall, map…",
  empty: "The store has no interfaces yet.",
  warning: "Unreviewed. It may only listen until you give it control.",
  repoExample: "https://github.com/someone/trunkamp",
  template: "Must use the interface template's release workflow.",
};

/** One of the store's interfaces: Install / Update / Installed. */
function StoreListingCard(props: { l: InterfaceListing; installed?: InterfaceInfo; install?: InstallProgress }) {
  const { l, installed, install: going } = props;
  const have = installed?.manifest?.version;
  const go = async () => {
    if (!installed && l.access === "control" && !(await confirmed({ title: `${l.name} asks for control`, question: CONTROL_WARNING, action: "Install" }))) return;
    installFromStore("interface", l.id);
  };
  let action: React.ReactNode;
  if (going) action = <InstallStage install={going} />;
  else if (installed && !installed.installed) action = <span className="small muted">Your folder is {l.id}</span>;
  else if (l.unavailable) action = <span className="small muted">{l.unavailable}</span>;
  else if (installed && have && installed.reviewed && !newer(l.version, have)) action = <span className="chip ok">Installed{have !== l.version ? ` v${have}` : ""}</span>;
  else
    action = (
      <button className="btn primary" onClick={go}>
        {installed && have ? (installed.reviewed ? `Update to v${l.version}` : `Install the store's v${l.version}`) : "Install"}
      </button>
    );
  const chips = l.access === "control" && (
    <span className="chip warn" title={CONTROL_WARNING}>
      asks for control
    </span>
  );
  return <StoreCard l={l} icon={<IconWindow />} action={action} chips={chips} />;
}

function StoreSection(props: { list: InterfaceInfo[] }) {
  const installs = useApp().installs.interface;
  return <StorePanel kind="interface" words={INTERFACE_STORE} actions={<AddFolder />} card={(l) => <StoreListingCard key={l.id} l={l} installed={props.list.find((i) => i.id === l.id)} install={installs[l.id]} />} />;
}

/** Pages served elsewhere that may use this interface's API (with control; signing in on, an Admin token too). */
function OriginsPanel(props: { c: Config }) {
  const saved = props.c.server.allowedOrigins ?? [];
  const [origins, setOrigins] = useState(saved.join("\n"));
  useEffect(() => setOrigins(saved.join("\n")), [JSON.stringify(saved)]);
  return (
    <section className="panel" aria-labelledby="origins-title">
      <header className="panel-head">
        <h2 id="origins-title">Pages served elsewhere</h2>
      </header>
      <div className="field">
        <label className="field-label" htmlFor="ui-origins">
          Allowed origins ({props.c.server.auth?.enabled ? "control, with an Admin token" : "with control"})
          <Info>
            For a page served by something else, such as a dev server. One origin per line (scheme://host:port). <code>null</code>: a page opened from a file; <code>*</code>: any
            page — private networks only. An interface the recorder serves needs none of this.
          </Info>
        </label>
        <textarea
          id="ui-origins"
          className="mono"
          rows={2}
          value={origins}
          placeholder={"http://192.168.1.50:3000\nnull"}
          onChange={(e) => setOrigins(e.target.value)}
          onBlur={() =>
            updateConfig(
              (x) =>
                void (x.server.allowedOrigins = origins
                  .split(/[\s,]+/)
                  .map((o) => o.trim())
                  .filter(Boolean)),
            )
          }
        />
        <span className="field-hint">One per line, scheme://host:port</span>
      </div>
    </section>
  );
}

/** This recorder's interfaces, those on first. */
function sortedInterfaces(c: Config, list: InterfaceInfo[]): InterfaceInfo[] {
  const order = (i: InterfaceInfo) => Number(!!(i.dev || c.server.interfaces?.[i.id]?.enabled));
  return [...list].sort((a, b) => order(b) - order(a) || (a.manifest?.name ?? a.id).localeCompare(b.manifest?.name ?? b.id));
}

/** An installed interface as a tile: what it is, a look at it, and the way in. Changed in Setup. */
function InterfaceTile(props: { i: InterfaceInfo; c: Config }) {
  const { i, c } = props;
  const s = useApp();
  const on = i.dev || !!c.server.interfaces?.[i.id]?.enabled;
  const m = i.manifest;
  const name = m?.name ?? i.id;
  const st = stateOf(i, on);
  return (
    <article className={`iface-tile${on ? "" : " off"}`} aria-labelledby={`it-${i.id}`}>
      <header className="iface-tile-head">
        <div className="plugin-title">
          <strong id={`it-${i.id}`}>{name}</strong>
          <span className="small muted iface-tile-meta">
            {m && <span>v{m.version}</span>}
            <Author repository={i.repository ?? m?.repository} />
            <span className={i.access === "control" ? "warn-text" : ""}>{i.access === "control" ? "Control" : "Listen only"}</span>
            {m && <ApiChip fit={i.apiFit} api={m.api} list={s.interfaces} />}
          </span>
        </div>
        {on && openAt(i) ? (
          <a className="btn primary" href={openAt(i)!} target="_blank" rel="noreferrer">
            Open
          </a>
        ) : (
          <span className={`plugin-state tone-${st.tone}`}>{st.text}</span>
        )}
      </header>
      <Screenshots name={name} shots={(m?.screenshots ?? []).map((sh, k) => ({ src: `/interfaces/${encodeURIComponent(i.id)}/screenshots/${k}`, caption: sh.caption }))} />
      {m?.description && <p className="iface-tile-desc">{m.description}</p>}
      {on && i.problem && <p className="small bad-text">{i.problem}</p>}
    </article>
  );
}

/** The Interfaces page: the installed ones, to open. */
export function InterfacesPage() {
  const s = useApp();
  const c = s.config;
  const list = s.interfaces?.interfaces;
  if (!c || !list) return <p className="muted">Loading…</p>;
  const sorted = sortedInterfaces(c, list);
  return (
    <div className="page">
      <div className="row">
        <span className="muted">Pages for listeners: a player, a scanner wall</span>
        <span className="spacer" />
        <button className="btn ghost small" onClick={() => openSetup("interfaces", "settings")}>
          Settings
        </button>
        <button className="btn small" onClick={() => openSetup("interfaces", "install")}>
          Install more
        </button>
      </div>
      {sorted.length ? (
        <div className="iface-tiles">
          {sorted.map((i) => (
            <InterfaceTile key={i.id} i={i} c={c} />
          ))}
        </div>
      ) : (
        <p className="empty">No interfaces installed yet.</p>
      )}
    </div>
  );
}

/** Setup's Interfaces tab, in two halves: Settings (the ports, each interface, pages served elsewhere) and Install (the store, a folder of one's own). */
export function InterfaceSetupPanel(props: { half?: StoreTab }) {
  const s = useApp();
  const c = s.config;
  const list = s.interfaces?.interfaces;
  const half = props.half ?? s.storeTab.interfaces;
  if (!c || !list) return <p className="muted">Loading…</p>;
  const sorted = sortedInterfaces(c, list);
  return (
    <>
      <SubTabs
        label="Interfaces"
        value={half}
        onChange={(v) => setSetupTab("interfaces", v)}
        options={[
          { v: "settings", label: "Settings", count: sorted.length },
          { v: "install", label: "Install" },
        ]}
      />
      <div className="plugins-page in-setup">
        {half === "install" ? (
          <StoreSection list={list} />
        ) : (
          <>
            <PortsPanel c={c} list={sorted} />
            <section className="panel" aria-labelledby="ifaces-title">
              <header className="panel-head">
                <h2 id="ifaces-title">Interfaces</h2>
                <a className="small" href="/api/docs" target="_blank" rel="noreferrer">
                  Build your own
                </a>
              </header>
              <div className="stack">
                {sorted.map((i) => (
                  <InterfaceCard key={i.id} i={i} listing={s.stores.interface?.listings.find((l) => l.id === i.id)} install={s.installs.interface[i.id]} />
                ))}
                {sorted.length === 0 && (
                  <div className="set-empty">
                    No interfaces installed yet.{" "}
                    <button className="btn small" onClick={() => setSetupTab("interfaces", "install")}>
                      Find interfaces
                    </button>
                  </div>
                )}
              </div>
            </section>
            <OriginsPanel c={c} />
          </>
        )}
      </div>
    </>
  );
}
