// RadioReference (#138): sign in with your own premium login, then link a system to its
// RadioReference page and take its names. A trunked system of any kind takes its talkgroups
// (merged: what you typed or loaded stays) and its sites' names; a conventional one, the channels
// of the subcategories you give. A trunked system can be added from RadioReference too
// (RadioReferenceAdd: its sites and talkgroups, shown first by the import dialog). The recorder
// asks RadioReference (it has no CORS); the login stays on the recorder, which tells the page
// only whose it is.

import { useState } from "react";
import type { Conventional, RadioReferencePreview, RadioReferenceStatus, RadioReferenceUpdated, System } from "./protocol.ts";
import {
  radioReferenceChannels,
  radioReferenceFind,
  radioReferencePreview,
  radioReferenceSignIn,
  radioReferenceSignOut,
  radioReferenceSystem,
  radioReferenceUpdate,
  updateConfig,
  useApp,
} from "./controller.ts";
import type { RadioReferenceFoundSystem, RowChange, Talkgroup } from "./protocol.ts";
import { Group } from "./SetupLayout.tsx";
import { Info } from "./charts.tsx";
import { ago } from "./fmt.ts";
import { Toggle } from "./inputs.tsx";
import { Modal } from "./Identify.tsx";
import { openRadioReference } from "./directoryImport.tsx";

const RR = "https://www.radioreference.com";

/** A trunked system's RadioReference page. */
export const systemPage = (sid: number) => `${RR}/db/sid/${sid}`;
/** A subcategory's RadioReference page. */
export const subcatPage = (scid: number) => `${RR}/db/subcat/${scid}`;

/** The RadioReference number in `text`: a number, or a page address naming one (`/db/sid/6999`, `sid=6999`; `subcat` for a subcategory). */
export function rrNumber(text: string, kind: "sid" | "subcat"): number | null {
  const t = text.trim();
  if (/^\d+$/.test(t)) return Number(t) || null;
  const m = new RegExp(`(?:/${kind}/|[?&]${kind === "sid" ? "sid" : "(?:scid|subcat)"}=)(\\d+)`, "i").exec(t);
  return m ? Number(m[1]) || null : null;
}

/** Each RadioReference number in `text` (several, by commas, spaces or lines): subcategories. */
export function rrNumbers(text: string, kind: "sid" | "subcat"): number[] {
  const out = text
    .split(/[\s,]+/)
    .map((x) => rrNumber(x, kind))
    .filter((x): x is number => x !== null);
  return [...new Set(out)];
}

/** What an update did, in a few words ("212 added · 3 yours kept"). */
export function updatedLine(u: Pick<RadioReferenceUpdated, "merged" | "sitesNamed"> & Partial<RadioReferenceUpdated>, what: "talkgroups" | "channels"): string {
  if (u.error) return u.error;
  const m = u.merged;
  const parts = [
    m.added ? `${m.added} added` : "",
    m.updated ? `${m.updated} renamed` : "",
    m.kept ? `${m.kept} yours kept` : "",
    m.removed ? `${m.removed} removed` : "",
    u.sitesNamed ? `${u.sitesNamed} site${u.sitesNamed === 1 ? "" : "s"} named` : "",
  ].filter(Boolean);
  return parts.length ? parts.join(" · ") : `No ${what} changed`;
}

