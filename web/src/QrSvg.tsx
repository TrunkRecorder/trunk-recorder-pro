// A QR code as an inline SVG: black modules on a white card with a four-module quiet zone, in light and
// dark mode alike (scanners read dark on light, so the card doesn't follow the theme).
import { QrCode } from "./qr.ts";

/** `text` as a QR code of `px` pixels a side, or nothing when it won't fit in one. */
export function QrSvg(props: { text: string; px?: number; label: string }) {
  const qr = QrCode.encodeText(props.text);
  if (!qr) return null;
  const quiet = 4;
  const side = qr.size + quiet * 2;
  let d = "";
  qr.modules.forEach((row, y) =>
    row.forEach((dark, x) => {
      if (dark) d += `M${x + quiet},${y + quiet}h1v1h-1z`;
    }),
  );
  return (
    <svg className="qr" viewBox={`0 0 ${side} ${side}`} width={props.px ?? 192} height={props.px ?? 192} role="img" aria-label={props.label} shapeRendering="crispEdges">
      <rect width={side} height={side} className="qr-bg" />
      <path d={d} className="qr-fg" />
    </svg>
  );
}
