//! Fonts laid out at compile time: the tables `fontdue_macros::fontdue_font_from_file!` emits, and the
//! code every such font shares.

use crate::font::rasterize_with;
use crate::outline::{GlyphRef, OutlineInfo, OutlineSource, PathEvent, PathEvents, PathSource};
use crate::raster::{BitmapIter, Raster};
use crate::{Columns, FontRepr, LineMetrics, Metrics, OutlineBounds, Transform, TransformedMetrics};

/// Consecutive characters whose glyphs are consecutive too.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharRun {
    pub first: u32,
    pub glyph: u16,
    pub len: u16,
}

/// A font in static tables. `fontdue_macros::fontdue_font_from_file!` makes them; `S` is how its
/// outlines are kept, as 16-bit points unless the macro is given `store: true`.
///
/// Every baked font of one `S` has this one type, so a list of them can be `&[&BakedFont]`, whose
/// calls the compiler can see through, rather than `&[&dyn FontRepr]`.
#[derive(Clone, Copy)]
pub struct BakedFont<S: 'static = GridPoints> {
    #[doc(hidden)]
    pub name: Option<&'static str>,
    #[doc(hidden)]
    pub file_hash: usize,
    #[doc(hidden)]
    pub units_per_em: f32,
    #[doc(hidden)]
    pub horizontal_line_metrics: Option<LineMetrics>,
    #[doc(hidden)]
    pub vertical_line_metrics: Option<LineMetrics>,
    /// In character order, without overlaps.
    #[doc(hidden)]
    pub characters: &'static [CharRun],
    /// Glyph pairs, the left one in the high half, in order.
    #[doc(hidden)]
    pub kerned_pairs: &'static [u32],
    /// The kerning of each of `kerned_pairs`, in font units.
    #[doc(hidden)]
    pub kerning: &'static [i16],
    /// In font units, one a glyph, or none in a font without vertical advances.
    #[doc(hidden)]
    pub advance_heights: &'static [u16],
    #[doc(hidden)]
    pub glyph_count: u16,
    /// The longest diagonal of any glyph's bounds, in font units, rounded up.
    #[doc(hidden)]
    pub diagonal: f32,
    #[doc(hidden)]
    pub outlines: S,
}

impl<S> BakedFont<S> {
    /// Raster buffer length, in f32s and including the three slack slots, that fits any glyph
    /// of this font at `px`, upright or under a transform that lengthens vectors by at most
    /// `stretch` (1 for a rotation), at any pen, with one column a pixel. It is at least what
    /// [`transformed_raster_capacity`](crate::transformed_raster_capacity) gives for the same font,
    /// `px` and transform, and being `const` it can size a static buffer for [`Raster::from_slice`].
    ///
    /// # Panics
    ///
    /// If `px` or `stretch` is not positive and finite, or the length overflows `usize`.
    pub const fn raster_capacity(&self, px: f32, stretch: f32) -> usize {
        assert!(
            px > 0.0 && px <= f32::MAX && stretch > 0.0 && stretch <= f32::MAX,
            "px and stretch must be positive and finite"
        );
        // An upright glyph is not shrunk.
        let stretch = stretch.max(1.0);
        let exact = stretch * (self.diagonal * (px / self.units_per_em));
        // The ceiling, by conversion: `f32::ceil` needs `std`. The conversion saturates, so an
        // infinite side fails the multiplication below.
        let whole = exact as usize;
        let side = if (whole as f32) < exact {
            whole.saturating_add(1)
        } else {
            whole
        };
        // One pixel more than `transformed_raster_capacity` adds, for the rounding that differs
        // between this product and its per-glyph one.
        let side = side.saturating_add(3);
        match side.checked_mul(side) {
            Some(area) if area <= usize::MAX - 3 => area + 3,
            _ => panic!("raster dimensions overflow usize"),
        }
    }
}

/// How a baked font's outlines draw upright, which differs by how they are kept. Implemented by
/// [`GridPoints`] and [`Store`](crate::store::Store).
pub trait Outlines: PathSource + upright::Upright {}
impl Outlines for GridPoints {}
impl Outlines for crate::store::Store<'static> {}