/** The RadioReference account: whose login the recorder keeps (with Sign out), or a form to sign in. */
export function RadioReferenceAccount(props: { rr: RadioReferenceStatus }) {
  const { rr } = props;
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [appKey, setAppKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (rr.account) {
    return (
      <div className="rr-account">
        <span className="chip ok">RadioReference</span> <b>{rr.account.username}</b>
        {rr.account.premiumUntil && <span className="muted small"> · premium until {rr.account.premiumUntil}</span>}{" "}
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={async () => {
            setBusy(true);
            setError(await radioReferenceSignOut());
            setBusy(false);
          }}
        >
          Sign out
        </button>
        {error && <p className="small error">{error}</p>}
      </div>
    );
  }
  const submit = async () => {
    setBusy(true);
    setError(null);
    const e = await radioReferenceSignIn(username, password, appKey);
    setBusy(false);
    setError(e);
    if (!e) setPassword("");
  };
  return (
    <form
      className="rr-sign-in"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <p className="small">
        Sign in to RadioReference{" "}
        <Info>
          Your own RadioReference premium login: the recorder asks RadioReference for your systems&apos; talkgroups, sites and channels with it. It&apos;s kept on this recorder
          (readable by it alone) and never shown again. Signing in once covers every system.
        </Info>
      </p>
      <div className="rr-fields">
        <input aria-label="RadioReference username" placeholder="Username" autoComplete="username" value={username} onChange={(e) => setUsername(e.target.value)} />
        <input aria-label="RadioReference password" placeholder="Password" type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} />
        {!rr.appKey && <input aria-label="RadioReference app key" placeholder="App key" value={appKey} onChange={(e) => setAppKey(e.target.value)} />}
        <button type="submit" className="btn small primary" disabled={busy || !username.trim() || !password || (!rr.appKey && !appKey.trim())}>
          {busy ? "Signing in…" : "Sign in"}
        </button>
      </div>
      {!rr.appKey && (
        <p className="small muted">
          This build has no RadioReference app key: give your own{" "}
          <a href="https://wiki.radioreference.com/index.php/API" target="_blank" rel="noreferrer">
            (RadioReference API ↗)
          </a>
        </p>
      )}
      <p className="small muted">
        Needs a{" "}
        <a href={`${RR}/premium/`} target="_blank" rel="noreferrer">
          premium subscription ↗
        </a>{" "}
        (Broadcastify feed providers get one)
      </p>
      {error && <p className="small error">{error}</p>}
    </form>
  );
}

/** A trunked system's System ID: heard on the air, else a site's expected one. */
function sysIdOf(sys: System, status: ReturnType<typeof useApp>["status"]): number | null {
  const heard = status?.systems.find((x) => x.shortName === sys.shortName)?.sites.find((x) => x.identity.sysId)?.identity.sysId;
  return heard ?? sys.sites.find((x) => x.expect.sysId)?.expect.sysId ?? null;
}

/** The last update's line, and when. */
function LastUpdate(props: { u: RadioReferenceUpdated | undefined; what: "talkgroups" | "channels" }) {
  const { u } = props;
  if (!u) return null;
  return (
    <p className={`small ${u.error ? "error" : "muted"}`}>
      {u.error ? "Not updated" : "Updated"} {ago(u.at)}: {updatedLine(u, props.what)}
    </p>
  );
}

const CHANGES: { change: RowChange["change"]; label: string }[] = [
  { change: "updated", label: "Renamed" },
  { change: "removed", label: "Removed" },
  { change: "kept", label: "Yours kept" },
  { change: "added", label: "Added" },
];
/** At most this many of one kind of change listed: a big system's first list is thousands. */
const CHANGES_SHOWN = 200;
const FIELDS: { k: "alphaTag" | "description" | "tag" | "category" | "mode"; label: string }[] = [
  { k: "alphaTag", label: "Name" },
  { k: "description", label: "Description" },
  { k: "tag", label: "Tag" },
  { k: "category", label: "Group" },
  { k: "mode", label: "Mode" },
];

/** What of a talkgroup changes ("Fire → Fire Disp"), a line a field: RadioReference's, for one kept, beside yours. */
export function changeLines(c: RowChange): string[] {
  const { was, theirs } = c;
  const name = (t: Talkgroup) => [t.alphaTag, t.description].filter(Boolean).join(" · ") || "no name";
  if (!was || !theirs) return [name((was ?? theirs)!)];
  return FIELDS.filter((f) => was[f.k] !== theirs[f.k]).map((f) =>
    c.change === "kept" ? `${f.label}: ${was[f.k] || "none"} (RadioReference: ${theirs[f.k] || "none"})` : `${f.label}: ${was[f.k] || "none"} → ${theirs[f.k] || "none"}`,
  );
}

