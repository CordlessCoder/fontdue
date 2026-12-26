//! One line of text: where its glyphs' pens go.

use crate::FontRepr;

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
