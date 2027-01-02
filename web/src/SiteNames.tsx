// The names of the sites a system announces: on each neighbour (Decode, the
// survey), and all of a system's in its Setup card, where they're added,
// changed and removed. The rows and the directory's answers: siteNames.ts.
import { useState } from "react";
import { networkFields, siteAddress, SYSTEM_KINDS } from "./config.ts";
import { lookUpSiteNames, setNotice, systemIdentity, updateConfig, useApp } from "./controller.ts";
import { Info } from "./charts.tsx";
import { runningSites } from "./dash/data.ts";
import { ORIGIN_SHORT, originText } from "./origins.ts";
import { NumberInput, TextInput } from "./inputs.tsx";
import type { Config, SiteIdentity, SiteName } from "./protocol.ts";
import { canLookUp, forgetSiteName, setSiteName, SITE_NAME_MAX, siteNameRow } from "./siteNames.ts";
import { Group } from "./SetupLayout.tsx";

/** What a site is called, and where it is: "North Tower", "near Huntington, WV"; nothing when neither is known. */
export function SiteNameText({ row }: { row: SiteName | undefined }) {
  if (!row?.name && !row?.near) return null;
  return (
    <>
      {row.name && <b title={originText(row.origin)}>{row.name}</b>}
      {row.near && (
        <span className="muted" title="Its licensed tower, as the directory places it">
          near {row.near}
        </span>
      )}
    </>
  );
}

/** Asks the directory about these sites `shortName` announces. Nothing when it can't be asked of any. */
export function LookUpSites(props: { shortName: string; sites: { identity: SiteIdentity; freqHz?: number }[] }) {
  const [busy, setBusy] = useState(false);
  const sites = props.sites.filter((x) => canLookUp("p25", x.identity));
  if (!sites.length) return null;
  const ask = async () => {
    setBusy(true);
    try {
      const n = await lookUpSiteNames(props.shortName, sites);
      setNotice(n ? `The directory knows ${n} of ${sites.length} sites` : "The directory doesn't know these sites yet");
    } catch (e) {
      setNotice(`Couldn't ask the directory: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <button className="btn ghost small" disabled={busy} onClick={ask} title="Names and towns from trunkrecorder.pro, asked by WACN and System ID. Your names stay.">
      {busy ? "Looking up…" : "Look up names"}
    </button>
  );
}

/** Names one neighbour, where it's listed: a button, then a box. */
export function NameSite(props: { shortName: string; id: SiteIdentity; own: SiteIdentity; name: string | undefined }) {
  const [open, setOpen] = useState(false);
  if (!open)
    return (
      <button className="btn ghost small" onClick={() => setOpen(true)}>
        {props.name ? "Rename" : "Name"}
      </button>
    );
  const save = (name: string) => {
    updateConfig((c) => {
      const sys = c.systems.find((x) => x.shortName === props.shortName);
      if (sys) setSiteName(sys, props.id, name, props.own);
    });
  };
  return <TextInput className="site-name-box" autoFocus aria-label="Site name" maxLength={SITE_NAME_MAX} value={props.name ?? ""} placeholder="North Tower" onChange={save} onBlur={() => setOpen(false)} />;
}

/** Setup, a system's card: the names of the sites it isn't recorded from. */
export function NeighbourNames(props: { c: Config; i: number; foldKey: string }) {
  const sys = props.c.systems[props.i];
  const app = useApp();
  const own = systemIdentity(sys);
  const [draft, setDraft] = useState<SiteIdentity>({});
  const [name, setName] = useState("");
  const rows = sys.siteNames ?? [];
  // (Its network, its own unless another's is typed; then the site's number. A NAC isn't part of a neighbour's address.)
  const network = networkFields(sys.type);
  const fields = SYSTEM_KINDS[sys.type].siteLock.filter((f) => f.key === "rfss" || f.key === "site" || (network as string[]).includes(f.key));
  const heard = runningSites(app.status?.systems ?? []).filter((x) => x.shortName === sys.shortName).flatMap((x) => x.adjacent);
  const id: SiteIdentity = { ...Object.fromEntries(network.filter((f) => own[f] != null).map((f) => [f, own[f]])), ...draft };
  const ready = name.trim() !== "" && id.site != null && (sys.type !== "p25" || id.rfss != null);
  const edit = (fn: (x: Config["systems"][number]) => void) => updateConfig((c) => fn(c.systems[props.i]));
  const add = () => {
    edit((x) => setSiteName(x, id, name, own));
    setDraft({});
    setName("");
  };
  const known = ready && siteNameRow(sys, id, own)?.name;
  return (
    <Group
      title="Neighbour names"
      cols={1}
      hint={
        <>
          Sites you don&apos;t record{" "}
          <Info>
            What the neighbouring sites its control channels announce are called: on the Decode page, the RF page and the survey. A neighbour you add takes its name along. They stay
            on this recorder: sharing never sends them.
          </Info>
        </>
      }
      actions={<LookUpSites shortName={sys.shortName} sites={[...heard, ...rows.map((r) => ({ identity: { ...own, ...r.site } }))]} />}
      fold={{ key: props.foldKey, open: rows.length > 0 && rows.length <= 8, summary: <span className="muted small">{rows.length ? `${rows.length} named` : "None"}</span> }}
    >
      {rows.length > 0 && (
        <ul className="site-names">
          {rows.map((r) => (
            <li key={siteAddress(r.site, sys.type)} className="field">
              <span className="mono small">{siteAddress(r.site, sys.type)}</span>
              <TextInput aria-label={`Name of ${siteAddress(r.site, sys.type)}`} maxLength={SITE_NAME_MAX} value={r.name ?? ""} placeholder="No name" onChange={(v) => edit((x) => setSiteName(x, r.site, v, own))} />
              <span className="muted small">
                {r.near && `near ${r.near} `}
                {r.origin && r.origin.kind !== "edited" && <span className="chip" title={originText(r.origin)}>{ORIGIN_SHORT[r.origin.kind]}</span>}
              </span>
              <button className="btn ghost small" onClick={() => edit((x) => forgetSiteName(x, r.site, own))}>
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="row site-name-add">
        {fields.map((f) => (
          <label key={f.key} className="field">
            <span className="field-label">{f.label}</span>
            <NumberInput label={f.label} hex={f.hex} narrow value={id[f.key] ?? undefined} onChange={(v) => setDraft((d) => ({ ...d, [f.key]: v }))} onDraft={(v) => v !== undefined && setDraft((d) => ({ ...d, [f.key]: v }))} />
          </label>
        ))}
        <label className="field">
          <span className="field-label">Name</span>
          {/* (As it's typed, so Add is ready before the box is left.) */}
          <input type="text" maxLength={SITE_NAME_MAX} value={name} placeholder="North Tower" onChange={(e) => setName(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ready && add()} />
        </label>
        <button className="btn small" disabled={!ready} onClick={add}>
          {known ? "Rename" : "Add a name"}
        </button>
      </div>
    </Group>
  );
}
