// Which conventional system channels go to: the picker Discovered's Add and Setup's Move share, and Move's dialog.
// Where they go when it isn't said is the recorder's rule (rules.ts channelHome).

import { useState } from "react";
import { Confirm } from "./Confirm.tsx";
import { formatMhz } from "./config.ts";
import { moveChannels, withShared } from "./controller.ts";
import { channelHome, channelsFit, channelsMissed, sameChannel, type ChannelsTo } from "./rules.ts";
import type { Channel, Config } from "./protocol.ts";

/** What a destination is called. */
export const channelsToName = (c: Config, to: ChannelsTo): string => (to === "new" ? "a new system" : c.conventional[to].shortName);

/** A new system, or one there is (not `from`, nor one read from a channel file); undefined: where they belong, as `auto` says. */
export function ChannelsToSelect(props: { label: string; c: Config; from?: number; value: ChannelsTo | undefined; auto: string; rows?: Channel[]; onChange: (to: ChannelsTo | undefined) => void }) {
  const { c, rows } = props;
  const systems = c.conventional.map((v, k) => ({ v, k })).filter((x) => x.k !== props.from && !x.v.channelFile);
  return (
    <label className="row channels-to">
      <span>{props.label}</span>
      <select value={props.value ?? ""} onChange={(e) => props.onChange(e.target.value === "" ? undefined : e.target.value === "new" ? "new" : Number(e.target.value))}>
        <option value="">{props.auto}</option>
        <option value="new">New system</option>
        {systems.length > 0 && (
          <optgroup label="Existing system">
            {systems.map(({ v, k }) => (
              <option key={k} value={k}>
                {[v.shortName, v.name?.trim(), rows?.length && !channelsFit(c, k, rows) && "too far apart for the radios"].filter(Boolean).join(" · ")}
              </option>
            ))}
          </optgroup>
        )}
      </select>
    </label>
  );
}

/** Moving channels out of conventional system `k`: `start` ticked, or (none) those its radios can't receive with the rest. */
export function MoveChannels(props: { c: Config; k: number; start?: number; onClose: () => void }) {
  const { c, k } = props;
  const all = c.conventional[k].channels;
  const [ticked, setTicked] = useState<number[]>(() => {
    const out = props.start === undefined ? channelsMissed(c, k) : [];
    return all.flatMap((x, i) => ((props.start === undefined ? out.includes(x.freqHz) : sameChannel(x, all[props.start])) ? [i] : []));
  });
  const [picked, setPicked] = useState<ChannelsTo | undefined>();
  // A frequency's rows go together: one line for them.
  const lines = all.map((ch, i) => ({ ch, i })).filter(({ ch, i }) => all.findIndex((y) => sameChannel(y, ch)) === i);
  const rows = ticked.flatMap((i) => all[i] ?? []);
  const to = picked ?? channelHome(c, rows, k);
  const toggle = (ch: Channel, on: boolean) => {
    const its = withShared(all, [ch]).map((x) => all.indexOf(x));
    setTicked((t) => (on ? [...t, ...its] : t.filter((i) => !its.includes(i))));
  };
  return (
    <Confirm
      title={`Move channels from ${c.conventional[k].shortName}`}
      action="Move"
      safe
      disabled={!rows.length}
      onYes={() => {
        moveChannels(k, ticked, to);
        props.onClose();
      }}
      onClose={props.onClose}
    >
      <ul className="move-channels">
        {lines.map(({ ch, i }) => {
          const names = [...new Set(withShared(all, [ch]).map((x) => x.name).filter(Boolean))].join(", ");
          return (
            <li key={i}>
              <label className="row">
                <input type="checkbox" checked={ticked.includes(i)} onChange={(e) => toggle(ch, e.target.checked)} />
                <span className="mono">{ch.freqHz > 0 ? formatMhz(ch.freqHz) : "Stream"}</span>
                <span className="muted">{names}</span>
              </label>
            </li>
          );
        })}
      </ul>
      <ChannelsToSelect label="To" c={c} from={k} value={picked} rows={rows} auto={rows.length ? `Automatic: ${channelsToName(c, channelHome(c, rows, k))}` : "Automatic"} onChange={setPicked} />
    </Confirm>
  );
}
