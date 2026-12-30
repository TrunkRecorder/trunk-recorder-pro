// The recorder's update of itself on screen: the badge beside the version in the sidebar, the panel it opens (what's newer,
// installing it, or how to where this copy can't, and how that goes), the banner for what needs an answer or went wrong, and
// the screen in the app's place while the recorder starts again on another version. What it all goes by is in update.ts.

import { useEffect, useRef, useState } from "react";
import { can, installUpdate, isRecording, mayEdit, putUpdateAway, shallowEqual, useSelect } from "./controller.ts";
import { Modal } from "./Identify.tsx";
import { CopyButton } from "./inputs.tsx";
import { InstallStage } from "./StoreParts.tsx";
import type { UpdateState } from "./protocol.ts";
import { badge, going, lastSaid, leaving, waitingText, wordKey, type Newer, type Updating } from "./update.ts";

/** The newer release there is, and what the recorder last said of installing one. Drawn again only when either changes, not at every `host`. */
function useUpdate(): { newer: Newer | null; said: UpdateState | null } {
  const newer = useSelect((x) => x.host?.platform.update ?? null, (a, b) => a?.version === b?.version && a?.url === b?.url && shallowEqual(a?.install, b?.install));
  const said = useSelect((x) => x.update);
  return { newer, said: lastSaid(newer, said) };
}

/** Whether this browser may have the recorder install one: it can, and this isn't a view-only connection. */
const mayInstall = () => can("update") && mayEdit();

/** Beside the version: a newer release is out, or is being installed. */
export function UpdateBadge(props: { onOpen: () => void }) {
  const { newer, said } = useUpdate();
  const text = badge(newer, said);
  return text ? (
    <button className="badge update" onClick={props.onOpen} title={said ? "The recorder's update: how it's going" : "A newer release: how to update"}>
      {text}
    </button>
  ) : null;
}

export function UpdatePanel(props: { onClose: () => void }) {
  const { newer, said } = useUpdate();
  const s = useSelect((x) => ({ version: x.version, connected: x.connected, error: x.error, recording: isRecording(x.phase) }));
  // Asked, and not answered yet: by a word of the update, or an error (which says no more than that; it's this one's as nothing else was asked meanwhile).
  const [asked, setAsked] = useState<{ after: UpdateState | null } | null>(null);
  const unanswered = !!asked && asked.after === said;
  const close = useRef<HTMLButtonElement>(null);
  if (!newer && !said) return null;

  const able = mayInstall();
  const to = said?.version ?? newer?.version;
  const v = to ? `v${to}` : "the new version";
  const now = s.version ? `v${s.version}` : "the version before";
  const under = said && going(said.stage) ? said.stage : null;
  const ask = () => {
    setAsked({ after: said });
    installUpdate();
    // (The button goes; what's typed next, Escape say, is still the panel's.)
    close.current?.focus();
  };
  // (Seen here, so it isn't said again under the panel.)
  const done = () => {
    putUpdateAway();
    props.onClose();
  };
  const title = !said ? `${v} is available` : under ? `Updating to ${v}` : said.stage === "ready" ? `${v} is ready to install` : `The update to ${v} failed`;
  return (
    <Modal title={title} onClose={done}>
      {under ? (
        <p className="muted">{leaving(said) ? "Calls in progress are saved, then the recorder restarts." : `${s.recording ? "Recording goes on meanwhile. " : ""}You can close this: the update goes on.`}</p>
      ) : said?.stage === "ready" ? (
        <>
          <p>Before you go on:</p>
          <ul className="update-findings">
            {said.findings?.map((f) => <li key={f}>{f}</li>)}
          </ul>
        </>
      ) : (
        <>
          {said?.message && <p className="update-said">{said.message}</p>}
          <p className="muted">
            {s.version && `This recorder runs ${now}. `}
            {said
              ? ""
              : !able
                ? "Updating keeps your settings and recordings; recording stops while the recorder restarts."
                : `${v} is downloaded and checked${s.recording ? " while recording goes on, then the calls in progress are saved and" : ", then"} the recorder restarts on it. Your settings and recordings stay. If it doesn't work here, ${now} is put back.`}
          </p>
          {!able && newer?.install && <ByHand install={newer.install} />}
        </>
      )}
      {unanswered && s.error && (
        <p className="warn-text" role="alert">
          {s.error}
        </p>
      )}
      <div className="row update-row">
        {newer && (
          <a className="btn" href={newer.url} target="_blank" rel="noreferrer">
            {able || newer.install?.command ? "Release notes" : "Release notes and downloads"}
          </a>
        )}
        <span className="spacer" />
        {able && <InstallStage stage={under} />}
        <button className="btn ghost" onClick={done} autoFocus ref={close}>
          {said?.stage === "ready" ? "Not now" : "Close"}
        </button>
        {able && !under && (
          <button className="btn primary" onClick={ask} disabled={(unanswered && !s.error) || !s.connected}>
            {!said ? "Update now" : said.stage === "ready" ? "Update anyway" : "Try again"}
          </button>
        )}
      </div>
    </Modal>
  );
}

/** Why this copy doesn't update itself, and the command that does it, where there's one. */
function ByHand({ install }: { install: NonNullable<Newer["install"]> }) {
  return (
    <>
      {install.why && <p className="update-said">{install.why}</p>}
      {install.command && (
        <>
          <p>{install.kind === "container" ? "On the computer that runs Docker, in the folder with your docker-compose.yml:" : "In a terminal on the recorder's computer:"}</p>
          <div className="update-cmd">
            <pre>{install.command}</pre>
            <CopyButton text={install.command} />
          </div>
        </>
      )}
    </>
  );
}

/** An update that waits for a yes, or failed: until it's put away in this browser. */
export function UpdateBanner(props: { onOpen: () => void }) {
  const { said } = useUpdate();
  const away = useSelect((x) => !!x.update && x.updateSeen === wordKey(x.startedAt, x.update));
  if (!said || going(said.stage) || away) return null;
  const failed = said.stage === "failed";
  const v = said.version ? ` to v${said.version}` : "";
  return (
    <div className={`banner update-banner${failed ? " bad" : ""}`} role={failed ? "alert" : "status"}>
      <span className="update-said">
        {failed ? (
          <>
            <b>The update{v} failed.</b> {said.message}
          </>
        ) : (
          `The update${v} is ready, with something to know first.`
        )}
      </span>
      <span className="row">
        <button className="btn ghost small" onClick={props.onOpen}>
          {failed && mayInstall() ? "Try again…" : "Show"}
        </button>
        <button className="btn ghost small" onClick={putUpdateAway}>
          {failed ? "Dismiss" : "Not now"}
        </button>
      </span>
    </div>
  );
}

/** In the app's place while the recorder starts again on another version, till that greets this page. */
export function UpdatingScreen({ u }: { u: Updating }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);
  // (The page that was there is gone, and the focus with it: here it's read out.)
  const title = useRef<HTMLHeadingElement>(null);
  useEffect(() => title.current?.focus(), []);
  return (
    <div className="app">
      <div className="quit-screen">
        <span className="logo" aria-hidden="true" />
        <h1 tabIndex={-1} ref={title}>
          {u.here ? `v${u.to} is running` : u.to ? `Updating to v${u.to}` : "Updating the recorder"}
        </h1>
        <p className="muted" role="status">
          {waitingText(u, now)}
        </p>
      </div>
    </div>
  );
}
