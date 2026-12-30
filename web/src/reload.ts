// The page loading itself again, when the recorder that answers is another version than the page came from. What was on in
// it goes over to the page that takes its place, in this tab and once: each part of the interface says what that is (`keep`).

const KEPT_KEY = "trp.kept";
const TIMES_KEY = "trp.reloads";
/** An update and going back from it load the page again twice. This often within this long is something else (two recorders at one address, say), and it stays as it is. */
const MOST = 4;
const WITHIN_MS = 60_000;

const parts = new Map<string, () => unknown>();

/** What the page before this one kept, if it loaded itself again. */
const kept: Record<string, unknown> = (() => {
  try {
    const was = JSON.parse(sessionStorage.getItem(KEPT_KEY) ?? "null") as unknown;
    sessionStorage.removeItem(KEPT_KEY);
    return was && typeof was === "object" ? (was as Record<string, unknown>) : {};
  } catch {
    return {};
  }
})();

/** Keep `take`'s answer over a reload as `name`, and `give` what was kept as that by the page before, which may be another version's: anything at all. */
export function keep(name: string, take: () => unknown, give: (was: unknown) => void): void {
  parts.set(name, take);
  if (kept[name] !== undefined) give(kept[name]);
}

/** Load the page again, with what's kept. False: not done, as it was too often already. */
export function loadAgain(now = Date.now()): boolean {
  try {
    const times = (JSON.parse(sessionStorage.getItem(TIMES_KEY) ?? "[]") as number[]).filter((t) => now - t < WITHIN_MS);
    if (times.length >= MOST) return false;
    sessionStorage.setItem(TIMES_KEY, JSON.stringify([...times, now]));
    sessionStorage.setItem(KEPT_KEY, JSON.stringify(Object.fromEntries([...parts].map(([name, take]) => [name, take()]))));
  } catch {
    // Nothing is kept: loaded again all the same.
  }
  location.reload();
  return true;
}
