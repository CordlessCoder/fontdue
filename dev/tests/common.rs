pub mod modules;

use fontdue::Columns::{Pixel, Subpixel};
use fontdue::{Font, FontRepr, FontSettings};
use fontdue_macros::fontdue_font_from_file;

fontdue_font_from_file!(BAKED_ROBOTO, "../resources/fonts/Roboto-Regular.ttf", scale: 32);
fontdue_font_from_file!(BAKED_ROBOTO_ASCII, "../resources/fonts/Roboto-Regular.ttf", scale: 32, chars: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789");
fontdue_font_from_file!(BAKED_ROBOTO_ESCAPED, "../resources/fonts/Roboto-Regular.ttf", scale: 32, chars: "AB\u{00b0}");
fontdue_font_from_file!(BAKED_ROBOTO_RAW, "../resources/fonts/Roboto-Regular.ttf", scale: 32, chars: r"AB\");

fontdue_font_from_file!(BAKED_INCONSOLATA, "../resources/fonts/Inconsolata-Regular.ttf", scale: 32);

/// Every glyph of `baked` against the runtime font it came from at `px`: the largest difference in a
/// pixel, and how many pixels differ at all.
fn baked_against_runtime(baked: &dyn FontRepr, file: &str, px: f32) -> (u8, usize) {
    let data = std::fs::read(format!("{}/resources/fonts/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let runtime = Font::from_bytes(
        data,
        FontSettings {
            scale: 32.0,
            ..FontSettings::default()
        },
    )
    .unwrap();
    let (mut a, mut b) = (fontdue::raster::Raster::empty(), fontdue::raster::Raster::empty());
    assert_eq!(runtime.glyph_count(), baked.glyph_count());
    let (mut most, mut moved) = (0, 0);
    for index in 0..runtime.glyph_count() {
        let (runtime_metrics, runtime_bitmap) = runtime.rasterize_indexed(&mut a, index, px);
        let (baked_metrics, baked_bitmap) = baked.rasterize_indexed(&mut b, index, px);
        let size = |m: fontdue::Metrics| (m.xmin, m.ymin, m.width, m.height, m.advance_width);
        assert_eq!(size(runtime_metrics), size(baked_metrics), "glyph {index}");
        for (x, y) in runtime_bitmap.iter().zip(&*baked_bitmap) {
            most = most.max(x.abs_diff(*y));
            moved += (x != y) as usize;
        }
    }
    (most, moved)
}

/// Inconsolata's points at this scale all lie on a grid 16 bits can span, so nothing is rounded.
#[test]
fn baked_and_runtime_render_identically() {
    for px in [11.0, 32.0, 64.0] {
        assert_eq!(
            baked_against_runtime(&BAKED_INCONSOLATA, "Inconsolata-Regular.ttf", px),
            (0, 0),
            "{px} px"
        );
    }
}

/// Roboto's em is 2,048 units and some of its glyphs are scaled copies of others, so its points are rounded
/// to 1/16 of a unit.
#[test]
fn a_baked_font_too_fine_for_16_bits_is_rounded() {
    for px in [11.0, 32.0, 64.0] {
        let (most, moved) = baked_against_runtime(&BAKED_ROBOTO, "Roboto-Regular.ttf", px);
        assert!(most <= 1 && moved > 0, "{px} px: most {most}, moved {moved}");
    }
}

// The one font here with metrics for vertical text.
fontdue_font_from_file!(BAKED_NUSHU, "../resources/fonts/NotoTraditionalNushu-subset.ttf", scale: 32);
fontdue_font_from_file!(STORE_NUSHU, "../resources/fonts/NotoTraditionalNushu-subset.ttf", scale: 32, store: true);

#[test]
fn a_baked_font_keeps_its_name_and_line_metrics() {
    let nushu = &include_bytes!("../resources/fonts/NotoTraditionalNushu-subset.ttf")[..];
    let nushu = Font::from_bytes(nushu, FontSettings::default()).unwrap();
    assert!(nushu.vertical_line_metrics(1.0).is_some());
    assert_ne!(nushu.metrics('-', 20.0).advance_height, 0.0);
    let (runtime, baked): (_, [&dyn FontRepr; 2]) = (&nushu, [&BAKED_NUSHU, &STORE_NUSHU]);
    for baked in baked {
        assert_eq!(baked.name(), runtime.name());
        assert_eq!(baked.horizontal_line_metrics(20.0), runtime.horizontal_line_metrics(20.0));
        assert_eq!(baked.vertical_line_metrics(20.0), runtime.vertical_line_metrics(20.0));
        for glyph in 0..runtime.glyph_count() {
            assert_eq!(baked.metrics_indexed(glyph, 20.0), runtime.metrics_indexed(glyph, 20.0));
        }
    }
}

#[test]
fn baked_subset_contains_only_requested_characters() {
    let baked = &BAKED_ROBOTO_ASCII;
    assert!(baked.glyph_count() < BAKED_ROBOTO.glyph_count());
    assert_ne!(baked.lookup_glyph_index('A'), 0);
    assert_eq!(baked.lookup_glyph_index('é'), 0);
}

#[test]
fn raster_accepts_exact_caller_storage() {
    let mut storage = [1.0; 4];
    let raster = fontdue::raster::Raster::from_slice(&mut storage, 1, 1).unwrap();
    drop(raster);
    assert_eq!(storage, [0.0; 4]);
    assert!(fontdue::raster::Raster::from_slice(&mut storage[..3], 1, 1).is_none());
}

#[test]
fn subpixel_raster_has_three_columns_per_pixel() {
    let font = Font::from_bytes(
        &include_bytes!("../resources/fonts/Roboto-Regular.ttf")[..],
        FontSettings::default(),
    )
    .unwrap();
    let mut raster = fontdue::raster::Raster::empty();
    let (metrics, bitmap) = font.rasterize_subpixel(&mut raster, 'A', 32.0);
    assert_eq!(bitmap.len(), metrics.width * metrics.height * 3);
}

#[test]
fn subpixel_triplet_average_matches_grayscale() {
    let font = Font::from_bytes(
        &include_bytes!("../resources/fonts/Roboto-Regular.ttf")[..],
        FontSettings::default(),
    )
    .unwrap();
    for character in ['B', 'D', 'E', 'F'] {
        for px in [12.0, 32.0, 64.0] {
            let mut raster = fontdue::raster::Raster::empty();
            let (gray_metrics, gray_bitmap) = font.rasterize(&mut raster, character, px);
            let gray = gray_bitmap.to_vec();
            let (subpixel_metrics, subpixel_bitmap) = font.rasterize_subpixel(&mut raster, character, px);
            let subpixel = subpixel_bitmap.to_vec();

            assert_eq!(subpixel_metrics.width, gray_metrics.width, "{character} at {px}px");
            assert_eq!(subpixel_metrics.height, gray_metrics.height, "{character} at {px}px");
            let mut max_diff = 0.0f32;
            let mut total_diff = 0.0f32;
            for (gray, rgb) in gray.iter().zip(subpixel.chunks_exact(3)) {
                let average = ((u16::from(rgb[0]) + u16::from(rgb[1]) + u16::from(rgb[2]) + 1) / 3) as f32;
                let diff = (average - f32::from(*gray)).abs();
                max_diff = max_diff.max(diff);
                total_diff += diff;
            }
            let mean_diff = total_diff / gray.len() as f32;
            assert!(max_diff <= 1.0, "{character} at {px}px max diff {max_diff}");
            assert!(mean_diff < 0.1, "{character} at {px}px mean diff {mean_diff}");
        }
    }
}

#[test]
fn baked_subset_unescapes_the_char_literal() {
    // Trimming the quotes off the literal's source text would put `\`, `u`, `{`, `0`, `b` in the
    // subset and leave the degree sign out.
    assert_eq!(BAKED_ROBOTO_ESCAPED.glyph_count(), 4);
    assert_ne!(BAKED_ROBOTO_ESCAPED.lookup_glyph_index('\u{00b0}'), 0);
    assert_eq!(BAKED_ROBOTO_ESCAPED.lookup_glyph_index('u'), 0);
    assert_eq!(BAKED_ROBOTO_ESCAPED.lookup_glyph_index('\\'), 0);

    assert_eq!(BAKED_ROBOTO_RAW.glyph_count(), 4);
    assert_ne!(BAKED_ROBOTO_RAW.lookup_glyph_index('\\'), 0);
}

#[test]
fn baked_subset_tolerates_repeated_characters() {
    assert_eq!(BAKED_ROBOTO_ESCAPED.glyph_count(), BAKED_ROBOTO_REPEAT.glyph_count());
}

fontdue_font_from_file!(BAKED_ROBOTO_REPEAT, "../resources/fonts/Roboto-Regular.ttf", scale: 32, chars: "AABB\u{00b0}");

/// The subsets number their glyphs apart, so a cache keyed on the config must not mix them up.
#[test]
fn subsets_of_one_font_do_not_share_configs() {
    use fontdue::layout::{CoordinateSystem, Layout, TextStyle};
    let key = |font: &dyn FontRepr, text: &str| {
        let mut layout: Layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.append(&[font], &TextStyle::new(text, 32.0, 0));
        layout.glyphs()[0].key
    };
    let (a, b) = (key(&BAKED_ROBOTO_ESCAPED, "A"), key(&BAKED_ROBOTO_RAW, "\\"));
    assert_eq!(a.glyph_index, 1);
    assert_ne!(a.font_hash, b.font_hash);
}

fontdue_font_from_file!(BAKED_VIBES, "../resources/fonts/GreatVibes-Regular.otf", scale: 32);
// None of the font's kerned pairs is left.
fontdue_font_from_file!(BAKED_VIBES_ZERO, "../resources/fonts/GreatVibes-Regular.otf", scale: 32, chars: "0");
fontdue_font_from_file!(BAKED_VIBES_SOME, "../resources/fonts/GreatVibes-Regular.otf", scale: 32, chars: "PoTi.");

#[test]
fn baked_fonts_look_up_as_the_runtime_font() {
    let runtime = Font::from_bytes(
        &include_bytes!("../resources/fonts/GreatVibes-Regular.otf")[..],
        FontSettings::default(),
    )
    .unwrap();
    for character in '\0'..='\u{ffff}' {
        assert_eq!(BAKED_VIBES.lookup_glyph_index(character), runtime.lookup_glyph_index(character));
    }
}

fontdue_font_from_file!(BAKED_ROBOTO_UNKERNED, "../resources/fonts/Roboto-Regular.ttf", scale: 32, kerning: false);

/// Great Vibes has a `kern` table, and Roboto has a `GPOS` table alone.
#[test]
fn baked_fonts_kern_as_the_runtime_font() {
    let baked: [(&[u8], &dyn FontRepr, &dyn FontRepr, &str); 2] = [
        (
            include_bytes!("../resources/fonts/GreatVibes-Regular.otf"),
            &BAKED_VIBES,
            &BAKED_VIBES_SOME,
            "PoTi.",
        ),
        (
            include_bytes!("../resources/fonts/Roboto-Regular.ttf"),
            &BAKED_ROBOTO,
            &BAKED_ROBOTO_ASCII,
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
        ),
    ];
    for (data, whole, some, characters) in baked {
        let runtime = Font::from_bytes(data, FontSettings::default()).unwrap();
        let mut kerned = 0;
        for left in 0..runtime.glyph_count() {
            for right in 0..runtime.glyph_count() {
                let kerning = runtime.kerning(left, right);
                assert_eq!(whole.kerning(left, right), kerning, "{left} {right}");
                kerned += kerning.is_some() as usize;
            }
        }
        assert!(kerned > 0);
        let mut kept = 0;
        for (left, right) in characters.chars().flat_map(|l| characters.chars().map(move |r| (l, r))) {
            let kerning = runtime.horizontal_kern(left, right, 20.0);
            assert_eq!(some.horizontal_kern(left, right, 20.0), kerning, "{left}{right}");
            kept += kerning.is_some() as usize;
        }
        assert!(kept > 0);
    }
    assert_eq!(BAKED_VIBES_ZERO.horizontal_kern('0', '0', 20.0), None);
    assert_eq!(BAKED_ROBOTO_UNKERNED.horizontal_kern('L', 'T', 20.0), None);
}

fn roboto() -> Font {
    Font::from_bytes(&include_bytes!("../resources/fonts/Roboto-Regular.ttf")[..], FontSettings::default())
        .unwrap()
}

#[test]
fn invalid_px_panics_instead_of_writing_out_of_bounds() {
    // 1e20 used to saturate the width to usize::MAX while the height truncated to 0, so the
    // raster allocated three floats for a glyph it then indexed at 1e19.
    for px in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -32.0, 1e20, 1e30] {
        let font = roboto();
        assert!(
            std::panic::catch_unwind(move || font.metrics('A', px)).is_err(),
            "metrics should reject px = {px}"
        );
        let font = roboto();
        assert!(
            std::panic::catch_unwind(move || {
                let mut raster = fontdue::raster::Raster::empty();
                font.rasterize(&mut raster, 'A', px).1.len()
            })
            .is_err(),
            "rasterize should reject px = {px}"
        );
    }
}

/// Flattening for a negative scale would never end.
#[test]
fn a_scale_that_is_not_positive_is_an_error() {
    let data = &include_bytes!("../resources/fonts/Roboto-Regular.ttf")[..];
    for scale in [0.0, -1.0, f32::INFINITY, f32::NAN] {
        let settings = FontSettings {
            scale,
            ..FontSettings::default()
        };
        assert!(Font::from_bytes(data, settings).is_err(), "{scale}");
        assert!(fontdue::LazyFont::from_bytes(data, settings).is_err(), "{scale}");
    }
}

/// A raster that failed to resize is empty, so a later draw cannot trust a size it does not have.
#[test]
fn a_failed_resize_leaves_the_raster_empty() {
    use fontdue::raster::Raster;
    let mut store = [0.0; 12];
    let mut raster = Raster::from_slice(&mut store, 3, 3).unwrap();
    let resized = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| raster.resize(100, 100)));
    assert!(resized.is_err());
    assert_eq!((raster.width(), raster.height()), (0, 0));
    assert!(std::panic::catch_unwind(|| Raster::new(0, 1 << 40)).is_err());
}

