use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

use fontdue::{CharRun, Font, FontRepr, FontSettings, GridGlyph, LineMetrics, OutlineInfo, font::Glyph};
use proc_macro2::{Literal, TokenStream, TokenTree};
use quote::{ToTokens, quote};

/// Bakes a font into statics: `pub static NAME: fontdue::BakedFont`, ready to draw without parsing.
///
/// ```ignore
/// fontdue_font_from_file!(BODY_FONT, "path/to/font.ttf", scale: 24, chars: "0123456789:");
/// ```
///
/// The path is relative to the file the macro is called in. The options, in any order:
///
/// - `scale:` the size in px per em the curves are flattened for, 40 by default. Larger text shows
///   facets, and a larger scale costs points.
/// - `chars:` the only characters to keep, besides `.notdef`. Their glyphs are numbered in
///   character order, not as the font numbers them.
/// - `store: true` compresses the outlines, which are then slower to draw. Its tables have a fixed
///   cost of about 3 KB, so it pays off for whole fonts and not for a hundred glyphs.
/// - `grid:` with `store: true`, how many steps the store divides a font unit into, 16 by default.
///
/// Without `store:`, points are 16-bit on the coarsest grid of a power of two that holds them all
/// exactly. When a font's points need a finer grid than 16 bits can span, they are rounded to the
/// finest one that fits: 1/16 of a font unit or finer for glyphs up to 2,000 units each way.
#[proc_macro]
pub fn fontdue_font_from_file(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let caller = proc_macro::Span::call_site().local_file().unwrap();
    bake(input.into(), caller).into()
}

struct Arguments {
    name: proc_macro2::Ident,
    path: PathBuf,
    settings: FontSettings,
    /// In order, without repeats.
    chars: Option<Vec<char>>,
    /// The compressed store's steps in a font unit, if it is wanted.
    store: Option<u32>,
}

impl Arguments {
    fn parse(input: TokenStream, mut caller: PathBuf) -> Self {
        let mut tokens = input.into_iter().peekable();
        let Some(TokenTree::Ident(name)) = tokens.next() else {
            panic!("the first argument is the name of the static to declare");
        };
        let punctuation = |tokens: &mut dyn Iterator<Item = TokenTree>, expected: char| {
            assert!(
                matches!(tokens.next(), Some(TokenTree::Punct(p)) if p.as_char() == expected),
                "expected `{expected}`"
            );
        };
        punctuation(&mut tokens, ',');
        let Some(TokenTree::Literal(path)) = tokens.next() else {
            panic!("the second argument is the font file's path, a string literal");
        };
        caller.pop();
        let path = caller.join(string(&path));

        let mut settings = FontSettings::default();
        let (mut chars, mut store, mut grid) = (None, false, None);
        while tokens.peek().is_some() {
            punctuation(&mut tokens, ',');
            let option = match tokens.next() {
                None => break,
                Some(TokenTree::Ident(option)) => option.to_string(),
                Some(other) => panic!("expected an option, not `{other}`"),
            };
            punctuation(&mut tokens, ':');
            let value = tokens.next().unwrap_or_else(|| panic!("`{option}:` has no value"));
            match (option.as_str(), value) {
                ("scale", TokenTree::Literal(value)) => {
                    settings.scale = value.to_string().parse().expect("scale: takes a number");
                }
                ("chars", TokenTree::Literal(value)) => {
                    let mut wanted: Vec<char> = string(&value).chars().collect();
                    wanted.sort_unstable();
                    wanted.dedup();
                    chars = Some(wanted);
                }
                ("store", TokenTree::Ident(value)) => {
                    store = value.to_string().parse().expect("store: takes true or false");
                }
                ("grid", TokenTree::Literal(value)) => {
                    let steps: u32 = value.to_string().parse().expect("grid: takes an integer, such as 16");
                    assert!(
                        steps.is_power_of_two() && steps <= 1 << 16,
                        "grid: takes a power of two up to 65536"
                    );
                    grid = Some(steps);
                }
                (option, value) => panic!("`{option}: {value}` is not an option this macro has"),
            }
        }
        assert!(store || grid.is_none(), "grid: only applies with store: true");
        Arguments {
            name,
            path,
            settings,
            chars,
            store: store.then(|| grid.unwrap_or(16)),
        }
    }
}

