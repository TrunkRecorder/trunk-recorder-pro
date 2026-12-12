// How a saved call came in, drawn the same wherever a call is listed: its figures, and when it was
// heard on several sites, each site's copy and what became of it (why the one kept was kept).
import { Fig, Figs, Meter } from "../charts.tsx";
import { useSelect } from "../controller.ts";
import type { CallCopy, CallEntry } from "../protocol.ts";
import { sourceIndex, sourceTitle } from "../config.ts";
import { fateLabel } from "../rules.ts";
import { sourceName } from "./data.ts";
import { TableWrap } from "../scrollRow.tsx";

const secs = (ms: number) => (ms / 1000).toFixed(1);
const db = (v: number | null | undefined) => (v == null ? "—" : v.toFixed(0));
/** A share of clean audio, as levels: under 90 % a warning, under 70 % bad. */
const cleanLevel = (pct: number | null | undefined) => (pct == null ? undefined : pct < 70 ? "bad" : pct < 90 ? "warn" : undefined);

/** What a copy says of a radio it can't name: removed from Setup since, or a call saved before copies named theirs by id. */
export const RADIO_GONE = "Radio not known";

/** The radio a copy was recorded on, by its id, as the dashboard calls it (as Setup does, while it isn't running). */
function useRadio(): (id: number | undefined) => string {
  const s = useSelect((x) => ({ sources: x.sources, config: x.config }));
  return (id) => {
    const src = id ? s.sources?.find((x) => x.id === id) : undefined;
    if (src) return sourceName(s, src);
    const k = id && s.config ? sourceIndex(s.config, id) : -1;
    return k >= 0 ? sourceTitle(s.config!, k) : RADIO_GONE;
  };
}

/** What became of a copy, as a chip: kept (and why), a duplicate, or not saved. */
function FateChip({ c }: { c: CallCopy }) {
  if (c.not_saved) return <span className="badge-kind fate-lost">{fateLabel("notSaved", c.not_saved)}</span>;
  if (!c.fate) return null;
  const kept = c.fate !== "duplicate";
  return <span className={`badge-kind ${kept ? "fate-kept" : "fate-dup"}`}>{kept ? `Kept · ${fateLabel("copy", c.fate)}` : fateLabel("copy", c.fate)}</span>;
}

/** Each site's copy: its clean audio against the longest copy's audio, its errors and levels, and its fate. */
function Copies({ copies }: { copies: CallCopy[] }) {
  const radio = useRadio();
  const longest = Math.max(1, ...copies.map((c) => c.audio_ms));
  return (
    <TableWrap>
      <table className="calls call-copies">
        <thead>
          <tr>
            <th>Site</th>
            <th>Clean audio</th>
            <th>Errors</th>
            <th>Signal</th>
            <th>SNR</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {copies.map((c, i) => (
            <tr key={`${c.site_id ?? 0}-${i}`}>
              <td>
                {c.site || "—"}
                {c.preferred && <span className="badge-kind">Preferred</span>}
                <div className="muted small">{radio(c.source_id)}</div>
              </td>
              <td className="copy-clean" title={`${secs(c.clean_ms)} of ${secs(c.audio_ms)} s clean`}>
                <Meter value={c.clean_ms} max={longest} zones={[longest * 0.9, longest * 0.7]} invert label="Clean audio" />
                <Fig v={secs(c.clean_ms)} u="s" />
              </td>
              <td className="mono" title={`${c.bad_frames} of ${c.frames} frames too damaged to play`}>
                {c.frames ? c.error_count : "—"}
              </td>
              <td className="mono">{db(c.signal)}</td>
              <td className="mono">{db(c.snr)}</td>
              <td>
                <FateChip c={c} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </TableWrap>
  );
}

/**
 * A call's reception, folded under a one-line summary (how clean, from how many sites): opened, its
 * levels, how it ended and the radio it came in on, then (several sites) each site's copy.
 */
export function CallQuality({ call }: { call: CallEntry }) {
  const r = call.record;
  const copies = r.copies ?? [];
  const kept = copies[0];
  const radio = useRadio();
  const pct = r.clean_voice_pct;
  return (
    <details className="call-quality">
      <summary>
        {pct != null ? <Fig v={pct.toFixed(0)} u="% clean" level={cleanLevel(pct)} /> : <span className="muted small">Analog</span>}
        {copies.length > 1 && (
          <>
            <Fig v={copies.length} u="sites" />
            {kept && <FateChip c={kept} />}
          </>
        )}
      </summary>
      <Figs
        inline
        items={[
          { k: "Signal", v: db(r.signal), u: "dB" },
          { k: "SNR", v: db(r.snr), u: "dB" },
          !!r.end_reason && { k: "Ended", v: fateLabel("callEnd", r.end_reason) },
          { k: "Radio", v: radio(kept?.source_id) },
        ]}
      />
      {copies.length > 1 && <Copies copies={copies} />}
    </details>
  );
}