mod upright {
    pub trait Upright {
        fn rasterize(
            &self,
            canvas: &mut super::Raster<'_>,
            glyph: u16,
            info: &super::OutlineInfo,
            scale: f32,
            columns: super::Columns,
        ) -> super::Metrics;
    }
}

impl upright::Upright for crate::store::Store<'static> {
    #[inline(always)]
    fn rasterize(
        &self,
        canvas: &mut Raster<'_>,
        glyph: u16,
        info: &OutlineInfo,
        scale: f32,
        columns: Columns,
    ) -> Metrics {
        // Taken before the raster is sized: see `rasterize_source`.
        let points = self.points(glyph);
        rasterize_with(canvas, info, scale, columns, |sink| sink.path(points))
    }
}

impl upright::Upright for GridPoints {
    #[inline(always)]
    fn rasterize(
        &self,
        canvas: &mut Raster<'_>,
        glyph: u16,
        info: &OutlineInfo,
        scale: f32,
        columns: Columns,
    ) -> Metrics {
        let (points, contours) = self.outline(glyph);
        rasterize_with(canvas, info, scale, columns, |sink| sink.contours(points, contours))
    }
}

/// A glyph of [`GridPoints`]: its bounds in grid units, and where its outline starts.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridGlyph {
    pub xmin: i16,
    pub ymin: i16,
    pub width: u16,
    pub height: u16,
    /// In font units.
    pub advance_width: u16,
    /// The index in `contours` of the glyph's contour count, which its contours' ends follow.
    pub contours: u16,
    /// The index in `points` of the glyph's first point.
    pub points: u32,
}

/// Outlines as 16-bit points on a grid of a power of two font units, with the metrics in a table
/// of their own, so measuring text reads 16 bytes a glyph.
#[derive(Clone, Copy)]
pub struct GridPoints(GridParts);

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct GridParts {
    /// Font units per grid unit.
    pub unit: f32,
    pub glyphs: &'static [GridGlyph],
    /// For each glyph its contour count, then the end index of each contour in the glyph's points.
    pub contours: &'static [u16],
    /// Each contour ends on its first point.
    pub points: &'static [[u16; 2]],
}

impl GridPoints {
    /// # Safety
    ///
    /// Every point of a glyph must lie inside `[0, width] x [0, height]` of its bounds, and `unit`
    /// must be at least 2^-60. The raster writes without bounds checks.
    #[doc(hidden)]
    pub const unsafe fn new(parts: GridParts) -> Self {
        GridPoints(parts)
    }

    /// The glyph's points, from its first to the end of the table, and its contours' ends.
    #[inline(always)]
    fn outline(&self, glyph: u16) -> (&'static [[u16; 2]], &'static [u16]) {
        let glyph = &self.0.glyphs[glyph as usize];
        let start = glyph.contours as usize;
        let count = self.0.contours[start] as usize;
        (&self.0.points[glyph.points as usize..], &self.0.contours[start + 1..start + 1 + count])
    }
}

// SAFETY: `GridPoints::new`'s caller promises the points are inside the bounds and that the unit, the least
// a non-zero coordinate can be, is large enough. The tables are immutable, so `info` never changes.
unsafe impl OutlineSource for GridPoints {
    #[inline(always)]
    fn info(&self, glyph: u16) -> OutlineInfo {
        let g = &self.0.glyphs[glyph as usize];
        OutlineInfo {
            bounds: OutlineBounds {
                xmin: f32::from(g.xmin),
                ymin: f32::from(g.ymin),
                width: f32::from(g.width),
                height: f32::from(g.height),
            },
            unit: self.0.unit,
            advance_width: f32::from(g.advance_width),
            advance_height: 0.0,
        }
    }

    fn visit(&self, glyph: u16, f: &mut dyn FnMut(PathEvent)) {
        self.points(glyph).for_each(f)
    }
}

// SAFETY: `visit` passes these events.
unsafe impl PathSource for GridPoints {
    type Points<'a> = GridEvents;

    #[inline(always)]
    fn points(&self, glyph: u16) -> GridEvents {
        let (points, contours) = self.outline(glyph);
        GridEvents(PathEvents::new(points, contours))
    }
}

