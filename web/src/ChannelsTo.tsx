// Which conventional system channels go to: the picker Discovered's Add and Setup's Move share, and Move's dialog.
// Where they go when it isn't said is the recorder's rule (rules.ts channelHome). What's picked is held by card key
// (cards.ts): the lists may change, in another browser, while it's picked.

import { useState } from "react";
import { Confirm } from "./Confirm.tsx";
import { chanKey, conventionalHeld, convKey, heldIn } from "./cards.ts";
import { formatMhz } from "./config.ts";
import { moveChannels, withShared } from "./controller.ts";
import { channelHome, channelsFit, channelsMissed, sameChannel, type ChannelsTo } from "./rules.ts";
import type { Channel, Config } from "./protocol.ts";

/** What a destination is called. */
export const channelsToName = (c: Config, to: ChannelsTo): string => (to === "new" ? "a new system" : c.conventional[to].shortName);

/** A new system, or one there is (not `from`, nor one read from a channel file), by card key; undefined: where they belong, as `auto` says. */
export function ChannelsToSelect(props: { label: string; c: Config; from?: number; value: string | undefined; auto: string; rows?: Channel[]; onChange: (to: string | undefined) => void }) {
  const { c, rows } = props;
  const systems = c.conventional.map((v, k) => ({ v, k })).filter((x) => x.k !== props.from && !x.v.channelFile);
  return (
    <label className="row channels-to">
      <span>{props.label}</span>
      <select value={props.value ?? ""} onChange={(e) => props.onChange(e.target.value || undefined)}>
        <option value="">{props.auto}</option>
        <option value="new">New system</option>
        {systems.length > 0 && (
          <optgroup label="Existing system">
            {systems.map(({ v, k }) => (
              <option key={convKey(v, k, c.conventional)} value={convKey(v, k, c.conventional)}>
                {[v.shortName, v.name?.trim(), rows?.length && !channelsFit(c, k, rows) && "too far apart for the radios"].filter(Boolean).join(" · ")}
              </option>
            ))}
          </optgroup>
        )}
      </select>
    </label>
  );
}

/** Moving channels out of conventional system `k`: row `start` (its card key) ticked, or (none) those its radios can't receive with the rest. */
export function MoveChannels(props: { c: Config; k: number; start?: string; onClose: () => void }) {
  const { c, k } = props;
  const conv = c.conventional[k];
  const all = conv.channels;
  const keyOf = (x: Channel) => chanKey(conv, x, all.indexOf(x));
  /** The rows ticked, by card key. */
  const [ticked, setTicked] = useState<string[]>(() => {
    if (props.start === undefined) {
      const out = channelsMissed(c, k);
      return all.filter((x) => out.includes(x.freqHz)).map(keyOf);
    }
    const one = heldIn(all, props.start);
    return one ? withShared(all, [one]).map(keyOf) : [];
  });
  const [picked, setPicked] = useState<string | undefined>();
  // A frequency's rows go together: one line for them.
  const lines = all.filter((ch, i) => all.findIndex((y) => sameChannel(y, ch)) === i);
  const rows = withShared(all, ticked.flatMap((x) => heldIn(all, x) ?? []));
  const toggle = (ch: Channel, on: boolean) => {
    const its = withShared(all, [ch]).map(keyOf);
    setTicked((t) => (on ? [...t, ...its] : t.filter((x) => !its.includes(x))));
  };
  return (
    <Confirm
      title={`Move channels from ${conv.shortName}`}
      action="Move"
      safe
      disabled={!rows.length}
      onYes={() => {
        moveChannels(convKey(conv, k, c.conventional), ticked, picked);
        props.onClose();
      }}
      onClose={props.onClose}
    >
      <ul className="move-channels">
        {lines.map((ch) => {
          const names = [...new Set(withShared(all, [ch]).map((x) => x.name).filter(Boolean))].join(", ");
          return (
            <li key={keyOf(ch)}>
              <label className="row">
                <input type="checkbox" checked={rows.includes(ch)} onChange={(e) => toggle(ch, e.target.checked)} />
                <span className="mono">{ch.freqHz > 0 ? formatMhz(ch.freqHz) : "Stream"}</span>
                <span className="muted">{names}</span>
              </label>
            </li>
          );
        })}
      </ul>
      <ChannelsToSelect label="To" c={c} from={k} value={conventionalHeld(c, picked) === undefined ? undefined : picked} rows={rows} auto={rows.length ? `Automatic: ${channelsToName(c, channelHome(c, rows, k))}` : "Automatic"} onChange={setPicked} />
    </Confirm>
  );
}