#[test]
fn extreme_but_valid_px_still_renders() {
    let font = roboto();
    for px in [0.0, 1.0, 2000.0] {
        let mut raster = fontdue::raster::Raster::empty();
        let (metrics, bitmap) = font.rasterize(&mut raster, 'A', px);
        assert_eq!(bitmap.len(), metrics.width * metrics.height, "px = {px}");
    }
}

/// Replays a font's own contours as a streaming source, in half font units so the unit is
/// exercised. Halving is exact, so renders must match the stored points exactly.
struct ReplayedFont(Font);

/// A glyph's contours as path events, with every coordinate scaled by `k`.
fn events(g: &fontdue::Glyph, k: f32) -> Vec<fontdue::PathEvent> {
    let mut out = Vec::new();
    let mut start = 0;
    for &end in g.contours() {
        for (i, &[x, y]) in g.points()[start..end as usize].iter().enumerate() {
            let p = [x * k, y * k];
            out.push(if i == 0 {
                fontdue::PathEvent::MoveTo(p)
            } else {
                fontdue::PathEvent::LineTo(p)
            });
        }
        start = end as usize;
    }
    out
}

// SAFETY: the points are the font's own, which lie inside its bounds, halved along with the
// bounds. Halving is exact, and `sources_render_like_stored_lines` checks that every coordinate
// stays zero or at least `SMALLEST_COORDINATE` after it.
unsafe impl fontdue::OutlineSource for ReplayedFont {
    fn info(&self, glyph: u16) -> fontdue::OutlineInfo {
        let g = &self.0.internal_glyph_slice()[glyph as usize];
        let b = g.bounds();
        fontdue::OutlineInfo {
            bounds: fontdue::OutlineBounds {
                xmin: b.xmin / 2.0,
                ymin: b.ymin / 2.0,
                width: b.width / 2.0,
                height: b.height / 2.0,
            },
            unit: 2.0,
            advance_width: g.advance_width(),
            advance_height: g.advance_height(),
        }
    }

