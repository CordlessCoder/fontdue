//! Where `Layout` breaks lines and puts glyphs.

use fontdue::layout::{CoordinateSystem, GlyphRasterConfig, Layout, LayoutSettings, TextStyle, WrapStyle};
use fontdue::{Font, FontRepr, FontSettings};

fn roboto() -> Font {
    let data = &include_bytes!("../resources/fonts/Roboto-Regular.ttf")[..];
    Font::from_bytes(data, FontSettings::default()).unwrap()
}

/// Each line's text, for `text` at 20 px wrapped to `max_width`.
fn lines(font: &Font, text: &str, max_width: f32, wrap_style: WrapStyle) -> Vec<String> {
    let mut layout: Layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.reset(&LayoutSettings {
        max_width: Some(max_width),
        wrap_style,
        ..LayoutSettings::default()
    });
    layout.append(&[font], &TextStyle::new(text, 20.0, 0));
    let glyphs = layout.glyphs();
    let line =
        |l: &fontdue::layout::LinePosition| glyphs[l.glyph_start..=l.glyph_end].iter().map(|g| g.parent);
    layout.lines().unwrap().iter().map(|l| line(l).collect()).collect()
}

#[test]
fn no_line_of_several_glyphs_is_too_wide() {
    let font = roboto();
    let mut seed = 4242u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % n
    };
    for wrap_style in [WrapStyle::Word, WrapStyle::Letter] {
        for _ in 0..1000 {
            let text: String = (0..12).map(|_| ['i', 'W', 'a', ' ', 'm', 'l'][next(6) as usize]).collect();
            let max_width = 12.0 + next(80) as f32;
            let lines = lines(&font, &text, max_width, wrap_style);
            assert_eq!(lines.concat(), text);
            for line in lines {
                // Spaces may hang past the edge.
                let shown = line.trim_end();
                let width: f32 = shown.chars().map(|c| font.metrics(c, 20.0).advance_width.ceil()).sum();
                assert!(!line.is_empty(), "{text:?} in {max_width} has an empty line");
                assert!(
                    shown.len() < 2 || width <= max_width,
                    "{text:?} in {max_width}: {line:?} is {width}"
                );
            }
        }
    }
}

/// A word is carried to a new line by a glyph of a smaller style, and the line still fits the word.
#[test]
fn a_line_has_room_for_a_word_carried_to_it() {
    let font = roboto();
    let mut layout: Layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.reset(&LayoutSettings {
        max_width: Some(100.0),
        ..LayoutSettings::default()
    });
    layout.append(&[&font], &TextStyle::new("ab M", 40.0, 0));
    layout.append(&[&font], &TextStyle::new("mmmm", 10.0, 0));
    let lines = layout.lines().unwrap();
    assert_eq!((lines.len(), lines[1].glyph_start), (2, 3));
    assert_eq!(lines[1].max_ascent, font.horizontal_line_metrics(40.0).unwrap().ascent.ceil());
}

/// A glyph is where its bitmap goes, in both coordinate systems.
#[test]
fn glyphs_are_placed_by_their_metrics() {
    let data = &include_bytes!("../resources/fonts/Exo2-Regular.ttf")[..];
    let font = Font::from_bytes(data, FontSettings::default()).unwrap();
    for system in [CoordinateSystem::PositiveYDown, CoordinateSystem::PositiveYUp] {
        for (px, character) in (8..60).flat_map(|px| (' '..='~').map(move |c| (px as f32, c))) {
            let mut layout: Layout = Layout::new(system);
            layout.append(&[&font], &TextStyle::new(&character.to_string(), px, 0));
            let (glyph, m) = (layout.glyphs()[0], font.metrics(character, px));
            let baseline = layout.lines().unwrap()[0].baseline_y;
            let y = match system {
                CoordinateSystem::PositiveYDown => -(m.ymin + m.height as i32),
                CoordinateSystem::PositiveYUp => m.ymin,
            };
            assert_eq!((glyph.x, glyph.y - baseline), (m.xmin as f32, y as f32), "{character:?} at {px} px");
        }
    }
}

#[test]
fn configs_that_are_equal_hash_alike() {
    let config = |px| GlyphRasterConfig {
        glyph_index: 1,
        px,
        font_hash: 0,
    };
    assert_ne!(config(0.0), config(-0.0));
    assert_eq!(config(f32::NAN), config(f32::NAN));
}
