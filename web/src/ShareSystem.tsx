// A system's "Share in the Directory" switch (Setup → Systems → Basics):
// while it records, the recorder shares what it hears of the system with
// the directory at trunkrecorder.pro/directory, again as it hears new
// talkgroups or voice channels (at most hourly; daily otherwise). The
// engine does the sharing (crates/trunk-app share.rs); this shows how it went.

import { useState } from "react";
import type { Config, ShareStatus, System } from "./protocol.ts";
import { hasCallSign, trpBase, kindLabel } from "./config.ts";
import { mayEdit, shareNow, siteFrequencies, snapshot, updateConfig, useApp } from "./controller.ts";
import { Fig, Info } from "./charts.tsx";
import { ago, dur } from "./fmt.ts";
import { IdentifyDialog } from "./Identify.tsx";
import { Toggle } from "./inputs.tsx";
import { SYSTEM_KINDS } from "./systemKinds.gen.ts";

/** Protocols the directory takes shares of. */

/** The directory's page for a system, on the API base the config names. */
export function directoryUrl(c: Config, id: string): string {
  return `${trpBase(c)}/directory/systems/${encodeURIComponent(id)}`;
}

export function ShareSystem(props: { c: Config; i: number }) {
  const { c, i } = props;
  const sys = c.systems[i];
  const app = useApp();
  const [identifying, setIdentifying] = useState(false);
  const [noCallSign, setNoCallSign] = useState(false);
  const can = SYSTEM_KINDS[sys.type].shareable;
  const status = app.status?.systems.find((y) => y.shortName === sys.shortName)?.share ?? null;
  const set = (on: boolean) =>
    updateConfig((x) => {
      if (on) x.systems[i].share = true;
      else delete x.systems[i].share;
    });
  const turnOn = () => set(true);
  const freqs = siteFrequencies(sys.sites).map((x) => x.freqHz);
  return (
    <div className="field wide share-system">
      <div className="row share-toggle">
      <Toggle
        label="Share in the Directory"
        checked={!!sys.share && can}
        disabled={!can}
        onChange={(v) => {
          setNoCallSign(false);
          if (!v) return set(false);
          // Sharing needs an FCC call sign (for now): without one, Identify first; on only if it finds one.
          if (hasCallSign(sys.fcc)) turnOn();
          else setIdentifying(true);
        }}
        hint={can ? "Sites, channels, talkgroups and their names" : `Not for ${SYSTEM_KINDS[sys.type].label} yet`}
      />
      {can && (
        // (Beside the switch, not in its label: a click on it would flip the switch.)
        <Info>
          Its sites, the names you gave them, channels, the talkgroups it hears (numbers, how often, encrypted or not) and your talkgroup list's names go to the
          directory at trunkrecorder.pro, where anyone can see them. Not radio names, keys or where you are. It shares once it has decoded the system for a few minutes while recording, then at most hourly as it hears new talkgroups or voice
          channels (daily otherwise). Shares carry an anonymous ID for this install, nothing else about you. Sharing needs an FCC call sign.
        </Info>
      )}
      </div>
      {identifying && (
        <IdentifyDialog
          target={{ kind: "system", index: i }}
          what={sys.name || sys.shortName}
          freqs={freqs}
          fcc={sys.fcc}
          intro={
            <p className="small">
              Sharing needs an FCC call sign <Info>So the directory knows which licensed system it is. Share turns on once a call sign is kept.</Info>
            </p>
          }
          onClose={() => {
            setIdentifying(false);
            // What Identify kept is in the config already.
            if (hasCallSign(snapshot().config?.systems[i]?.fcc)) turnOn();
            else setNoCallSign(true);
          }}
        />
      )}
      {noCallSign && !sys.share && (
        <p className="small share-explain">
          {freqs.length ? (
            <>
              <span className="chip warn">No call sign</span> Share stays off{" "}
              <Info>A Motorola P25 system's call sign is often heard on the air while recording; or try Identify farther out.</Info>
            </>
          ) : (
            <>
              <span className="chip warn">No control channels</span> Identify needs them
            </>
          )}
        </p>
      )}
      {sys.share && can && (
        <Toggle
          label="Share site names"
          hint="The names in Sites, below"
          checked={sys.shareSiteNames !== false}
          onChange={(v) =>
            updateConfig((x) => {
              if (v) delete x.systems[i].shareSiteNames;
              else x.systems[i].shareSiteNames = false;
            })
          }
        />
      )}
      {sys.share && can && (
        <Toggle
          label="Share talkgroup names"
          hint="Talkgroups list, and the system's name"
          checked={sys.shareTalkgroups !== false}
          onChange={(v) =>
            updateConfig((x) => {
              if (v) delete x.systems[i].shareTalkgroups;
              else x.systems[i].shareTalkgroups = false;
            })
          }
        />
      )}
      {sys.share && can && <ShareLine c={c} sys={sys} status={status} />}
    </div>
  );
}

function ShareLine(props: { c: Config; sys: System; status: ShareStatus | null }) {
  const { c, sys, status } = props;
  const id = sys.id;
  const last = status?.lastShared;
  const link = sys.directory?.id && (
    <a href={directoryUrl(c, sys.directory.id)} target="_blank" rel="noreferrer">
      Directory ↗
    </a>
  );
  if (!hasCallSign(sys.fcc) || status?.state === "needsCallSign")
    return (
      <p className="small share-status error">
        <span className="chip bad">Not shared</span> Needs a call sign: try Identify
      </p>
    );
  if (status?.state === "error")
    return (
      <p className="small share-status error">
        <span className="chip bad">Not shared</span> {status.error ?? ""}{" "}
        {status.retryS == null ? (
          "Trying again…"
        ) : (
          <>
            Retry in <Fig v={dur(status.retryS - Date.now() / 1000)} />{" "}
            {mayEdit() && id !== undefined && (
              <button type="button" className="btn ghost small" onClick={() => shareNow(id)}>
                Try now
              </button>
            )}
          </>
        )}
        {link && <> · {link}</>}
      </p>
    );
  return (
    <p className="small muted share-status">
      {last ? (
        <>
          Shared <Fig v={ago(last / 1000)} />
        </>
      ) : status?.state === "waiting" ? (
        "First share after a few minutes"
      ) : (
        "Shares while recording"
      )}
      {link && <> · {link}</>}
    </p>
  );
}
