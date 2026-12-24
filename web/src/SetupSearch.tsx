// Finding a setting in Setup by name. What can be found is read off the
// setup pages themselves: each tab is drawn once, out of sight, and its
// fields listed with where they are (tab, card, group), so a setting added
// to a page (or a plugin's) is found with nothing more to keep up.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { setSetupTab, type SetupTab } from "./controller.ts";
import { setCardsOpen } from "./SetupLayout.tsx";

/** A setting (or a card) that can be found: what it's called, where it is, and the folds to open to show it. */
export interface Found {
  tab: SetupTab;
  /** What it's called: a field's label, a card's name. */
  label: string;
  /** Where it is, outermost first: "Systems", "dcfd", "Call rules". */
  path: string[];
  /** The cards and folds it's in (their keys), outermost first. */
  cards: string[];
  /** Which of the fields so called in its innermost card it is. */
  nth: number;
  /** A card itself, not a field in one. */
  card?: boolean;
}

const text = (el: Element | null | undefined) => (el?.textContent ?? "").replace(/\s+/g, " ").trim();

/** A field's label as it reads (without its unit, its ⓘ, where it's from). */
function labelOf(field: Element): string {
  const label = field.querySelector(":scope > .field-label, :scope > .toggle-text > span:first-child");
  if (!label) return "";
  const copy = label.cloneNode(true) as Element;
  copy.querySelectorAll(".label-unit, .info, .origin, .origin-dot").forEach((x) => x.remove());
  return text(copy);
}

const FIELDS = ".field, label.toggle";

/** What a card or fold is called, from its head. */
function nameOf(card: Element): string {
  return text(card.querySelector(":scope > .set-card-head h3, :scope > .set-card-head strong, :scope > .fold-head .fold-name, :scope > .set-group-head h4"));
}

/** The folds an element is in, outermost first. */
function cardsOf(el: Element, root: Element): Element[] {
  const out: Element[] = [];
  for (let at = el.parentElement?.closest("[data-card]"); at && root.contains(at); at = at.parentElement?.closest("[data-card]")) out.unshift(at);
  return out;
}

/** Everything that can be found under `root`, whose children are the tabs' pages (`data-tab`, `data-tab-label`). */
export function harvest(root: Element): Found[] {
  const out: Found[] = [];
  for (const page of root.querySelectorAll<HTMLElement>(":scope > [data-tab]")) {
    const tab = page.dataset.tab as SetupTab;
    const tabLabel = page.dataset.tabLabel ?? tab;
    const where = (el: Element) => {
      const cards = cardsOf(el, page);
      const section = text(el.closest(".set-section")?.querySelector(":scope > .set-section-head h2"));
      const group = el.closest(".set-group");
      // (A group that folds is one of the cards already.)
      const groupName = group && !group.hasAttribute("data-card") && (!cards.length || cards[cards.length - 1].contains(group)) ? text(group.querySelector(":scope > .set-group-head h4")) : "";
      const names = [tabLabel, section !== tabLabel ? section : "", ...cards.map(nameOf), groupName].filter(Boolean);
      return { path: names.filter((n, i) => n !== names[i - 1]), cards: cards.map((x) => (x as HTMLElement).dataset.card!) };
    };
    for (const card of page.querySelectorAll<HTMLElement>("[data-card]")) {
      const label = nameOf(card);
      if (label) out.push({ tab, label, ...where(card), nth: 0, card: true, cards: [...where(card).cards, card.dataset.card!] });
    }
    const seen = new Map<string, number>();
    for (const field of page.querySelectorAll(FIELDS)) {
      const label = labelOf(field);
      if (!label) continue;
      const at = where(field);
      const key = `${at.cards.join("/")}/${label}`;
      const nth = seen.get(key) ?? 0;
      seen.set(key, nth + 1);
      out.push({ tab, label, ...at, nth });
    }
  }
  return out;
}

