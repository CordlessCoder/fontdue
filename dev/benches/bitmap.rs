//! The coverage pass that turns raster area deltas into bytes, apart from the draw before it: the
//! difference between the `draw` and `coverage` arms.

#[macro_use]
extern crate criterion;

use criterion::{BenchmarkId, Criterion};
use fontdue::raster::Raster;
use fontdue::{rasterize_inner, rasterize_transformed, Columns, Font, FontRepr, FontSettings, Transform};
use std::hint::black_box;

const MESSAGE: &str = "Sphinx of black quartz, judge my vow.";
const FONT: &[u8] = include_bytes!("../resources/fonts/Exo2-Regular.ttf");
const SIZES: [f32; 4] = [20.0, 40.0, 80.0, 200.0];

fn setup(c: &mut Criterion) {
    let mut group = c.benchmark_group("bitmap");
    group.measurement_time(core::time::Duration::from_secs(4));
    for size in SIZES.iter().copied() {
        let settings = FontSettings {
            scale: size,
            ..FontSettings::default()
        };
        let font = Font::from_bytes(FONT, settings).unwrap();
        let glyphs: Vec<_> =
            MESSAGE.chars().map(|c| font.get_glyph_at_index(font.lookup_glyph_index(c))).collect();
        let scale = font.scale_factor(size);
        // A rotated raster's corners are empty row ends.
        let turn = Transform::rotation(0.70710677, 0.70710677);
        let mut canvas = Raster::empty();
        let mut arm = |name: &str, work: &mut dyn FnMut(&mut Raster)| {
            group.bench_function(BenchmarkId::from_parameter(format!("{name} {size}px")), |b| {
                b.iter(|| work(&mut canvas))
            });
        };
        arm("draw", &mut |canvas| {
            for glyph in &glyphs {
                black_box(rasterize_inner(canvas, glyph, scale, Columns::Pixel));
            }
        });
        arm("coverage", &mut |canvas| {
            for glyph in &glyphs {
                rasterize_inner(canvas, glyph, scale, Columns::Pixel);
                black_box(&*canvas.coverage());
            }
        });
        arm("draw 45deg", &mut |canvas| {
            for glyph in &glyphs {
                black_box(rasterize_transformed(canvas, glyph, scale, turn, (0.3, 0.7)));
            }
        });
        arm("coverage 45deg", &mut |canvas| {
            for glyph in &glyphs {
                rasterize_transformed(canvas, glyph, scale, turn, (0.3, 0.7));
                black_box(&*canvas.coverage());
            }
        });
        arm("rows 45deg", &mut |canvas| {
            for glyph in &glyphs {
                rasterize_transformed(canvas, glyph, scale, turn, (0.3, 0.7));
                canvas.coverage().rows().for_each(|row| {
                    black_box(row);
                });
            }
        });
    }
    group.finish();
}

criterion_group!(benches, setup);
criterion_main!(benches);
