// A newer release: what the sidebar's "v… available" badge opens. The version running and the new
// one, and how to install it here: in Docker the command to run on the host, else its downloads.
// Nothing is installed from here.

import { Modal } from "./Identify.tsx";
import { CopyButton } from "./inputs.tsx";

/** What makes the container again from the newest image (docs/install/docker.md, Everyday commands). */
const DOCKER_UPDATE = "docker compose pull && docker compose up -d";

export function UpdatePanel(props: { running: string; update: { version: string; url: string }; docker: boolean; onClose: () => void }) {
  const { update, docker } = props;
  return (
    <Modal title={`v${update.version} is available`} onClose={props.onClose}>
      <p className="muted">This recorder runs {props.running ? `v${props.running}` : "an older version"}. Updating keeps your settings and recordings; recording stops while the recorder restarts.</p>
      {docker && (
        <>
          <p>On the computer that runs Docker, in the folder with your docker-compose.yml:</p>
          <div className="update-cmd">
            <pre>{DOCKER_UPDATE}</pre>
            <CopyButton text={DOCKER_UPDATE} />
          </div>
        </>
      )}
      <div className="row">
        <a className="btn" href={update.url} target="_blank" rel="noreferrer">
          {docker ? "Release notes" : "Release notes and downloads"}
        </a>
        <span className="spacer" />
        <button className="btn ghost" onClick={props.onClose} autoFocus>
          Close
        </button>
      </div>
    </Modal>
  );
}
