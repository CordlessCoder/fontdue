//! Measuring a line of text against placing its glyphs one by one.

use fontdue::{Font, FontRepr, FontSettings, LazyFont, PenOffsets, TextMetrics};
use fontdue_macros::fontdue_font_from_file;

const VIBES: &[u8] = include_bytes!("../resources/fonts/GreatVibes-Regular.otf");
fontdue_font_from_file!(BAKED_VIBES, "../resources/fonts/GreatVibes-Regular.otf", scale: 40);
fontdue_font_from_file!(STORE_VIBES, "../resources/fonts/GreatVibes-Regular.otf", scale: 40, store: true);

/// The box around every pixel of `text`'s glyph bitmaps, each drawn from its rounded pen.
fn placed(font: &dyn FontRepr, text: &str, px: f32) -> TextMetrics {
    let (mut pen, mut previous) = (0.0f32, None);
    let mut ink: Vec<[i32; 4]> = vec![];
    for character in text.chars() {
        if let Some(previous) = previous {
            pen += font.horizontal_kern(previous, character, px).unwrap_or(0.0);
        }
        let m = font.metrics(character, px);
        if m.width > 0 && m.height > 0 {
            let left = pen.round() as i32 + m.xmin;
            ink.push([left, m.ymin, left + m.width as i32, m.ymin + m.height as i32]);
        }
        pen += m.advance_width;
        previous = Some(character);
    }
    let edge = |i: usize, pick: fn(i32, i32) -> i32| ink.iter().map(|b| b[i]).reduce(pick).unwrap_or(0);
    let (xmin, ymin) = (edge(0, i32::min), edge(1, i32::min));
    TextMetrics {
        xmin,
        ymin,
        width: (edge(2, i32::max) - xmin) as usize,
        height: (edge(3, i32::max) - ymin) as usize,
        advance: pen,
    }
}

#[test]
fn a_line_measures_as_its_glyphs_placed_one_by_one() {
    let eager = Font::from_bytes(VIBES, FontSettings::default()).unwrap();
    let lazy = LazyFont::from_bytes(VIBES, FontSettings::default()).unwrap();
    let fonts: [&dyn FontRepr; 4] = [&eager, &lazy, &BAKED_VIBES, &STORE_VIBES];
    let texts = ["", " ", "  .", "H", "Pony. TUFi", "jfy, \"quoted\" (g)", "x ", " ,x", "\u{ffff}?"];
    let mut kerned = false;
    for font in fonts {
        for text in texts {
            for px in [0.0, 7.3, 16.0, 41.5, 120.0] {
                let measured = font.measure(text, px);
                assert_eq!(measured, placed(font, text, px), "{text:?} at {px} px");
                assert_eq!(measured.advance, font.advance(text, px));
                let offsets = PenOffsets::new(font, text, px);
                for (glyph, (index, offset)) in PenOffsets::new(font, text, px).placed().zip(offsets) {
                    assert_eq!((glyph.index, glyph.offset), (index, offset));
                    assert_eq!(glyph.metrics, font.metrics_indexed(index, px));
                }
            }
        }
        kerned |=
            font.advance("Pony", 40.0) != "Pony".chars().map(|c| font.metrics(c, 40.0).advance_width).sum();
    }
    assert!(kerned, "the texts no longer cover kerning");
}
