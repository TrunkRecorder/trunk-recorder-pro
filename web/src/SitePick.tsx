// Which of a system's sites to go by: what Listen plays, what a control
// channel log shows.

import type { ReactNode } from "react";
import { Info } from "./charts.tsx";

/**
 * All of a system's sites, or those picked (by id; none: all). Every one picked is all again.
 * `label`: what they're picked for; `children`: the longer why. A site not saved yet (no id) can't be picked.
 */
export function SitePick({ sites, picked, onPick, label, children }: { sites: { id?: number; name: string }[]; picked: number[]; onPick: (ids: number[]) => void; label: string; children: ReactNode }) {
  const ids = sites.flatMap((x) => x.id ?? []);
  const toggle = (id: number) => {
    const next = picked.includes(id) ? picked.filter((x) => x !== id) : [...picked, id];
    onPick(next.length === ids.length ? [] : next);
  };
  return (
    <div className="site-pick" role="group" aria-label={label}>
      <span className="muted small">Sites</span>
      <button type="button" className={`chip tick${picked.length ? "" : " on"}`} aria-pressed={!picked.length} onClick={() => onPick([])}>
        All
      </button>
      {sites.map((x, i) => {
        const on = x.id !== undefined && picked.includes(x.id);
        return (
          <button type="button" key={x.id ?? `new${i}`} className={`chip tick${on ? " on" : ""}`} aria-pressed={on} disabled={x.id === undefined} onClick={() => toggle(x.id!)}>
            {x.name}
          </button>
        );
      })}
      <Info label="Sites">{children}</Info>
    </div>
  );
}
