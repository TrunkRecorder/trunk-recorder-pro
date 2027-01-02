// RadioReference's pages: their addresses, and the numbers in them.

export const RR = "https://www.radioreference.com";

/** A trunked system's RadioReference page. */
export const systemPage = (sid: number) => `${RR}/db/sid/${sid}`;
/** A subcategory's RadioReference page. */
export const subcatPage = (scid: number) => `${RR}/db/subcat/${scid}`;
/** Where its systems are found, by state and county. */
export const BROWSE_PAGE = `${RR}/db/browse/`;

/** The RadioReference number in `text`: a number, or a page address naming one (`/db/sid/6999`, `sid=6999`; `subcat` for a subcategory). */
export function rrNumber(text: string, kind: "sid" | "subcat"): number | null {
  const t = text.trim();
  if (/^\d+$/.test(t)) return Number(t) || null;
  const m = new RegExp(`(?:/${kind}/|[?&]${kind === "sid" ? "sid" : "(?:scid|subcat)"}=)(\\d+)`, "i").exec(t);
  return m ? Number(m[1]) || null : null;
}

/** Each RadioReference number in `text` (several, by commas, spaces or lines): subcategories. */
export function rrNumbers(text: string, kind: "sid" | "subcat"): number[] {
  const out = text
    .split(/[\s,]+/)
    .map((x) => rrNumber(x, kind))
    .filter((x): x is number => x !== null);
  return [...new Set(out)];
}
