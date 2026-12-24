//! The menu bar's picture: the app's mark (packaging/icons/icon.svg), drawn as a template image, which
//! macOS colours for a light or dark menu bar.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_app_kit::{NSBezierPath, NSColor, NSImage, NSLineCapStyle, NSLineJoinStyle};
use objc2_foundation::{NSPoint, NSRect, NSSize};

/// icon.svg's zigzag, in its 1024-point canvas.
const MARK: [(f64, f64); 5] = [(254.0, 667.0), (383.0, 409.0), (512.0, 590.0), (641.0, 306.0), (770.0, 667.0)];
/// A menu bar picture's size, points.
const SIZE: f64 = 18.0;
const LINE: f64 = 2.0;

/// The mark, with a dot at the top left for trouble.
pub fn mark(dot: bool) -> Retained<NSImage> {
    let draw = RcBlock::new(move |_: NSRect| {
        // Across the picture but for its margins, and in its middle (y down, as the SVG's).
        let scale = (SIZE - 4.0) / (770.0 - 254.0);
        let at = |(x, y): (f64, f64)| NSPoint::new(2.0 + (x - 254.0) * scale, SIZE / 2.0 + (y - 486.5) * scale);
        NSColor::blackColor().set();
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(at(MARK[0]));
        MARK[1..].iter().for_each(|&p| path.lineToPoint(at(p)));
        path.setLineWidth(LINE);
        path.setLineCapStyle(NSLineCapStyle::Round);
        path.setLineJoinStyle(NSLineJoinStyle::Round);
        path.stroke();
        if dot {
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(0.0, 0.5), NSSize::new(4.0, 4.0))).fill();
        }
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(SIZE, SIZE), true, &draw);
    image.setTemplate(true);
    image
}