    fn visit(&self, glyph: u16, f: &mut dyn FnMut(fontdue::PathEvent)) {
        for event in fontdue::PathSource::points(self, glyph) {
            f(event);
        }
    }
}

// SAFETY: the same outline `visit` passes, which lies inside the halved bounds.
unsafe impl fontdue::PathSource for ReplayedFont {
    type Points<'a> = std::vec::IntoIter<fontdue::PathEvent>;

    fn points(&self, glyph: u16) -> Self::Points<'_> {
        events(&self.0.internal_glyph_slice()[glyph as usize], 0.5).into_iter()
    }
}

/// The segments a path draws: each `LineTo` from the point before it.
fn segments(events: impl Iterator<Item = fontdue::PathEvent>) -> Vec<[f32; 4]> {
    let (mut out, mut last) = (Vec::new(), [0.0, 0.0]);
    for event in events {
        match event {
            fontdue::PathEvent::MoveTo(p) => last = p,
            fontdue::PathEvent::LineTo(p) => {
                out.push([last[0], last[1], p[0], p[1]]);
                last = p;
            }
        }
    }
    out
}

/// Contours that do not end on their first point.
fn open_contours(events: impl Iterator<Item = fontdue::PathEvent>) -> usize {
    let (mut open, mut first, mut last) = (0, None, [0.0f32, 0.0]);
    for event in events {
        match event {
            fontdue::PathEvent::MoveTo(p) => {
                open += first.is_some_and(|f| f != last) as usize;
                (first, last) = (Some(p), p);
            }
            fontdue::PathEvent::LineTo(p) => last = p,
        }
    }
    open + first.is_some_and(|f| f != last) as usize
}

