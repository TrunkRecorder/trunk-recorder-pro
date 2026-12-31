// Something that scrolls sideways says so. A row (the sections and Setup's tabs,
// on a phone) has an arrow at each end with more past it; a tap on one goes
// there. A table too wide for its box fades out at each end with more past it.
// Nothing at an end with nothing past it, nothing on what fits.

import { createElement, useEffect, useRef, useState, type HTMLAttributes, type ReactNode, type RefObject } from "react";

/** Which ends of a row have more past them (a few pixels don't count: rounding, a bounce). */
export function moreEachWay(row: { scrollLeft: number; clientWidth: number; scrollWidth: number }): { left: boolean; right: boolean } {
  const slack = 4;
  return { left: row.scrollLeft > slack, right: row.scrollWidth - row.clientWidth - row.scrollLeft > slack };
}

/** How to scroll the page or a row: smoothly, unless the reader has asked for less motion. */
export function scrollBehavior(): ScrollBehavior {
  return matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";
}

/** Which ends of the scrolling element `ref` have more past them, kept up as it scrolls,
 * resizes, or what's in it grows or shrinks (a plugin's page, a count, rows coming in). */
export function useMoreEachWay(ref: RefObject<HTMLElement>): { left: boolean; right: boolean } {
  const [more, setMore] = useState({ left: false, right: false });
  useEffect(() => {
    const row = ref.current;
    if (!row) return;
    const look = () => {
      const now = moreEachWay(row);
      setMore((was) => (was.left === now.left && was.right === now.right ? was : now));
    };
    // The row's width and its scroll width: its own size, and each thing in it (watched again as they come and go).
    const sized = new ResizeObserver(look);
    const watch = () => {
      sized.disconnect();
      sized.observe(row);
      for (const child of row.children) sized.observe(child);
      look();
    };
    watch();
    const came = new MutationObserver(watch);
    came.observe(row, { childList: true });
    row.addEventListener("scroll", look, { passive: true });
    return () => {
      sized.disconnect();
      came.disconnect();
      row.removeEventListener("scroll", look);
    };
  }, [ref]);
  return more;
}

/** A row that scrolls sideways (`as` it, with its props), with an arrow at each end with more past it. */
export function ScrollRow({ as, children, ...rest }: { as: "aside" | "nav" | "div"; children: ReactNode } & HTMLAttributes<HTMLElement>) {
  const ref = useRef<HTMLElement>(null);
  const more = useMoreEachWay(ref);
  // (For a finger or a mouse: a keyboard or a screen reader goes along the row itself.)
  const arrow = (side: "left" | "right") =>
    more[side] && (
      <span
        className={`scroll-arrow ${side}`}
        aria-hidden="true"
        onClick={() => {
          const row = ref.current;
          row?.scrollBy({ left: (side === "left" ? -0.7 : 0.7) * row.clientWidth, behavior: scrollBehavior() });
        }}
      >
        <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
          <path d={side === "left" ? "M12.5 4.5 7 10l5.5 5.5" : "M7.5 4.5 13 10l-5.5 5.5"} />
        </svg>
      </span>
    );
  return createElement(as, { ...rest, ref }, arrow("left"), children, arrow("right"));
}

/** A table's box (`table-wrap`, plus `className`), fading out at each end with more past it.
 * `outerClassName` goes on what holds it (a grid's `wide`, say). */
export function TableWrap(props: { className?: string; outerClassName?: string; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const more = useMoreEachWay(ref);
  const outer = ["scroll-fades", more.left && "more-left", more.right && "more-right", props.outerClassName].filter(Boolean).join(" ");
  return (
    <div className={outer}>
      <div ref={ref} className={props.className ? `table-wrap ${props.className}` : "table-wrap"}>
        {props.children}
      </div>
    </div>
  );
}

/** A live list's table, in a box of one height however many rows it has: rows coming and going don't move
 * the page under it. `empty`: what it says instead of the table. `note`: under the table, inside the same
 * height. `tall`: for a list that's read by itself (a busy system's calls). */
export function LiveTable({ children, empty, note, tall }: { children: ReactNode; empty?: string; note?: ReactNode; tall?: boolean }) {
  return (
    <div className={tall ? "live-table tall" : "live-table"}>
      <TableWrap>{empty ? <p className="empty">{empty}</p> : children}</TableWrap>
      {note}
    </div>
  );
}
