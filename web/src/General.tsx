// Setup → General: the version running, and its updates (updates.check): how
// often GitHub is asked for the latest release, the latest as it last said,
// and in Docker the update agent, which installs it when asked
// (docs/install/docker.md). Nothing is installed unasked.

import { checkForUpdates, can, installUpdate, updateConfig, useSelect, web } from "./controller.ts";
import { Group, Section } from "./SetupLayout.tsx";
import { confirmed } from "./asking.ts";
import type { Config, UpdateAgent, UpdateCheck, UpdateStatus } from "./protocol.ts";

/** `updates.check`'s choices, as the dropdown says them. */
export const UPDATE_CHECKS: { value: UpdateCheck; label: string }[] = [
  { value: "daily", label: "Daily" },
  { value: "weekly", label: "Weekly" },
  { value: "monthly", label: "Monthly" },
  { value: "manual", label: "Manually" },
];

/** A time (Unix s) as the page says it: the day and the minute. */
const when = (t: number) => new Date(t * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

/** The arrow of a link that opens elsewhere. */
function External() {
  return (
    <svg className="ext-icon" viewBox="0 0 16 16" aria-hidden="true">
      <path d="M9 3h4v4M13 3 7 9M11 9.5V13H3V5h3.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
    </svg>
  );
}

export function GeneralTab(props: { c: Config }) {
  const s = useSelect((x) => ({ version: x.version, update: x.host?.platform.update ?? null, container: x.host?.platform.container ?? null }));
  return (
    <>
      <Section title="System">
        <section className="set-card">
          <Group title="Version" cols={1}>
            <div className="field wide">
              <span className="mono">{s.version ? `v${s.version}` : "—"}</span>
              {s.update?.agent?.image && <span className="field-hint">Docker image {s.update.agent.image}</span>}
            </div>
          </Group>
        </section>
      </Section>
      {/* (The browser build is the page itself: updated as the site is.) */}
      {!web && can("host") && <Updates c={props.c} update={s.update} docker={s.container === "docker"} />}
    </>
  );
}

function Updates(props: { c: Config; update: UpdateStatus | null; docker: boolean }) {
  const u = props.update;
  const check = props.c.updates?.check ?? "weekly";
  const agent = props.docker ? (u?.agent ?? null) : null;
  return (
    <Section title="Updates">
      <section className="set-card">
        <Group title="Check for updates" cols={1}>
          <div className="field wide">
            <div className="spread">
              <select className="spread-field" aria-label="Check for updates" value={check} onChange={(e) => updateConfig((x) => void (x.updates = { ...x.updates, check: e.target.value as UpdateCheck }))}>
                {UPDATE_CHECKS.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
              <button className="btn" disabled={u?.checking} onClick={checkForUpdates}>
                Check now
              </button>
            </div>
            <span className="field-hint">
              {u?.checking ? "Checking…" : u?.checkedAt ? `Last checked ${when(u.checkedAt)}` : "Not checked yet"}
              {u?.error && !u.checking && <span className="bad-text"> · {u.error}</span>}
            </span>
          </div>
        </Group>
        <Group title="Current release" cols={1}>
          <CurrentRelease update={u} agent={agent} />
        </Group>
        {props.docker && (
          <Group title="Update agent" cols={1}>
            <AgentRow agent={agent} />
          </Group>
        )}
      </section>
    </Section>
  );
}

function CurrentRelease(props: { update: UpdateStatus | null; agent: UpdateAgent | null }) {
  const u = props.update;
  const latest = u?.latest;
  if (!latest) return <p className="muted wide">{u?.checking ? "Checking…" : "Not known yet: Check now asks GitHub."}</p>;
  const agent = props.agent;
  // (Install update: with the agent running, and nothing in its way.)
  const canInstall = u.available && agent?.connected && !agent.blocked && !agent.installing;
  const install = async () => {
    if (await confirmed({ title: `Install v${latest.version}?`, question: "The update agent pulls the new image and makes the recorder's container again from it: the recorder stops for a minute or so, and records again by itself only if Record when the app starts is on (Setup → Recording).", action: "Install update", safe: true })) installUpdate();
  };
  return (
    <div className="field wide">
      <div className="spread">
        <span className="row">
          <span className="mono">v{latest.version}</span>
          {u.available && <span className="badge update">New</span>}
        </span>
        {u.available ? (
          <span className="row">
            <a className="btn" href={latest.url} target="_blank" rel="noreferrer">
              Release notes
              <External />
            </a>
            {agent?.connected && (
              <button className="btn primary" disabled={!canInstall} title={agent.blocked ?? agent.installing ?? undefined} onClick={() => void install()}>
                Install update
              </button>
            )}
          </span>
        ) : (
          <span className="up-to-date">You are up to date!</span>
        )}
      </div>
      {latest.publishedAt && <span className="field-hint">Released {new Date(latest.publishedAt * 1000).toLocaleDateString(undefined, { dateStyle: "long" })}</span>}
      {agent?.installing && <span className="field-hint">{agent.installing}…</span>}
      {u.available && agent?.blocked && <span className="field-hint bad-text">{agent.blocked}</span>}
    </div>
  );
}

function AgentRow(props: { agent: UpdateAgent | null }) {
  const a = props.agent;
  const last = a?.last && (
    <span className={`field-hint${a.last.ok ? "" : " bad-text"}`}>
      {a.last.message} ({when(a.last.at)})
    </span>
  );
  if (a?.connected) {
    return (
      <div className="field wide">
        <span className="row">
          <span className="dot dot-ok" aria-hidden="true" />
          Update agent connected
        </span>
        {last}
      </div>
    );
  }
  return (
    <div className="field wide">
      <p className="agent-explain">
        The update agent isn&apos;t running, so updates are installed by hand. To install them from here, run the agent beside this container: it pulls the new image and
        makes the recorder&apos;s container again from it.
      </p>
      <ol className="agent-steps">
        <li>
          Add the <code>trunk-pro-update-agent</code> service to your <code>docker-compose.yml</code> (the repository&apos;s has it), with the Docker socket and{" "}
          <code>./data</code> mounted.
        </li>
        <li>
          Run <code>docker compose --profile update-agent up -d</code>.
        </li>
      </ol>
      <a className="ext-link" href="https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/install/docker.md#updates" target="_blank" rel="noreferrer">
        How to set up the update agent
        <External />
      </a>
      {last}
    </div>
  );
}
