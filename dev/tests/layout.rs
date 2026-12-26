//! Where `Layout` breaks lines and puts glyphs.

use fontdue::layout::{
    CoordinateSystem, GlyphPosition, GlyphRasterConfig, Layout, LayoutSettings, TextStyle, WrapStyle,
};
use fontdue::{Font, FontRepr, FontSettings, LineMetrics};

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

/// Styles are mixed and words carried between lines, and each `append` has a font list of its own.
#[test]
fn a_line_is_as_tall_as_the_glyphs_on_it() {
    let exo = &include_bytes!("../resources/fonts/Exo2-Regular.ttf")[..];
    let fonts = [roboto(), Font::from_bytes(exo, FontSettings::default()).unwrap()];
    let mut seed = 7u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((seed >> 8) % n) as usize
    };
    for _ in 0..2000 {
        let mut layout: Layout<usize> = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            max_width: Some(5.0 + next(120) as f32),
            line_height: 1.5,
            ..LayoutSettings::default()
        });
        for _ in 0..4 {
            let text: String = (0..next(8)).map(|_| ['i', 'W', ' ', 'm', '\n'][next(5)]).collect();
            let (font, px) = (next(2), [8.0, 13.5, 30.0][next(3)]);
            layout.append(&[&fonts[font]], &TextStyle::with_user_data(&text, px, 0, font));
        }
        let mut height = 0.0;
        for line in layout.lines().into_iter().flatten() {
            let on_it = &layout.glyphs()[line.glyph_start..=line.glyph_end];
            let most = |f: fn(LineMetrics) -> f32| {
                let of =
                    |g: &GlyphPosition<usize>| fonts[g.user_data].horizontal_line_metrics(g.key.px).unwrap();
                on_it.iter().map(|g| f(of(g)).ceil()).fold(0.0, f32::max)
            };
            assert_eq!(line.max_ascent, most(|m| m.ascent));
            assert_eq!(-line.min_descent, most(|m| -m.descent.ceil()));
            assert_eq!(line.max_line_gap, most(|m| m.line_gap));
            assert_eq!(line.max_new_line_size, most(|m| m.new_line_size));
            height += line.max_new_line_size
                * if line.glyph_end + 1 < layout.glyphs().len() {
                    1.5
                } else {
                    1.0
                };
        }
        assert_eq!(layout.height(), height);
    }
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
