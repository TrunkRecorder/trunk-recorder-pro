//! The menu bar's picture: the app's mark (packaging/icons/icon.svg), drawn as a template image, which
//! macOS colours for a light or dark menu bar.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2_app_kit::{NSBezierPath, NSColor, NSFont, NSFontAttributeName, NSFontWeightSemibold, NSImage, NSLineCapStyle, NSLineJoinStyle, NSStringDrawing};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// icon.svg's zigzag, in its 1024-point canvas.
const MARK: [(f64, f64); 5] = [(254.0, 667.0), (383.0, 409.0), (512.0, 590.0), (641.0, 306.0), (770.0, 667.0)];
/// The picture's height, and its width but for a longer label; the mark's width in it, points.
const SIZE: f64 = 18.0;
const MARK_WIDE: f64 = 14.0;
const LINE: f64 = 2.0;
/// With a label under it: the mark is smaller, the picture as tall as the menu bar allows.
const TALL: f64 = 21.0;
const SMALL_WIDE: f64 = 13.0;
const LABEL_PT: f64 = 8.0;

/// The mark, with a dot at the top left for trouble, and `label` (which recorder it is) under it. Under,
/// not beside: the menu bar has little room across.
pub fn mark(dot: bool, label: Option<String>) -> Retained<NSImage> {
    let label = label.map(|l| {
        // SAFETY: AppKit's constants.
        let (weight, key) = unsafe { (NSFontWeightSemibold, NSFontAttributeName) };
        let font: Retained<AnyObject> = NSFont::systemFontOfSize_weight(LABEL_PT, weight).into();
        let how = NSDictionary::from_retained_objects(&[key], &[font]);
        let text = NSString::from_str(&l);
        // SAFETY: a font for the font's key.
        let size = unsafe { text.sizeWithAttributes(Some(&how)) };
        (text, how, size)
    });
    let (wide, tall) = label.as_ref().map_or((SIZE, SIZE), |(_, _, size)| (size.width.ceil().max(SIZE), TALL));
    let (mark_wide, line) = if label.is_some() { (SMALL_WIDE, 1.8) } else { (MARK_WIDE, LINE) };
    let scale = mark_wide / (770.0 - 254.0);
    // The mark's middle: the picture's, or at its top over the label (y down, as the SVG's).
    let middle = if label.is_some() { (667.0 - 306.0) / 2.0 * scale + line / 2.0 } else { SIZE / 2.0 };
    let draw = RcBlock::new(move |_: NSRect| {
        let at = |(x, y): (f64, f64)| NSPoint::new(wide / 2.0 + (x - 512.0) * scale, middle + (y - 486.5) * scale);
        NSColor::blackColor().set();
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(at(MARK[0]));
        MARK[1..].iter().for_each(|&p| path.lineToPoint(at(p)));
        path.setLineWidth(line);
        path.setLineCapStyle(NSLineCapStyle::Round);
        path.setLineJoinStyle(NSLineJoinStyle::Round);
        path.stroke();
        if dot {
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new((wide - SIZE) / 2.0, 0.5), NSSize::new(4.0, 4.0))).fill();
        }
        if let Some((text, how, size)) = &label {
            // SAFETY: as above.
            unsafe { text.drawAtPoint_withAttributes(NSPoint::new((wide - size.width) / 2.0, TALL - size.height + 0.5), Some(how)) };
        }
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(wide, tall), true, &draw);
    image.setTemplate(true);
    image
}
