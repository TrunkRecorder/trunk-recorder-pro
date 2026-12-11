// A row that scrolls sideways (the sections and Setup's tabs, on a phone) says
// so: an arrow at each end with more past it, a tap on which goes there. No
// arrows on a row that fits.

import { useEffect, useState, type ReactNode, type RefObject } from "react";

/** Which ends of a row have more past them (a few pixels don't count: rounding, a bounce). */
export function moreEachWay(row: { scrollLeft: number; clientWidth: number; scrollWidth: number }): { left: boolean; right: boolean } {
  const slack = 4;
  return { left: row.scrollLeft > slack, right: row.scrollWidth - row.clientWidth - row.scrollLeft > slack };
}

/** What's in the scrolling element `row`, between its arrows. */
export function ScrollArrows(props: { row: RefObject<HTMLElement>; children: ReactNode }) {
  const [more, setMore] = useState({ left: false, right: false });
  useEffect(() => {
    const row = props.row.current;
    if (!row) return;
    const look = () => {
      const now = moreEachWay(row);
      setMore((was) => (was.left === now.left && was.right === now.right ? was : now));
    };
    look();
    // The row itself resized, scrolled, or with something in it come or gone (a plugin's page, a count).
    const sized = new ResizeObserver(look);
    sized.observe(row);
    const changed = new MutationObserver(look);
    changed.observe(row, { childList: true, characterData: true, subtree: true });
    row.addEventListener("scroll", look, { passive: true });
    return () => {
      sized.disconnect();
      changed.disconnect();
      row.removeEventListener("scroll", look);
    };
  }, [props.row]);
  // (For a finger or a mouse: a keyboard or a screen reader goes along the row itself.)
  const arrow = (side: "left" | "right") =>
    more[side] && (
      <span
        className={`scroll-arrow ${side}`}
        aria-hidden="true"
        onClick={() => {
          const row = props.row.current;
          const smooth = !matchMedia("(prefers-reduced-motion: reduce)").matches;
          row?.scrollBy({ left: (side === "left" ? -0.7 : 0.7) * row.clientWidth, behavior: smooth ? "smooth" : "auto" });
        }}
      >
        <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
          <path d={side === "left" ? "M12.5 4.5 7 10l5.5 5.5" : "M7.5 4.5 13 10l-5.5 5.5"} />
        </svg>
      </span>
    );
  return (
    <>
      {arrow("left")}
      {props.children}
      {arrow("right")}
    </>
  );
}