/** What an update would do, before anything is saved: each talkgroup added, renamed, kept and removed, and the sites named. */
export function PreviewView(props: { p: RadioReferencePreview; linked: boolean; busy: boolean; onTake: () => void; onClose: () => void }) {
  const { p } = props;
  return (
    <Modal title={`${p.name || `RadioReference system ${p.sid}`}: what changes`} onClose={props.onClose}>
      <p className="small">
        <a href={systemPage(p.sid)} target="_blank" rel="noreferrer">
          RadioReference system {p.sid} ↗
        </a>
        {p.city && <span className="muted"> · {p.city}</span>}
      </p>
      <p>{updatedLine({ merged: p.merged, sitesNamed: p.sites.length }, "talkgroups")}</p>
      {p.sites.length > 0 && (
        <details>
          <summary>Sites named · {p.sites.length}</summary>
          <ul className="rr-changes">
            {p.sites.map((x) => (
              <li key={x.index}>
                {x.was || `Site ${x.index + 1}`} → {x.name}
              </li>
            ))}
          </ul>
        </details>
      )}
      {CHANGES.map(({ change, label }) => {
        const rows = p.changes.filter((c) => c.change === change);
        if (!rows.length) return null;
        return (
          <details key={change} open={change === "updated" || change === "removed"}>
            <summary>
              {label} · {rows.length}
            </summary>
            <ul className="rr-changes">
              {rows.slice(0, CHANGES_SHOWN).map((c) => {
                const n = (c.was ?? c.theirs)!.number;
                return (
                  <li key={n}>
                    <span className="mono">{n}</span> {changeLines(c).join(" · ")}
                  </li>
                );
              })}
              {rows.length > CHANGES_SHOWN && <li className="muted">and {rows.length - CHANGES_SHOWN} more</li>}
            </ul>
          </details>
        );
      })}
      <div className="row">
        <span className="spacer" />
        <button type="button" className="btn ghost" onClick={props.onClose}>
          Cancel
        </button>
        <button type="button" className="btn primary" disabled={props.busy} onClick={props.onTake}>
          {props.busy ? "Saving…" : props.linked ? "Update" : "Take talkgroups"}
        </button>
      </div>
    </Modal>
  );
}

