// The setup page's layout, in three levels: a section (a heading over its
// cards), a card (one system, source or panel) and, inside a card, groups of
// related settings, each named on the left with what it is for.
// The rules for using them: docs/developer/ui-style.md.

import { useId, useRef, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";

/** A part of a setup tab: a heading, what it is for, its actions, then its cards. */
export function Section(props: { title: string; hint?: ReactNode; actions?: ReactNode; children: ReactNode; id?: string }) {
  return (
    <section className="set-section" id={props.id}>
      <header className="set-section-head">
        <div className="set-section-title">
          <h2>{props.title}</h2>
          {props.hint && <p>{props.hint}</p>}
        </div>
        {props.actions && <div className="row">{props.actions}</div>}
      </header>
      {props.children}
    </section>
  );
}

/**
 * Related settings in a card. `cols`: fields per row (toggles, hints and
 * wide fields take the whole row); `full`: the name above, the settings the
 * card's whole width (a table); `actions`: beside the name, a full group's
 * buttons or how it stands (a chip, its switch); `foot`: under the settings,
 * at the right, the button that adds to a list in them ("Add a site"). `fold`:
 * it folds to its name (a long list): remembered by `key`, as cards are;
 * open at first if `open`; `summary` says what is in it while folded (where
 * its settings would be).
 */
export function Group(props: {
  title: string;
  hint?: ReactNode;
  actions?: ReactNode;
  foot?: ReactNode;
  children: ReactNode;
  cols?: 1 | 2 | 3;
  full?: boolean;
  fold?: { key: string; open: boolean; summary?: ReactNode };
}) {
  const body = useId();
  const open = useOpen(props.fold?.key ?? "", props.fold?.open ?? true);
  return (
    <div className={`set-group${props.full ? " full" : ""}${open ? "" : " folded"}`} data-card={props.fold?.key} data-collapsed={props.fold && !open ? "true" : undefined}>
      <div className="set-group-head">
        <div>
          {props.fold ? (
            <button type="button" className="set-group-toggle" aria-expanded={open} aria-controls={body} onClick={() => setCardOpen(props.fold!.key, !open)}>
              <svg className="set-card-chevron" viewBox="0 0 16 16" aria-hidden="true">
                <path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              <h4>{props.title}</h4>
            </button>
          ) : (
            <h4>{props.title}</h4>
          )}
          {props.hint && <p>{props.hint}</p>}
        </div>
        {open && props.actions && <div className="row">{props.actions}</div>}
      </div>
      <div className={`set-group-body cols-${props.cols ?? 2}`} id={body} hidden={!open}>
        {props.children}
        {props.foot && <div className="set-group-foot">{props.foot}</div>}
      </div>
      {!open && props.fold?.summary && <div className="set-group-body set-group-summary">{props.fold.summary}</div>}
    </div>
  );
}

/** A card's on/off switch ("Record"). */
export function Switch(props: { label: string; checked: boolean; onChange: (v: boolean) => void; title?: string; disabled?: boolean }) {
  return (
    <label className="switch" title={props.title}>
      <input type="checkbox" role="switch" checked={props.checked} disabled={props.disabled} onChange={(e) => props.onChange(e.target.checked)} />
      <span className="switch-track" aria-hidden="true" />
      <span>{props.label}</span>
    </label>
  );
}

/*
 * Which cards are open, by card key (cards.ts `cardKey`: "sys:dcfd",
 * "src:0"…), remembered in this browser. A key not set falls back to the
 * card's default.
 */
const OPEN_KEY = "trp.setupCards";
let opened: Record<string, boolean> = (() => {
  try {
    return JSON.parse(localStorage.getItem(OPEN_KEY) ?? "{}") as Record<string, boolean>;
  } catch {
    return {};
  }
})();
const listeners = new Set<() => void>();

function saveOpened(next: Record<string, boolean>): void {
  opened = next;
  try {
    localStorage.setItem(OPEN_KEY, JSON.stringify(opened));
  } catch {
    // Not kept; still applies until reload.
  }
  listeners.forEach((l) => l());
}

function useOpened(): Record<string, boolean> {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => void listeners.delete(l);
    },
    () => opened,
    () => opened,
  );
}

/**
 * Whether the card, group or fold `key` is open: as it was last put, else `byDefault`. The default may turn on what's
 * in it (a value set, something still needed), so it opens one but never closes it: clearing a field doesn't fold
 * away what's being edited (#510).
 */
function useOpen(key: string, byDefault: boolean): boolean {
  const o = useOpened();
  const was = useRef({ key, open: false });
  const open = o[key] ?? (byDefault || (was.current.key === key && was.current.open));
  was.current = { key, open };
  return open;
}

/** Open or close one card. */
export function setCardOpen(key: string, open: boolean): void {
  saveOpened({ ...opened, [key]: open });
}

/** Open or close a list's cards. */
export function setCardsOpen(keys: string[], open: boolean): void {
  const next = { ...opened };
  for (const k of keys) next[k] = open;
  saveOpened(next);
}

/** Card `key` is added to a list (`keys`, as it is): it opens, and the others stay as they look now. */
export function addCard(keys: string[], key: string): void {
  const next = { ...opened };
  for (const k of keys) next[k] ??= openByDefault(keys.length);
  next[key] = true;
  saveOpened(next);
}

/** Whether a list's cards start open: only when it has just one. */
export const openByDefault = (n: number) => n <= 1;

/** Whether every card of a list is open. */
export function useAllOpen(keys: string[]): boolean {
  const o = useOpened();
  return keys.every((k) => o[k] ?? openByDefault(keys.length));
}

