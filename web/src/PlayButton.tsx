// ▶ for a tone pattern: plays it here, in the browser; pressed again while it
// plays, stops it (some are long).

import { useEffect, useRef, useState } from "react";
import { play, type Playing, type ToneSpec } from "./tonePlayer.ts";
import { playable, playNow, setFeed, useListen } from "./listen.ts";
import type { CallEntry } from "./protocol.ts";

export function PlayButton({ spec, recorded }: { spec: ToneSpec; recorded?: () => Promise<CallEntry | null> }) {
  const [playing, setPlaying] = useState(false);
  const [loading, setLoading] = useState(false);
  const [callPath, setCallPath] = useState<string | null>(null);
  const livePath = useListen((s) => s.playing?.path ?? null);
  const now = useRef<Playing | null>(null);
  // (Gone from the page: quiet.)
  useEffect(() => () => now.current?.stop(), []);
  useEffect(() => {
    if (callPath && livePath !== callPath) setCallPath(null);
  }, [callPath, livePath]);
  const toggle = () => {
    if (loading) return;
    if (callPath) {
      setFeed(false);
      setCallPath(null);
      setPlaying(false);
      return;
    }
    if (now.current) return now.current.stop();
    if (recorded) {
      setLoading(true);
      void recorded().then((c) => {
        setLoading(false);
        if (c && playable(c)) {
          setCallPath(c.path);
          setPlaying(true);
          playNow(c);
        } else {
          tone();
        }
      }).catch(() => tone());
      return;
    }
    tone();
  };
  const tone = () => {
    const p = play(spec);
    now.current = p;
    setPlaying(true);
    void p.done.then(() => {
      now.current = null;
      setPlaying(false);
    });
  };
  const active = playing || loading;
  return (
    <button type="button" className={`btn ghost small${active ? " on" : ""}`} title={active ? "Stop" : recorded ? "Play the recorded call" : "Play it here"} aria-label={active ? "Stop" : "Play"} onClick={toggle} disabled={loading}>
      {active ? "■" : "▶"}
    </button>
  );
}