/// The outline of one glyph of [`GridPoints`].
#[derive(Clone)]
pub struct GridEvents(PathEvents<'static, [u16; 2], u16>);

impl Iterator for GridEvents {
    type Item = PathEvent;

    #[inline(always)]
    fn next(&mut self) -> Option<PathEvent> {
        self.0.next()
    }
}

impl<S: Outlines> FontRepr for BakedFont<S> {
    fn name(&self) -> Option<&str> {
        self.name
    }

    fn file_hash(&self) -> usize {
        self.file_hash
    }

    fn horizontal_line_metrics_em(&self) -> Option<LineMetrics> {
        self.horizontal_line_metrics
    }

    fn vertical_line_metrics_em(&self) -> Option<LineMetrics> {
        self.vertical_line_metrics
    }

    #[inline(always)]
    fn units_per_em(&self) -> f32 {
        self.units_per_em
    }

    #[inline(always)]
    fn kerning(&self, left: u16, right: u16) -> Option<i16> {
        // Most fonts baked have none, and a line of text asks once a glyph.
        if self.kerned_pairs.is_empty() {
            return None;
        }
        let pair = u32::from(left) << 16 | u32::from(right);
        let at = self.kerned_pairs.binary_search(&pair).ok()?;
        Some(self.kerning[at])
    }

    #[inline(always)]
    fn lookup_glyph_index(&self, character: char) -> u16 {
        let within = |run: &CharRun| {
            let after = (character as u32).wrapping_sub(run.first);
            (after < u32::from(run.len)).then(|| run.glyph + after as u16)
        };
        let Some((first, rest)) = self.characters.split_first() else {
            return 0;
        };
        // The first run is ASCII's in most fonts, and all of it in most subsets.
        within(first)
            .or_else(|| {
                let after = rest.partition_point(|run| run.first <= character as u32);
                within(rest.get(after.checked_sub(1)?)?)
            })
            .unwrap_or(0)
    }

    #[inline(always)]
    fn glyph_count(&self) -> u16 {
        self.glyph_count
    }

    #[inline(always)]
    fn glyph_info(&self, index: u16) -> OutlineInfo {
        let info = self.outlines.info(index);
        match self.advance_heights.get(index as usize) {
            Some(&advance_height) => OutlineInfo {
                advance_height: f32::from(advance_height),
                ..info
            },
            None => info,
        }
    }

    fn get_glyph_at_index(&self, index: u16) -> GlyphRef<'_> {
        GlyphRef::from_source(&self.outlines, index).with_info(self.glyph_info(index))
    }

    fn rasterize_indexed<'r>(
        &self,
        canvas: &'r mut Raster<'_>,
        index: u16,
        px: f32,
    ) -> (Metrics, BitmapIter<'r>) {
        self.rasterize_across(canvas, index, px, Columns::Pixel)
    }

    fn rasterize_indexed_subpixel<'r>(
        &self,
        canvas: &'r mut Raster<'_>,
        index: u16,
        px: f32,
    ) -> (Metrics, BitmapIter<'r>) {
        self.rasterize_across(canvas, index, px, Columns::Subpixel)
    }

    fn rasterize_indexed_transformed<'r>(
        &self,
        canvas: &'r mut Raster<'_>,
        index: u16,
        px: f32,
        transform: Transform,
        pen: (f32, f32),
    ) -> (TransformedMetrics, BitmapIter<'r>) {
        if px == 0.0 {
            canvas.resize(0, 0);
            return (TransformedMetrics::default(), canvas.get_bitmap_iter());
        }
        let scale = self.scale_factor(px);
        let metrics =
            crate::rasterize_source_transformed(canvas, &self.outlines, index, scale, transform, pen);
        (metrics, canvas.get_bitmap_iter())
    }
}

impl<S: Outlines> BakedFont<S> {
    #[inline(never)]
    fn rasterize_across<'r>(
        &self,
        canvas: &'r mut Raster<'_>,
        index: u16,
        px: f32,
        columns: Columns,
    ) -> (Metrics, BitmapIter<'r>) {
        let metrics =
            self.outlines.rasterize(canvas, index, &self.glyph_info(index), self.scale_factor(px), columns);
        (metrics, canvas.get_bitmap_iter())
    }
}
