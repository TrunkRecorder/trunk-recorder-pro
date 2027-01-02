// Redraws at most once a frame. The recorder sends a message at a time (each
// its own task in the browser, so React can't batch them): a busy system's
// calls and status, or a greeting's thousand events, each re-rendering the
// page it's on. A page that takes longer to render than the messages take to
// come falls behind, and the transport takes a connection that far behind
// as stale and reconnects (#449). So what a message changes is in the state
// at once (anything reading it sees it), and the pages are told once, at the
// next frame. What the user does is still told at once (a field typed in).

const due = new Set<() => void>();
let scheduled = false;
/** Whether a recorder message is being taken in now ([`received`]). */
let receiving = false;

function flush(): void {
  scheduled = false;
  const now = [...due];
  due.clear();
  for (const f of now) f();
}

/** `run` at the next frame, once however often it's asked for before then (`run` is the same function each time). */
export function nextFrame(run: () => void): void {
  due.add(run);
  if (scheduled) return;
  scheduled = true;
  // (A tab in the background draws no frames: its listeners are told all the same.)
  if (typeof requestAnimationFrame === "function" && typeof document !== "undefined" && document.visibilityState === "visible") requestAnimationFrame(flush);
  else setTimeout(flush, 0);
}

// A tab hidden before its frame came: told now, not once it's shown again.
if (typeof document !== "undefined") document.addEventListener?.("visibilitychange", () => scheduled && document.visibilityState !== "visible" && flush());

/** Take in a recorder message: what `f` changes, its stores tell at the next frame ([`tell`]). */
export function received(f: () => void): void {
  receiving = true;
  try {
    f();
  } finally {
    receiving = false;
  }
}

/** A store's `notify` (the same function each time), now, or at the next frame while a message is taken in. */
export function tell(notify: () => void): void {
  if (!receiving) {
    // (Told now: what a message changed before it is in the state, so nothing's owed.)
    due.delete(notify);
    notify();
  } else nextFrame(notify);
}