#[test]
fn sources_render_like_stored_lines() {
    let font = roboto();
    for g in font.internal_glyph_slice() {
        for &[x, y] in g.points() {
            for v in [x / 2.0, y / 2.0] {
                assert!(v == 0.0 || v >= fontdue::SMALLEST_COORDINATE, "ReplayedFont breaks its contract");
            }
        }
    }
    let source = ReplayedFont(roboto());
    let (mut want, mut generic, mut dynamic) = (
        fontdue::raster::Raster::empty(),
        fontdue::raster::Raster::empty(),
        fontdue::raster::Raster::empty(),
    );
    for index in 0..font.glyph_count() {
        for (px, columns) in [(12.0, Pixel), (32.0, Pixel), (32.0, Subpixel)] {
            let scale = font.scale_factor(px);
            let stored = font.get_glyph_at_index(index);
            let m = fontdue::rasterize_inner(&mut want, &stored, scale, columns);
            let g = fontdue::rasterize_source(&mut generic, &source, index, scale, columns);
            let d = fontdue::rasterize_inner(
                &mut dynamic,
                &fontdue::GlyphRef::from_source(&source, index),
                scale,
                columns,
            );
            let want: Vec<u8> = want.coverage().to_vec();
            assert_eq!((m, &want), (g, &generic.coverage().to_vec()), "glyph {index} at {px} px {columns:?}");
            assert_eq!((m, &want), (d, &dynamic.coverage().to_vec()), "glyph {index} at {px} px {columns:?}");
        }
    }
}