/** A trunked system's RadioReference link, of any kind: its talkgroups and its sites' names taken from it. */
export function RadioReferenceTrunked(props: { sys: System; i: number }) {
  const { sys, i } = props;
  const s = useApp();
  const rr = s.radioReference;
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [found, setFound] = useState<RadioReferenceFoundSystem[] | null>(null);
  const [preview, setPreview] = useState<RadioReferencePreview | null>(null);
  if (!rr) return null;
  const link = sys.radioReference;
  const sysId = sysIdOf(sys, s.status);
  // (Shown first: nothing's saved until it's taken.)
  const show = async (sid: number) => {
    setBusy(true);
    setError(null);
    const r = await radioReferencePreview(sys.shortName, sid);
    setBusy(false);
    setPreview(r.preview);
    setError(r.preview ? null : (r.error ?? "RadioReference didn't give it."));
  };
  const pickSites = async (sid: number) => {
    setBusy(true);
    setError(null);
    const r = await radioReferenceSystem(sid);
    setBusy(false);
    const why = noSites(r);
    if (why) setError(why);
    else openRadioReference(r.system!);
  };
  const take = async (sid: number) => {
    setBusy(true);
    setError(null);
    const e = await radioReferenceUpdate(sys.shortName, sid);
    setBusy(false);
    setPreview(null);
    setError(e);
    if (!e) {
      setFound(null);
      setText("");
    }
  };
  const find = async () => {
    if (sysId === null) return;
    setBusy(true);
    setError(null);
    const r = await radioReferenceFind(sysId);
    setBusy(false);
    setFound(r.systems);
    setError(r.error ?? (r.systems.length ? null : `RadioReference has no system with System ID ${sysId.toString(16).toUpperCase()}`));
  };
  const typed = rrNumber(text, "sid");
  return (
    <Group title="RadioReference" hint={<>Talkgroups and site names <Info>Taken from its RadioReference page with your premium login. Talkgroups you typed in or loaded keep your names; RadioReference&apos;s are updated as it changes them. Sites you didn&apos;t name get RadioReference&apos;s names.</Info></>} cols={1}>
      <RadioReferenceAccount rr={rr} />
      {rr.account && link && (
        <div className="rr-link">
          <p className="small">
            <a href={systemPage(link.sid)} target="_blank" rel="noreferrer">
              RadioReference system {link.sid} ↗
            </a>{" "}
            <button type="button" className="btn small" disabled={busy} onClick={() => void show(link.sid)} title="Shows what changes first">
              {busy ? "Asking…" : "Update now"}
            </button>{" "}
            <button type="button" className="btn small" disabled={busy} onClick={() => void pickSites(link.sid)} title="Its sites on RadioReference: tick the ones to add">
              Add sites…
            </button>{" "}
            <button
              type="button"
              className="btn ghost small"
              onClick={() =>
                updateConfig((x) => {
                  delete x.systems[i].radioReference;
                })
              }
            >
              Unlink
            </button>
          </p>
          <LastUpdate u={rr.updates[sys.shortName]} what="talkgroups" />
          <Toggle
            label="Keep updated"
            hint="Once a day"
            checked={!!link.keepUpdated}
            onChange={(v) =>
              updateConfig((x) => {
                const l = x.systems[i].radioReference;
                if (!l) return;
                if (v) l.keepUpdated = true;
                else delete l.keepUpdated;
              })
            }
          />
        </div>
      )}
      {rr.account && !link && (
        <div className="rr-link">
          <div className="rr-fields">
            <input aria-label="RadioReference system" placeholder="Its RadioReference page, or sid" value={text} onChange={(e) => setText(e.target.value)} />
            <button type="button" className="btn small primary" disabled={busy || typed === null} onClick={() => typed !== null && void show(typed)} title="Shows what changes first">
              {busy ? "Asking…" : "Take talkgroups"}
            </button>
            {sysId !== null && (
              <button type="button" className="btn small" disabled={busy} onClick={() => void find()} title="Ask RadioReference for the systems with the System ID this one has">
                Find System ID {sysId.toString(16).toUpperCase()}
              </button>
            )}
          </div>
          {found && found.length > 0 && (
            <ul className="rr-found">
              {found.map((f) => (
                <li key={f.sid}>
                  <a href={systemPage(f.sid)} target="_blank" rel="noreferrer">
                    {f.name || `System ${f.sid}`}
                  </a>
                  {f.city && <span className="muted small"> · {f.city}</span>}{" "}
                  <button type="button" className="btn small" disabled={busy} onClick={() => void show(f.sid)}>
                    Take
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      {error && <p className="small error">{error}</p>}
      {preview && <PreviewView p={preview} linked={link?.sid === preview.sid} busy={busy} onTake={() => void take(preview.sid)} onClose={() => setPreview(null)} />}
    </Group>
  );
}

/** Why a RadioReference system's sites can't be picked from (null: they can). */
const noSites = (r: Awaited<ReturnType<typeof radioReferenceSystem>>): string | null =>
  !r.system ? (r.error ?? "RadioReference didn't give it.") : r.system.sites.some((x) => x.freqs.length) ? null : `RadioReference lists no sites with frequencies for system ${r.system.sid}.`;

/** A conventional system's RadioReference subcategories: their channels added to its own. */
export function RadioReferenceConventional(props: { v: Conventional; k: number }) {
  const { v, k } = props;
  const rr = useApp().radioReference;
  const link = v.radioReference;
  const [text, setText] = useState(link?.subcats.join(", ") ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!rr) return null;
  const subcats = rrNumbers(text, "subcat");
  const take = async (ids: number[]) => {
    setBusy(true);
    setError(null);
    const e = await radioReferenceChannels(v.shortName, ids);
    setBusy(false);
    setError(e);
  };
  return (
    <Group title="RadioReference" hint={<>Channels <Info>A county&apos;s or agency&apos;s channels on RadioReference, by subcategory (Fire Dispatch, Law …): added with their names, modes and tones. Channels already here stay as you have them.</Info></>} cols={1}>
      <RadioReferenceAccount rr={rr} />
      {rr.account && (
        <div className="rr-link">
          {v.channelFile ? (
            <p className="small muted">Its channels are a channel file&apos;s: unlink it to take RadioReference&apos;s here</p>
          ) : (
            <>
              <div className="rr-fields">
                <input aria-label="RadioReference subcategories" placeholder="Subcategory pages or numbers" value={text} onChange={(e) => setText(e.target.value)} />
                <button type="button" className="btn small primary" disabled={busy || !subcats.length} onClick={() => void take(subcats)}>
                  {busy ? "Taking…" : link ? "Update now" : "Take channels"}
                </button>
              </div>
              {link && (
                <p className="small">
                  {link.subcats.map((id) => (
                    <a key={id} href={subcatPage(id)} target="_blank" rel="noreferrer" className="chip">
                      {id} ↗
                    </a>
                  ))}{" "}
                  <button
                    type="button"
                    className="btn ghost small"
                    onClick={() =>
                      updateConfig((x) => {
                        delete x.conventional![k].radioReference;
                      })
                    }
                  >
                    Unlink
                  </button>
                </p>
              )}
              <LastUpdate u={rr.updates[v.shortName]} what="channels" />
              {link && (
                <Toggle
                  label="Keep updated"
                  hint="New channels, once a day"
                  checked={!!link.keepUpdated}
                  onChange={(on) =>
                    updateConfig((x) => {
                      const l = x.conventional![k].radioReference;
                      if (!l) return;
                      if (on) l.keepUpdated = true;
                      else delete l.keepUpdated;
                    })
                  }
                />
              )}
            </>
          )}
        </div>
      )}
      {error && <p className="small error">{error}</p>}
    </Group>
  );
}

/** A System ID as typed (hex, "0x" or not): null when it isn't one. */
export function sysIdTyped(text: string): number | null {
  const t = text.trim().replace(/^0x/i, "");
  return /^[0-9a-f]{1,4}$/i.test(t) ? parseInt(t, 16) || null : null;
}

/**
 * Add a trunked system from RadioReference: signed in, its page or sid (or found by its System
 * ID); the recorder asks RadioReference for it, and the import dialog shows it first (which
 * sites, near where, what to call it; updating a system you have instead).
 */
export function RadioReferenceAdd(props: { onClose: () => void }) {
  const rr = useApp().radioReference;
  const [text, setText] = useState("");
  const [sysIdText, setSysIdText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [found, setFound] = useState<RadioReferenceFoundSystem[] | null>(null);
  if (!rr) return null;
  const sid = rrNumber(text, "sid");
  const sysId = sysIdTyped(sysIdText);
  const get = async (n: number) => {
    setBusy(true);
    setError(null);
    const r = await radioReferenceSystem(n);
    setBusy(false);
    const why = noSites(r);
    if (why) return setError(why);
    props.onClose();
    openRadioReference(r.system!);
  };
  const find = async () => {
    if (sysId === null) return;
    setBusy(true);
    setError(null);
    const r = await radioReferenceFind(sysId);
    setBusy(false);
    setFound(r.systems);
    setError(r.error ?? (r.systems.length ? null : `RadioReference has no system with System ID ${sysId.toString(16).toUpperCase()}`));
  };
  return (
    <Modal title="Add a system from RadioReference" onClose={props.onClose}>
      <RadioReferenceAccount rr={rr} />
      {rr.account && (
        <div className="stack">
          <div className="rr-fields">
            <input aria-label="RadioReference system" placeholder="Its RadioReference page, or sid" value={text} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => e.key === "Enter" && sid !== null && void get(sid)} />
            <button type="button" className="btn small primary" disabled={busy || sid === null} onClick={() => sid !== null && void get(sid)}>
              {busy ? "Asking…" : "Get it"}
            </button>
          </div>
          <div className="rr-fields">
            <input aria-label="System ID" placeholder="Or its System ID (P25, SmartNet), hex" value={sysIdText} onChange={(e) => setSysIdText(e.target.value)} onKeyDown={(e) => e.key === "Enter" && void find()} />
            <button type="button" className="btn small" disabled={busy || sysId === null} onClick={() => void find()}>
              Find
            </button>
          </div>
          {found && found.length > 0 && (
            <ul className="rr-found">
              {found.map((f) => (
                <li key={f.sid}>
                  <a href={systemPage(f.sid)} target="_blank" rel="noreferrer">
                    {f.name || `System ${f.sid}`}
                  </a>
                  {f.city && <span className="muted small"> · {f.city}</span>}{" "}
                  <button type="button" className="btn small" disabled={busy} onClick={() => void get(f.sid)}>
                    Get it
                  </button>
                </li>
              ))}
            </ul>
          )}
          <p className="small muted">
            Its sites, control channels and talkgroups, linked to RadioReference <Info>Shown first: pick the sites near you and its short name, or update a system you already have. Its talkgroups keep RadioReference as where they came from, so Update now and Keep updated (its card) follow RadioReference&apos;s changes.</Info>
          </p>
        </div>
      )}
      {error && <p className="small error">{error}</p>}
      <div className="row">
        <span className="spacer" />
        <button className="btn ghost" onClick={props.onClose}>
          Cancel
        </button>
      </div>
    </Modal>
  );
}
