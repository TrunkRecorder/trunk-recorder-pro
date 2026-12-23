// A found signal for the render tests, as the recorder sends one.
import type { FoundSignal } from "./protocol.ts";

export const foundSignal = (f: Partial<FoundSignal> & Pick<FoundSignal, "freqHz" | "kind">): FoundSignal => ({
  snrDb: 25, widthHz: 12_500, label: f.kind, frames: 10, good: 10, bad: 0, modulation: "", identity: {}, dmr: null, nxdn: null, tetra: null,
  heard: 1, firstMs: 1_790_000_000_000, lastMs: 1_790_000_000_000, ignored: false, dry: 0, code: ["p25", "dmr", "nxdn", "fm", "am"].includes(f.kind) ? "" : null,
  ...f,
});