fontdue_font_from_file!(STORE_ROBOTO, "../resources/fonts/Roboto-Regular.ttf", scale: 32, store: true);

/// A store baked by the macro renders within the quantization's error of the raw baked lines, at
/// the same bitmap size.
#[test]
fn store_renders_within_tolerance_of_raw_baked() {
    let (raw, store) = (&BAKED_ROBOTO, &STORE_ROBOTO);
    assert_eq!(raw.glyph_count(), store.glyph_count());
    let (mut a, mut b) = (fontdue::raster::Raster::empty(), fontdue::raster::Raster::empty());
    let (mut max, mut sum, mut n) = (0u8, 0u64, 0u64);
    for index in 0..raw.glyph_count() {
        for px in [12.0, 32.0, 64.0] {
            let (ma, ba) = raw.rasterize_indexed(&mut a, index, px);
            let (mb, bb) = store.rasterize_indexed(&mut b, index, px);
            assert_eq!((ma.width, ma.height), (mb.width, mb.height), "glyph {index} at {px} px");
            for (x, y) in ba.iter().zip(&*bb) {
                let d = x.abs_diff(*y);
                max = max.max(d);
                sum += d as u64;
                n += 1;
            }
        }
    }
    let mean = sum as f64 / n as f64;
    // Measured at max 1, mean 0.0026 on a 1/16 grid.
    assert!(max <= 1 && mean < 0.003, "max {max}, mean {mean}");
}