/** What of `all` a search for `query` finds, the best first: every word typed is in its name or where it is; names that start with it lead. */
export function search(all: Found[], query: string, limit = 10): Found[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const scored = all.flatMap((f) => {
    const label = f.label.toLowerCase();
    const whole = `${label} ${f.path.join(" ").toLowerCase()}`;
    if (!words.every((w) => whole.includes(w))) return [];
    const inLabel = words.filter((w) => label.includes(w)).length;
    // (What's set for everything leads what a system or a copy sets again, deeper in.)
    return [{ f, score: inLabel * 10 + (label.startsWith(words[0]) ? 5 : 0) + (f.card ? 1 : 0) - f.path.length - 2 * f.cards.length }];
  });
  return scored.sort((a, b) => b.score - a.score).slice(0, limit).map((x) => x.f);
}

/** Show what was found: its tab, its folds open, then it in view, marked, ready to type in. */
export function show(f: Found, tries = 0): void {
  setSetupTab(f.tab, "settings");
  setCardsOpen(f.cards, true);
  setTimeout(() => {
    const page = document.querySelector(".setup-page");
    const inner = f.cards.length ? page?.querySelector(`[data-card="${CSS.escape(f.cards[f.cards.length - 1])}"]`) : page;
    const el = f.card ? inner : inner && [...inner.querySelectorAll(FIELDS)].filter((x) => labelOf(x) === f.label && cardsOf(x, inner).length === 0)[f.nth];
    if (!el) return tries < 10 ? show(f, tries + 1) : undefined;
    el.scrollIntoView({ behavior: "smooth", block: "center" });
    el.classList.remove("flash");
    void (el as HTMLElement).offsetWidth;
    el.classList.add("flash");
    if (!f.card) el.querySelector<HTMLElement>("input, select, textarea")?.focus({ preventScroll: true });
  }, 80);
}

/**
 * The search box. `pages`: every tab's page (each in a `data-tab` element),
 * drawn out of sight while the box is being typed in, and read.
 */
export function SetupSearch(props: { pages: () => ReactNode }) {
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const [all, setAll] = useState<Found[] | null>(null);
  const [reading, setReading] = useState(false);
  const [at, setAt] = useState(0);
  const pages = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!reading || !pages.current) return;
    setAll(harvest(pages.current));
    setReading(false);
  }, [reading]);
  const found = all ? search(all, query) : [];
  const pick = (f: Found | undefined) => {
    if (!f) return;
    setOpen(false);
    setQuery("");
    show(f);
  };
  return (
    <div className="setup-search" role="search">
      <svg className="icon" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="7" cy="7" r="4.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
        <path d="m10.5 10.5 3.5 3.5" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
      <input
        type="search"
        placeholder="Find a setting"
        aria-label="Find a setting"
        role="combobox"
        aria-expanded={open && found.length > 0}
        aria-controls="setup-search-list"
        value={query}
        onFocus={() => {
          setReading(true);
          setOpen(true);
        }}
        onBlur={() => setTimeout(() => setOpen(false), 150)}
        onChange={(e) => {
          setQuery(e.target.value);
          setOpen(true);
          setAt(0);
        }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") setAt((n) => Math.min(found.length - 1, n + 1));
          else if (e.key === "ArrowUp") setAt((n) => Math.max(0, n - 1));
          else if (e.key === "Enter") pick(found[at]);
          else if (e.key === "Escape") {
            setQuery("");
            e.currentTarget.blur();
          } else return;
          e.preventDefault();
        }}
      />
      {open && query.trim() && (
        <ul className="setup-search-list" id="setup-search-list" role="listbox">
          {found.map((f, i) => (
            <li key={i} role="option" aria-selected={i === at} className={i === at ? "on" : ""} onMouseEnter={() => setAt(i)} onMouseDown={(e) => e.preventDefault()} onClick={() => pick(f)}>
              <b>{f.label}</b>
              <span className="small muted">{f.path.join(" › ")}</span>
            </li>
          ))}
          {all && found.length === 0 && <li className="muted small none">Nothing by that name</li>}
        </ul>
      )}
      {reading && (
        <div ref={pages} hidden aria-hidden="true">
          {props.pages()}
        </div>
      )}
    </div>
  );
}
