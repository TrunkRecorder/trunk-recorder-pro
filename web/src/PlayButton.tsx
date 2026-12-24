// ▶ for a tone pattern: plays it here, in the browser; pressed again while it
// plays, stops it (some are long). Given a `recorded` call to look for (a
// pattern heard), it plays that call instead, in the Listen player (which
// stops it), and the tones only when there's none.

import { useEffect, useRef, useState } from "react";
import { playable, playNow } from "./listen.ts";
import type { CallEntry } from "./protocol.ts";
import { play, type Playing, type ToneSpec } from "./tonePlayer.ts";

export function PlayButton({ spec, recorded }: { spec: ToneSpec; recorded?: () => Promise<CallEntry | null> }) {
  const [playing, setPlaying] = useState(false);
  const [looking, setLooking] = useState(false);
  const now = useRef<Playing | null>(null);
  // (Gone from the page: quiet.)
  useEffect(() => () => now.current?.stop(), []);
  const tones = () => {
    const p = play(spec);
    now.current = p;
    setPlaying(true);
    void p.done.then(() => {
      now.current = null;
      setPlaying(false);
    });
  };
  const toggle = () => {
    if (now.current) return now.current.stop();
    if (!recorded) return tones();
    setLooking(true);
    void recorded()
      .catch(() => null)
      .then((c) => {
        setLooking(false);
        if (c && playable(c)) playNow(c);
        else tones();
      });
  };
  const title = playing ? "Stop" : recorded ? "Play the newest call it was heard on (its tones, when that call wasn't kept)" : "Play it here";
  return (
    <button type="button" className={`btn ghost small${playing ? " on" : ""}`} title={title} aria-label={playing ? "Stop" : "Play"} onClick={toggle} disabled={looking}>
      {playing ? "■" : "▶"}
    </button>
  );
}