/// The macro's generic override and `GlyphRef`'s dynamic dispatch draw the same bytes.
#[test]
fn store_generic_and_dyn_agree() {
    let font = &STORE_ROBOTO;
    let (mut a, mut b) = (fontdue::raster::Raster::empty(), fontdue::raster::Raster::empty());
    for index in 0..font.glyph_count() {
        for (px, columns) in [(12.0, Pixel), (32.0, Pixel), (32.0, Subpixel)] {
            let generic: Vec<u8> = if columns == Pixel {
                font.rasterize_indexed(&mut a, index, px).1.to_vec()
            } else {
                font.rasterize_indexed_subpixel(&mut a, index, px).1.to_vec()
            };
            let glyph = font.get_glyph_at_index(index);
            fontdue::rasterize_inner(&mut b, &glyph, font.scale_factor(px), columns);
            assert_eq!(generic, b.coverage().to_vec(), "glyph {index} at {px} px {columns:?}");
        }
    }
}

/// A store encoded at run time, as the macro does.
fn encoded_roboto() -> Vec<u32> {
    use fontdue::store::encode;
    let font = roboto();
    let inputs: Vec<_> = font.internal_glyph_slice().iter().map(|g| encode::glyph_input(g, 4)).collect();
    encode::encode(&inputs, 4)
}

/// A glyph of one contour, in sixteenths of a font unit.
fn one_contour(chain: Vec<(i32, i32)>, width: u16, height: u16) -> fontdue::store::encode::GlyphInput {
    fontdue::store::encode::GlyphInput {
        chains: vec![chain],
        bounds: fontdue::OutlineBounds {
            xmin: 0.0,
            ymin: 0.0,
            width: f32::from(width) / 16.0,
            height: f32::from(height) / 16.0,
        },
        advance_width: 0.0,
    }
}

fn store_check(words: &[u32]) -> Option<fontdue::store::Error> {
    fontdue::store::Store::new(words).err()
}

/// Every decoded segment meets `OutlineSource`'s contract: its points lie inside its glyph's
/// bounds, and its deltas are zero or normal. The raster is sized from the bounds and writes
/// without checks, so a point outside them would write out of bounds.
#[test]
fn store_points_lie_inside_bounds() {
    use fontdue::store::Store;
    let words = encoded_roboto();
    let store = Store::new(&words).unwrap();
    for g in 0..store.glyph_count() {
        let b = store.grid_bounds(g);
        for [x0, y0, x1, y1] in segments(store.points(g)) {
            for (x, y) in [(x0, y0), (x1, y1)] {
                assert!((0.0..=b.width).contains(&x) && (0.0..=b.height).contains(&y), "glyph {g}");
            }
            for d in [x1 - x0, y1 - y0] {
                assert!(d == 0.0 || d.is_normal(), "glyph {g} yielded a delta the contract forbids");
            }
        }
    }
}