/// The value of a string literal, escapes and raw strings included.
fn string(literal: &Literal) -> String {
    match litrs::StringLit::try_from(literal) {
        Ok(literal) => literal.value().to_string(),
        Err(error) => panic!("expected a string literal: {error}"),
    }
}

fn option(value: Option<impl ToTokens>) -> TokenStream {
    match value {
        Some(value) => quote! { ::core::option::Option::Some(#value) },
        None => quote! { ::core::option::Option::None },
    }
}

fn line_metrics(metrics: Option<LineMetrics>) -> TokenStream {
    option(metrics.map(|metrics| {
        let LineMetrics {
            ascent,
            descent,
            line_gap,
            new_line_size,
        } = metrics;
        quote! {
            ::fontdue::LineMetrics {
                ascent: #ascent,
                descent: #descent,
                line_gap: #line_gap,
                new_line_size: #new_line_size
            }
        }
    }))
}

/// Declares `static NAME: [T; N]` for the values, named because a linker script may place
/// anonymous and mergeable constants in RAM, as esp-hal's does.
fn table(name: &str, item: TokenStream, values: impl IntoIterator<Item = impl ToTokens>) -> TokenStream {
    let name = quote::format_ident!("{name}");
    let values: Vec<_> = values.into_iter().collect();
    let count = values.len();
    quote! { static #name: [#item; #count] = [#(#values),*]; }
}

fn bake(input: TokenStream, caller: PathBuf) -> TokenStream {
    let Arguments {
        name,
        path,
        settings,
        chars,
        store,
    } = Arguments::parse(input, caller);
    let unreadable = |error| panic!("cannot read the font at {}: {error}", path.display());
    let data = std::fs::read(&path).unwrap_or_else(unreadable);
    let font = Font::from_bytes(data, settings)
        .unwrap_or_else(|error| panic!("cannot use the font at {}: {error}", path.display()));

    // Which of the font's glyphs are kept, in their new order, and which characters.
    let subset = chars.is_some();
    let mut characters = chars.unwrap_or_else(|| font.chars().keys().copied().collect());
    characters.retain(|character| font.chars().contains_key(character));
    characters.sort_unstable();
    let mut kept: Vec<u16> = Vec::new();
    if subset {
        kept.push(0);
        for character in &characters {
            let index = font.chars()[character].get();
            if !kept.contains(&index) {
                kept.push(index);
            }
        }
    } else {
        kept.extend(0..font.glyph_count());
    }
    let renumbered: HashMap<u16, u16> = kept.iter().zip(0..).map(|(&old, new)| (old, new)).collect();
    let glyphs: Vec<&Glyph> =
        kept.iter().map(|&index| &font.internal_glyph_slice()[index as usize]).collect();

    let runs =
        runs(characters.iter().map(|c| (*c as u32, renumbered[&font.chars()[c].get()]))).into_iter().map(
            |CharRun {
                 first,
                 glyph,
                 len,
             }| quote! { ::fontdue::CharRun { first: #first, glyph: #glyph, len: #len } },
        );
    let mut kerning: Vec<(u32, i16)> = font
        .internal_horizontal_kern_map()
        .iter()
        .flatten()
        .filter_map(|(pair, &value)| {
            let left = renumbered.get(&((pair >> 16) as u16))?;
            let right = renumbered.get(&(*pair as u16))?;
            Some((u32::from(*left) << 16 | u32::from(*right), value))
        })
        .collect();
    kerning.sort_unstable();
    let vertical = glyphs.iter().any(|glyph| glyph.advance_height() != 0.0);
    let heights = glyphs.iter().filter(|_| vertical).map(|glyph| glyph.advance_height() as u16);

    let tables = [
        table("CHARACTERS", quote! { ::fontdue::CharRun }, runs),
        table("KERNED_PAIRS", quote! { u32 }, kerning.iter().map(|(pair, _)| pair)),
        table("KERNING", quote! { i16 }, kerning.iter().map(|(_, value)| value)),
        table("ADVANCE_HEIGHTS", quote! { u16 }, heights),
    ];
    let (kind, outline_tables, outlines, infos) = match store {
        Some(grid) => stored(&glyphs, grid),
        None => gridded(&glyphs),
    };

    // Two subsets number their glyphs apart, so what keys a cache on the hash must tell them apart.
    let mut hash = DefaultHasher::new();
    (font.file_hash(), settings.scale.to_bits(), store, &kept).hash(&mut hash);
    let file_hash = hash.finish() as u32;
    let font_name = option(font.name());
    let units_per_em = font.units_per_em();
    let horizontal_line_metrics = line_metrics(font.horizontal_line_metrics_em());
    let vertical_line_metrics = line_metrics(font.vertical_line_metrics_em());
    let glyph_count = glyphs.len() as u16;
    let diagonal = longest_diagonal(&infos);
    // The caller's file is known relative to where the compiler runs, and `include_bytes!` takes a path
    // relative to the caller's file.
    let path = path.canonicalize().unwrap();
    let path = path.to_str().expect("the font's path is not UTF-8");
    quote! {
        // Has cargo build the font again when its file changes. Nothing reads the bytes, so they
        // are not linked.
        const _: &[u8] = ::core::include_bytes!(#path);

        #[allow(non_upper_case_globals)]
        pub static #name: ::fontdue::BakedFont<#kind> = {
            #(#tables)*
            #outline_tables
            ::fontdue::BakedFont {
                name: #font_name,
                file_hash: #file_hash as usize,
                units_per_em: #units_per_em,
                horizontal_line_metrics: #horizontal_line_metrics,
                vertical_line_metrics: #vertical_line_metrics,
                characters: &CHARACTERS,
                kerned_pairs: &KERNED_PAIRS,
                kerning: &KERNING,
                advance_heights: &ADVANCE_HEIGHTS,
                glyph_count: #glyph_count,
                diagonal: #diagonal,
                outlines: #outlines,
            }
        };
    }
}

/// Characters in order with their glyphs, as runs where both count up together.
fn runs(characters: impl Iterator<Item = (u32, u16)>) -> Vec<CharRun> {
    let mut runs: Vec<CharRun> = Vec::new();
    for (character, glyph) in characters {
        match runs.last_mut() {
            Some(run)
                if run.first + u32::from(run.len) == character
                    && run.glyph.checked_add(run.len) == Some(glyph)
                    && run.len < u16::MAX =>
            {
                run.len += 1
            }
            _ => runs.push(CharRun {
                first: character,
                glyph,
                len: 1,
            }),
        }
    }
    runs
}

/// The longest diagonal of any glyph's bounds in font units, rounded up, so that the device's
/// product is never below the exact one.
fn longest_diagonal(infos: &[OutlineInfo]) -> f32 {
    let longest = infos
        .iter()
        .map(|info| f64::from(info.bounds.width).hypot(f64::from(info.bounds.height)) * f64::from(info.unit))
        .fold(0.0, f64::max);
    let rounded = longest as f32;
    if f64::from(rounded) < longest {
        rounded.next_up()
    } else {
        rounded
    }
}

/// The type, statics, value and infos of the glyphs' outlines.
type Outlines = (TokenStream, TokenStream, TokenStream, Vec<OutlineInfo>);

/// Where `items` already appear in `pool`, or where they now do after being appended.
fn share<T: PartialEq + Copy>(pool: &mut Vec<T>, items: &[T]) -> usize {
    if items.is_empty() {
        return 0;
    }
    if let Some(start) = pool.windows(items.len()).position(|w| w == items) {
        return start;
    }
    pool.extend_from_slice(items);
    pool.len() - items.len()
}

/// A glyph's outline in whole steps of a grid.
struct OnGrid {
    xmin: i64,
    ymin: i64,
    width: i64,
    height: i64,
    points: Vec<[i64; 2]>,
    /// Whether nothing was rounded.
    exact: bool,
}

/// `glyph` on a grid of `steps` to a font unit. Edges and points are rounded from where they lie
/// in the font, not from the glyph's corner, so they stay in order: no point leaves the bounds.
fn on_grid(glyph: &Glyph, steps: f64) -> OnGrid {
    let mut exact = true;
    let mut snap = |value: f64| {
        let snapped = (value * steps).round();
        exact &= snapped == value * steps;
        snapped as i64
    };
    let bounds = glyph.bounds();
    let (left, bottom) = (f64::from(bounds.xmin), f64::from(bounds.ymin));
    let (right, top) = (left + f64::from(bounds.width), bottom + f64::from(bounds.height));
    let (xmin, xmax, ymin, ymax) = (snap(left), snap(right), snap(bottom), snap(top));
    let points = glyph
        .points()
        .iter()
        .map(|&[x, y]| [snap(left + f64::from(x)) - xmin, ymax - snap(top - f64::from(y))])
        .collect();
    OnGrid {
        xmin,
        ymin,
        width: xmax - xmin,
        height: ymax - ymin,
        points,
        exact,
    }
}

impl OnGrid {
    fn fits(&self) -> bool {
        let corner = |v| i16::try_from(v).is_ok();
        let size = |v| u16::try_from(v).is_ok();
        corner(self.xmin) && corner(self.ymin) && size(self.width) && size(self.height)
    }
}

/// The glyphs as `GridPoints`, each a range of one static of points and one of contours, shared
/// with any glyph whose values are the same.
fn gridded(glyphs: &[&Glyph]) -> Outlines {
    let fitting = (0..=16).map_while(|shift| {
        let steps = f64::from(1u32 << shift);
        let glyphs: Vec<OnGrid> = glyphs.iter().map(|glyph| on_grid(glyph, steps)).collect();
        glyphs.iter().all(OnGrid::fits).then_some((1.0 / steps as f32, glyphs))
    });
    let mut best = None;
    for (unit, glyphs) in fitting {
        let exact = glyphs.iter().all(|glyph| glyph.exact);
        best = Some((unit, glyphs));
        if exact {
            break;
        }
    }
    let (unit, snapped) = best.expect("the font's glyphs are too large for 16-bit points; use store: true");

    let (mut points, mut contours) = (Vec::new(), Vec::new());
    let records: Vec<GridGlyph> = glyphs
        .iter()
        .zip(&snapped)
        .map(|(glyph, on_grid)| {
            let small = |value: i64| value as u16; // `fits` checked the size, which bounds the points.
            let outline: Vec<[u16; 2]> = on_grid.points.iter().map(|p| p.map(small)).collect();
            let ends = [glyph.contours().len() as u32].into_iter().chain(glyph.contours().iter().copied());
            let ends: Vec<u16> = ends
                .map(|end| end.try_into().expect("a glyph has over 65,535 points; use store: true"))
                .collect();
            GridGlyph {
                xmin: on_grid.xmin as i16,
                ymin: on_grid.ymin as i16,
                width: small(on_grid.width),
                height: small(on_grid.height),
                advance_width: glyph.advance_width() as u16,
                contours: share(&mut contours, &ends)
                    .try_into()
                    .expect("the font has too many contours for 16-bit points; use store: true or chars:"),
                points: share(&mut points, &outline) as u32,
            }
        })
        .collect();
    let infos = snapped
        .iter()
        .map(|glyph| OutlineInfo {
            bounds: fontdue::OutlineBounds {
                xmin: glyph.xmin as f32,
                ymin: glyph.ymin as f32,
                width: glyph.width as f32,
                height: glyph.height as f32,
            },
            unit,
            advance_width: 0.0,
            advance_height: 0.0,
        })
        .collect();
    let records = records.iter().map(
        |GridGlyph {
             xmin,
             ymin,
             width,
             height,
             advance_width,
             contours,
             points,
         }| {
            quote! {
                ::fontdue::GridGlyph {
                    xmin: #xmin,
                    ymin: #ymin,
                    width: #width,
                    height: #height,
                    advance_width: #advance_width,
                    contours: #contours,
                    points: #points
                }
            }
        },
    );
    let tables = [
        table("GLYPHS", quote! { ::fontdue::GridGlyph }, records),
        table("CONTOURS", quote! { u16 }, contours),
        table("POINTS", quote! { [u16; 2] }, points.iter().map(|[x, y]| quote! { [#x, #y] })),
    ];
    let value = quote! {
        // SAFETY: the macro placed every point inside its glyph's bounds, on a grid of 2^-16 or more.
        unsafe {
            ::fontdue::GridPoints::new(::fontdue::GridParts {
                unit: #unit,
                glyphs: &GLYPHS,
                contours: &CONTOURS,
                points: &POINTS,
            })
        }
    };
    (quote! { ::fontdue::GridPoints }, quote! { #(#tables)* }, value, infos)
}

/// The glyphs as a compressed store.
fn stored(glyphs: &[&Glyph], grid: u32) -> Outlines {
    use fontdue::OutlineSource;
    use fontdue::store::{Store, encode};
    let shift = grid.trailing_zeros() as u8;
    let inputs: Vec<encode::GlyphInput> =
        glyphs.iter().map(|glyph| encode::glyph_input(glyph, shift)).collect();
    let bytes = encode::encode(&inputs, shift);
    let words: Vec<u32> = bytes.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    // SAFETY: reinterpreting initialized u32s as their bytes, which is how the store reads them.
    let view = unsafe { std::slice::from_raw_parts(words.as_ptr() as *const u8, 4 * words.len()) };
    // The full checked walk, here rather than on the device: every read inside the stream, every
    // point inside its glyph's bounds. The emitted store is exactly these parts.
    let store = Store::new(view).unwrap_or_else(|e| panic!("the encoded store failed its own check: {e:?}"));
    let p = store.parts();
    let tables = [
        table("STEP_BITS", quote! { u16 }, p.step_bits),
        table("STEP_FAST", quote! { u32 }, p.step_fast),
        table("POOL_OFFSETS", quote! { u32 }, p.pool_offsets),
        table("GLYPHS", quote! { u32 }, p.glyphs),
        table("WORDS", quote! { u32 }, p.words),
    ];
    let (grid, id_bits, xy_bits, glyph_count, pool_count, counts) =
        (p.grid, p.id_bits, p.xy_bits, p.glyph_count, p.pool_count, p.step_counts);
    let value = quote! {
        // SAFETY: these parts come from a store the macro built and checked with `Store::new`.
        unsafe {
            ::fontdue::store::Store::from_parts(::fontdue::store::Parts {
                grid: #grid,
                id_bits: #id_bits,
                xy_bits: #xy_bits,
                glyph_count: #glyph_count,
                pool_count: #pool_count,
                step_counts: [#(#counts),*],
                step_bits: &STEP_BITS,
                step_fast: &STEP_FAST,
                pool_offsets: &POOL_OFFSETS,
                glyphs: &GLYPHS,
                words: &WORDS,
            })
        }
    };
    let infos = (0..glyphs.len() as u16).map(|glyph| store.info(glyph)).collect();
    (quote! { ::fontdue::store::Store<'static> }, quote! { #(#tables)* }, value, infos)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The maps the macro reads iterate in an order of their own each time, which must not reach
    /// what it emits: two builds of one source are to be the same. The font has a `kern` table.
    #[test]
    fn expansion_is_the_same_every_time() {
        let expand = || {
            let input = r#"FONT, "../../dev/resources/fonts/GreatVibes-Regular.otf", scale: 32"#;
            bake(input.parse().unwrap(), PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")))
                .to_string()
        };
        assert_eq!(expand(), expand());
    }

    #[test]
    fn runs_break_where_a_character_or_a_glyph_skips() {
        let run = |first, glyph, len| CharRun {
            first,
            glyph,
            len,
        };
        let characters = [(32, 1), (33, 2), (34, 3), (40, 4), (41, 9), (42, 10), (43, 10)];
        assert_eq!(
            runs(characters.into_iter()),
            [run(32, 1, 3), run(40, 4, 1), run(41, 9, 2), run(43, 10, 1)]
        );
    }
}
