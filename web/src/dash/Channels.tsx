// The channels the recorder listens to now (rfDetail's, decodeDetail's), as the RF page lists a
// source's and the Decode page a system's: one table, so what a channel says reads the same on both.

import { placeText, systemColor } from "../config.ts";
import type { AppState } from "../controller.ts";
import { Clip, levelOf } from "../charts.tsx";
import { num, signed } from "../fmt.ts";
import { modeInfo } from "../modes.ts";
import type { ChannelSnapshot } from "../protocol.ts";
import { LiveTable } from "../scrollRow.tsx";
import { dashSystems, running, ZONES } from "./data.ts";

/** What a channel is: its kind; a conventional one, its mode and names. */
function channelWhat(c: ChannelSnapshot): string {
  if (!c.mode) return c.kind;
  return c.names?.length ? `${modeInfo(c.mode).short} · ${c.names.join(", ")}` : modeInfo(c.mode).short;
}

/** A channel's demodulation quality: the eye opening, or CQPSK's phase error. */
function quality(c: { quality: number | null; phaseErrDeg: number | null }): string {
  return c.quality !== null ? num(c.quality, 1) : c.phaseErrDeg !== null ? `${num(c.phaseErrDeg, 1)}°` : "—";
}

/** The sites a frequency's calls were on (a FreqRow's, an OutOfBandRow's), the latest heard first: a table's cell. */
export function SitesCell({ sites }: { sites: string[] }) {
  return <td className="small">{sites.length ? <Clip text={sites.join(", ")} /> : "—"}</td>;
}

/** `channels`, those `of` a source (each with its system, power and floor) or of a system, at the site shown (its calls and squelch);
 *  a source's say their site where a system among them has several. None until the recorder has sent them, and none
 *  while it isn't recording (the last it sent are of a run that's over). */
export function ChannelTable({ s, channels: sent, of, children }: { s: AppState; channels: ChannelSnapshot[] | undefined; of: "source" | "system"; children?: React.ReactNode }) {
  const channels = (running(s) && sent) || [];
  const empty = channels.length ? undefined : !running(s) ? "Not recording." : sent ? "No channels right now." : "Measuring…";
  const several = new Set(dashSystems(s).filter((x) => x.sites.length > 1).map((x) => x.name));
  const source = of === "source";
  const sited = source && channels.some((c) => several.has(c.system));
  // (Conventional channels: the open threshold each uses now, learned or set.)
  const squelch = !source && channels.some((c) => c.squelchDb !== undefined);
  return (
    <LiveTable empty={empty} note={children}>
      <table className="calls">
        <thead>
          <tr>
            <th>MHz</th>
            {source && <th>System</th>}
            {sited && <th>Site</th>}
            <th>What</th>
            {source && <th>Power</th>}
            {source && <th>Floor</th>}
            <th title="Power above the floor">SNR</th>
            {squelch && <th title="Opens at this many dB over the noise floor; auto: learned from what opened it">Squelch</th>}
            <th title="Carrier offset from nominal">Offset</th>
            <th title="Eye opening (10+ clean) or phase error (under 10° clean)">Quality</th>
            {!source && <th>Calls</th>}
          </tr>
        </thead>
        <tbody>
          {channels.map((c) => (
            <tr key={`${c.system}/${c.site ?? ""}/${c.freqHz}`}>
              <td className="mono">{placeText(c.freqHz)}</td>
              {source && (
                <td className="sys-name">
                  <span className="sys-dot" style={{ background: systemColor(s.config, c.system) }} />
                  {c.system}
                </td>
              )}
              {sited && <SitesCell sites={several.has(c.system) && c.site ? [c.site] : []} />}
              <td>{channelWhat(c)}</td>
              {source && <td className="mono">{num(c.powerDb)}</td>}
              {source && <td className="mono">{num(c.noiseDb)}</td>}
              <td className="mono">
                <span className={`snr ${levelOf(c.snrDb, ZONES.snr) ?? ""}`}>{num(c.snrDb, 0)} dB</span>
              </td>
              {squelch && (
                <td className="mono">
                  {c.squelchDb !== undefined ? `${num(c.squelchDb, 0)} dB` : "—"}
                  {c.squelchAuto && <span className="muted small"> auto</span>}
                </td>
              )}
              <td className="mono">{c.offsetHz !== null ? `${signed(c.offsetHz, 0)} Hz` : "—"}</td>
              <td className="mono">{quality(c)}</td>
              {!source && <td className="mono">{c.calls || ""}</td>}
            </tr>
          ))}
        </tbody>
      </table>
    </LiveTable>
  );
}