/// `Store::new`'s walk is what makes the unchecked reads and writes sound, so it has to reject a
/// store whose decoding would leave the stream or whose points would leave their bounds. So must a
/// malformed table, which every constructor checks.
#[test]
fn corrupt_stores_are_rejected() {
    use fontdue::store::{encode, Error, Store};
    let words = encoded_roboto();
    assert_eq!(store_check(&words), None, "the unmodified store must parse");
    let store = Store::new(&words).unwrap();
    let parts = store.parts();
    let word_of = |s: &[u32]| (s.as_ptr() as usize - words.as_ptr() as usize) / 4;
    let (pools_at, glyphs_at, stream_at) =
        (word_of(parts.pool_offsets), word_of(parts.glyphs), word_of(parts.words));

    let mut far_pool = words.clone();
    far_pool[pools_at] = u32::MAX;
    assert_eq!(store_check(&far_pool), Some(Error::Corrupt));

    let mut far_glyph = words.clone();
    far_glyph[glyphs_at] = 0x7fff_fff0;
    assert_eq!(store_check(&far_glyph), Some(Error::Corrupt));

    // Two stream words, with the length field to match, so real glyphs overrun.
    let mut short = words[..stream_at + 2].to_vec();
    short[stream_at - 1] = 2;
    assert_eq!(store_check(&short), Some(Error::Corrupt));

    // A recorded size smaller than the points reach: the raster is sized from it. Five words per
    // glyph record, the size fourth.
    let g = (0..store.glyph_count()).find(|&g| store.points(g).next().is_some()).unwrap() as usize;
    let mut small = words.clone();
    small[glyphs_at + 5 * g + 3] = 0;
    assert_eq!(store_check(&small), Some(Error::Corrupt));

    // Its place and advance, which the draw would panic on or pass along.
    for (field, value) in [(1, f32::NAN), (2, f32::NEG_INFINITY), (4, f32::INFINITY)] {
        let mut far = words.clone();
        far[glyphs_at + 5 * g + field] = value.to_bits();
        assert_eq!(store_check(&far), Some(Error::Corrupt), "word {field} of a glyph");
    }

    // The step table's first entry, after two words: a code of no length, then slow entries whose code
    // is longer than the lookahead and whose dx is wider than the format has.
    for bad in [0, 1 << 31 | 9 << 16, 1 << 31 | 8 << 16 | 25] {
        let mut model = words.clone();
        model[2..5].copy_from_slice(&[0, 0, bad]);
        assert_eq!(store_check(&model), Some(Error::BadModel), "{bad:#x}");
    }

    // Each check of the walk alone. The words after the step table are the pool's one entry and the
    // glyph's record. Its one step is of zeros, which is what a read outside the stream gives.
    let still = encode::encode(&[one_contour(vec![(0, 0), (0, 0)], 0, 0)], 4);
    let pool = 2 + 3 * 256;
    assert_eq!(store_check(&still), None);
    let mut outside = still.clone();
    outside[pool] |= 1 << 20;
    assert_eq!(store_check(&outside), Some(Error::Corrupt));
    // The contour starts inside the narrower bounds and leaves them.
    let mut narrow = encode::encode(&[one_contour(vec![(0, 0), (5, 7), (0, 0)], 5, 7)], 4);
    assert_eq!(store_check(&narrow), None);
    narrow[pool + 1 + 3] = 4 | 7 << 16;
    assert_eq!(store_check(&narrow), Some(Error::Corrupt));
    // The contour starts outside them, and its one step comes inside.
    let mut start = encode::encode(&[one_contour(vec![(5, 7), (0, 0)], 5, 7)], 4);
    assert_eq!(store_check(&start), None);
    start[pool + 1 + 3] = 4 | 7 << 16;
    assert_eq!(store_check(&start), Some(Error::Corrupt));

    // The first word's fields, one at a time: the version, the grid's shift, and the widths of an id and
    // of a coordinate.
    for (field, value) in [(0, 0), (1, 17), (2, 0), (2, 17), (3, 0), (3, 17)] {
        let mut head = still[0].to_le_bytes();
        head[field] = value;
        let mut bad = still.clone();
        bad[0] = u32::from_le_bytes(head);
        let error = if field == 0 {
            Error::Version
        } else {
            Error::BadModel
        };
        assert_eq!(store_check(&bad), Some(error), "field {field} set to {value}");
    }
}

