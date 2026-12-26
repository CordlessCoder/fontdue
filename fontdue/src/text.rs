//! One line of text: where its glyphs' pens go, and the pixels it covers.

use crate::platform::round_i32;
use crate::{FontRepr, Metrics};

/// Glyph indices and unrounded pen offsets along the baseline for one line of text, with
/// kerning: each offset is the previous one plus the previous glyph's advance plus the pair's
/// kerning. No line breaking and no control-character handling. Place glyph `i` with its offset
/// `o` at `origin + transform.apply(o, 0.0)`. After the iterator is exhausted,
/// [`advance`](PenOffsets::advance) is the total advance, for centring.
pub struct PenOffsets<'a, F: FontRepr + ?Sized> {
    font: &'a F,
    chars: core::str::Chars<'a>,
    scale: f32,
    previous: Option<u16>,
    pen: f32,
}

impl<'a, F: FontRepr + ?Sized> PenOffsets<'a, F> {
    pub fn new(font: &'a F, text: &'a str, px: f32) -> Self {
        PenOffsets {
            font,
            chars: text.chars(),
            scale: font.scale_factor(px),
            previous: None,
            pen: 0.0,
        }
    }

    /// The pen offset after the glyphs yielded so far.
    pub fn advance(&self) -> f32 {
        self.pen
    }

    /// Each glyph with its metrics as well.
    #[inline(always)]
    pub fn placed(self) -> impl Iterator<Item = PlacedGlyph> + use<'a, F> {
        let (font, scale) = (self.font, self.scale);
        self.map(move |(index, offset)| PlacedGlyph {
            index,
            offset,
            metrics: font.metrics_scaled(index, scale),
        })
    }
}

/// A glyph of a line of text, from [`PenOffsets::placed`].
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct PlacedGlyph {
    pub index: u16,
    /// How far along the baseline its pen is from the first glyph's, unrounded.
    pub offset: f32,
    pub metrics: Metrics,
}

impl PlacedGlyph {
    /// The first column of its bitmap from the first glyph's pen, with its own pen rounded to a whole
    /// pixel, halves away from zero as `f32::round` does.
    #[inline(always)]
    pub fn left(&self) -> i32 {
        round_i32(self.offset) + self.metrics.xmin
    }

    /// Whether its bitmap has any pixels.
    #[inline(always)]
    pub fn has_ink(&self) -> bool {
        self.metrics.width > 0 && self.metrics.height > 0
    }
}

impl<F: FontRepr + ?Sized> Iterator for PenOffsets<'_, F> {
    type Item = (u16, f32);

    #[inline(always)]
    fn next(&mut self) -> Option<(u16, f32)> {
        let index = self.font.lookup_glyph_index(self.chars.next()?);
        if let Some(previous) = self.previous {
            if let Some(kerning) = self.font.kerning(previous, index) {
                self.pen += f32::from(kerning) * self.scale;
            }
        }
        let offset = self.pen;
        self.pen += self.font.glyph_info(index).advance_width * self.scale;
        self.previous = Some(index);
        Some((index, offset))
    }
}

/// The pixels a line of text covers, as [`Metrics`] gives a glyph's: from the first glyph's pen, on
/// the baseline, with `ymin` the bottom edge and y up. Each glyph's bitmap starts at its
/// [`PlacedGlyph::left`].
///
/// Text with no ink has a zero box.
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct TextMetrics {
    pub xmin: i32,
    pub ymin: i32,
    pub width: usize,
    pub height: usize,
    /// How far the pen moves, unrounded.
    pub advance: f32,
}

#[inline(always)]
pub(crate) fn measure<F: FontRepr + ?Sized>(font: &F, text: &str, px: f32) -> TextMetrics {
    let mut pens = PenOffsets::new(font, text, px);
    let scale = pens.scale;
    let (mut left, mut bottom, mut right, mut top) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    while let Some((index, offset)) = pens.next() {
        let metrics = font.metrics_scaled(index, scale);
        let glyph = PlacedGlyph {
            index,
            offset,
            metrics,
        };
        if glyph.has_ink() {
            left = left.min(glyph.left());
            right = right.max(glyph.left() + metrics.width as i32);
            bottom = bottom.min(metrics.ymin);
            top = top.max(metrics.ymin + metrics.height as i32);
        }
    }
    if left > right {
        (left, bottom, right, top) = (0, 0, 0, 0);
    }
    TextMetrics {
        xmin: left,
        ymin: bottom,
        width: (right - left) as usize,
        height: (top - bottom) as usize,
        advance: pens.advance(),
    }
}