/** "Expand all" / "Collapse all", for a list of more than one card. */
export function ExpandAll(props: { keys: string[] }) {
  const all = useAllOpen(props.keys);
  if (props.keys.length < 2) return null;
  return (
    <button className="btn ghost" onClick={() => setCardsOpen(props.keys, !all)}>
      {all ? "Collapse all" : "Expand all"}
    </button>
  );
}

/**
 * A setup card that folds to its head. `head`: what it is (its name, a line
 * about it, chips), the toggle; `actions`: its switch and buttons, beside it.
 */
export function Card(props: {
  cardKey: string;
  n: number;
  head: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
  style?: CSSProperties;
  id?: string;
  /** Above the groups, open or not (what an import left to do here). */
  note?: ReactNode;
}) {
  const open = useOpen(props.cardKey, openByDefault(props.n));
  const body = useId();
  return (
    <section
      className={`set-card${open ? "" : " collapsed"}${props.className ? ` ${props.className}` : ""}`}
      style={props.style}
      id={props.id}
      data-card={props.cardKey}
      data-collapsed={open ? undefined : "true"}
    >
      <header className="set-card-head foldable">
        <button type="button" className="set-card-toggle" aria-expanded={open} aria-controls={body} onClick={() => setCardOpen(props.cardKey, !open)}>
          <svg className="set-card-chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          {props.head}
        </button>
        {props.actions && <div className="row set-card-actions">{props.actions}</div>}
      </header>
      {props.note}
      <div className="set-card-body" id={body} hidden={!open}>
        {props.children}
      </div>
    </section>
  );
}

/**
 * A part of a card that folds to its head, with a chevron like a card's: a
 * copy of a plugin (`kind` "panel": a box of its own), a system in a list
 * ("row": rows under one another, a rule between), or what few change
 * ("quiet": an inset, folded at first). `head`: what it is and how it stands,
 * the toggle; `actions`: its switch and buttons, beside it. Open state is
 * remembered by `foldKey`, as a card's is; `open` opens it by itself (useOpen). Its body
 * stays rendered while folded, so `showTodo()` finds a field in it.
 */
export function Fold(props: { foldKey: string; kind: "panel" | "row" | "quiet"; open?: boolean; head: ReactNode; actions?: ReactNode; children: ReactNode; className?: string; id?: string }) {
  const open = useOpen(props.foldKey, !!props.open);
  const body = useId();
  return (
    <div className={`fold fold-${props.kind}${open ? "" : " collapsed"}${props.className ? ` ${props.className}` : ""}`} id={props.id} data-card={props.foldKey} data-collapsed={open ? undefined : "true"}>
      <div className="fold-head">
        <button type="button" className="fold-toggle" aria-expanded={open} aria-controls={body} onClick={() => setCardOpen(props.foldKey, !open)}>
          <svg className="set-card-chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          {props.head}
        </button>
        {props.actions && <div className="row fold-actions">{props.actions}</div>}
      </div>
      <div className="fold-body" id={body} hidden={!open}>
        {props.children}
      </div>
    </div>
  );
}

/** A tab's halves ("Settings", "Install"): which shows, picked like tabs. */
export function SubTabs<T extends string>(props: { value: T; options: { v: T; label: string; count?: number | null }[]; onChange: (v: T) => void; label: string }) {
  return (
    <div className="sub-tabs" role="tablist" aria-label={props.label}>
      {props.options.map((o) => (
        <button key={o.v} type="button" role="tab" aria-selected={props.value === o.v} className={props.value === o.v ? "on" : ""} onClick={() => props.onChange(o.v)}>
          {o.label}
          {o.count ? <span className="tab-count">{o.count}</span> : null}
        </button>
      ))}
    </div>
  );
}

/** What an [`IconButton`] shows: line art on a 16 px square. */
const ICONS = {
  add: "M8 3v10M3 8h10",
  ignore: "M2 8s2.2-4 6-4 6 4 6 4-2.2 4-6 4-6-4-6-4ZM3 13 13 3",
  restore: "M3 6.5h6.5a3.5 3.5 0 0 1 0 7H6M5.8 3.5 2.8 6.5l3 3",
  listen: "M3 10V8a5 5 0 0 1 10 0v2M3 9.5h2v4H3zM11 9.5h2v4h-2z",
};

/** A row's quiet action: an icon, its label beside it on hover or focus (never above or below: a table that scrolls would cut it off). */
export function IconButton(props: { icon: keyof typeof ICONS; label: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button type="button" className="icon-button" aria-label={props.label} data-label={props.label} aria-disabled={props.disabled} onClick={() => !props.disabled && props.onClick()}>
      <svg viewBox="0 0 16 16" aria-hidden="true">
        <path d={ICONS[props.icon]} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </button>
  );
}

/** A button that opens a short menu of things to do ("Add a system": which kind). Picking one closes it. */
export function MenuButton(props: { label: string; items: { label: string; hint?: string; onClick: () => void }[]; className?: string }) {
  return (
    <details className="copy-menu menu-button">
      <summary className={props.className ?? "btn"}>
        {props.label}
        <svg className="menu-caret" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M3.5 6 8 10.5 12.5 6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </summary>
      <div className="copy-menu-items" role="menu">
        {props.items.map((x) => (
          <button
            key={x.label}
            type="button"
            role="menuitem"
            className="menu-item"
            onClick={(e) => {
              (e.currentTarget.closest("details") as HTMLDetailsElement | null)?.removeAttribute("open");
              x.onClick();
            }}
          >
            <b>{x.label}</b>
            {x.hint && <span className="small muted">{x.hint}</span>}
          </button>
        ))}
      </div>
    </details>
  );
}