/// A store decodes to the points it was given, by each way a step is coded: whole in the lookahead
/// table, by a symbol there with the values after it, and by the escape.
#[test]
fn a_store_decodes_to_the_points_it_encodes() {
    use fontdue::{store::encode, store::Store, PathEvent};
    let round_trip = |glyphs: &[encode::GlyphInput]| {
        let words = encode::encode(glyphs, 4);
        let store = Store::new(&words).unwrap();
        for (g, glyph) in glyphs.iter().enumerate() {
            let mut chains: Vec<Vec<(i32, i32)>> = Vec::new();
            for event in store.points(g as u16) {
                match event {
                    PathEvent::MoveTo([x, y]) => chains.push(vec![(x as i32, y as i32)]),
                    PathEvent::LineTo([x, y]) => chains.last_mut().unwrap().push((x as i32, y as i32)),
                }
            }
            assert_eq!(chains, glyph.chains, "glyph {g}");
        }
        store.parts().steps.map(|[_, _, c]| c)
    };
    let slow = |c: &u32| c >> 31 == 1;
    let escape = |c: &u32| slow(c) && c & 0xffff == 0xffff;

    // More kinds of step than the table has room for.
    let size = |i: i32| {
        if i < 10 {
            1 << i
        } else {
            -(1 << (i - 10))
        }
    };
    let steps = (0..400).map(|i| (size(i / 20), size(i % 20)));
    let spokes = steps.flat_map(|(dx, dy)| [(600 + dx, 600 + dy), (600, 600)]);
    let table = round_trip(&[one_contour([(600, 600)].into_iter().chain(spokes).collect(), 1200, 1200)]);
    assert!(table.iter().any(escape) && !table.iter().all(slow));

    // Steps of 16 bits each way, up and down, are too long for one read when their codes are three bits,
    // which the common small steps make them.
    let small = (0..8).map(|i| (i, i));
    let chain = small.chain([(65535, 40000), (7, 7), (3, 65535), (3, 7), (0, 0)]).collect();
    let table = round_trip(&[one_contour(chain, 65535, 65535)]);
    assert!(table.iter().any(|c| slow(c) && !escape(c)));
}

/// A transformed draw gives horizontal edges vertical extent, so every source has to keep them:
/// without them a contour is open and its coverage leaks along the rows it should close.
#[test]
fn every_glyph_is_closed_contours() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/resources/fonts");
    let mut horizontal = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if !matches!(path.extension().and_then(|e| e.to_str()), Some("ttf" | "otf")) {
            continue;
        }
        let font = Font::from_bytes(std::fs::read(&path).unwrap(), FontSettings::default()).unwrap();
        for (i, g) in font.internal_glyph_slice().iter().enumerate() {
            let b = g.bounds();
            for &[x, y] in g.points() {
                assert!((0.0..=b.width).contains(&x) && (0.0..=b.height).contains(&y), "{path:?} glyph {i}");
            }
            horizontal += segments(events(g, 1.0).into_iter()).iter().filter(|s| s[1] == s[3]).count();
            assert_eq!(open_contours(events(g, 1.0).into_iter()), 0, "{path:?} glyph {i}");
        }
    }
    assert!(horizontal > 0);

    use fontdue::store::Store;
    let words = encoded_roboto();
    let store = Store::new(&words).unwrap();
    for g in 0..store.glyph_count() {
        assert_eq!(open_contours(store.points(g)), 0, "store glyph {g}");
    }
}
