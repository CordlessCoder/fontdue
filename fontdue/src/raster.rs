//! The raster and its line walk. The walk writes without bounds checks: `Lines::line` is the one
//! way in, and its contract is what keeps the writes inside the buffer. Everything else in the
//! crate reaches it through sized rasters and placed or clamped points;
//! [`rasterize_path`](crate::rasterize_path) is the safe way to fill a path.

use crate::math::Point;
use crate::outline::{StoredEnd, StoredPoint};

/// Whether a scale keeps every coordinate the sources may have, zero or at least 2^-60, at zero or
/// at least 2^-80.
fn safe_scale(scale: f32) -> bool {
    scale >= f32::from_bits((127 - 20) << 23)
}

/// Whether an offset is zero or at least 2^-100, so a placed coordinate is too.
fn safe_offset(offset: f32) -> bool {
    offset == 0.0 || offset >= f32::from_bits((127 - 100) << 23)
}
use crate::platform::{abs, as_i32_unchecked, floor, half_of, halve, mul_add, recip2};
use alloc::vec::*;
use core::marker::PhantomData;

enum RasterBuffer<'a> {
    Owned(Vec<f32>),
    Borrowed(&'a mut [f32]),
}

pub struct Raster<'a> {
    w: usize,
    h: usize,
    a: RasterBuffer<'a>,
}

impl Raster<'static> {
    #[inline]
    pub fn empty() -> Self {
        Raster::new(0, 0)
    }

    #[inline]
    pub fn new(w: usize, h: usize) -> Raster<'static> {
        Raster::from_buf(Vec::new(), w, h)
    }

    #[inline]
    pub fn from_buf(buf: Vec<f32>, w: usize, h: usize) -> Self {
        let mut r = Raster {
            w,
            h,
            a: RasterBuffer::Owned(buf),
        };
        r.resize(w, h);
        r
    }
}

impl<'a> Raster<'a> {
    /// Creates a raster backed by caller-owned storage.
    ///
    /// `buf` must hold `w * h + 3` floats. It must also fit every later size the rasterizer
    /// resizes to, which for a font means the largest glyph at the largest px the caller will
    /// ask for, not the size passed here. A later size that does not fit panics, so a caller
    /// with a fixed buffer should size it from the font's bounding box up front.
    #[inline]
    pub fn from_slice(buf: &'a mut [f32], w: usize, h: usize) -> Option<Self> {
        if buf.len() < w.checked_mul(h)?.checked_add(3)? {
            return None;
        }
        let mut r = Raster {
            w,
            h,
            a: RasterBuffer::Borrowed(buf),
        };
        r.resize(w, h);
        Some(r)
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    /// Resizes to `w` by `h` pixels, all empty.
    ///
    /// # Panics
    ///
    /// If `w`, `h` or `w * h + 3` exceeds `i32::MAX`, or the raster borrows a slice too short for it.
    pub fn resize(&mut self, w: usize, h: usize) {
        // The line walk writes without bounds checks off `w` and `h`, computing cell indices in
        // `i32`. A wrapped length would leave the buffer shorter than the dimensions it trusts,
        // and a wrapped index would write outside it.
        let len = w
            .checked_mul(h)
            .and_then(|area| area.checked_add(3))
            .filter(|&len| len.max(w).max(h) <= i32::MAX as usize)
            .expect("raster dimensions overflow i32");
        // Set once the buffer fits them: the allocation and the slice below can panic, and a caller
        // that catches it still has the raster.
        (self.w, self.h) = (0, 0);
        match &mut self.a {
            RasterBuffer::Owned(a) => {
                // Clear first, so the refill writes `len` elements and no more. Zeroing before
                // the resize covers whatever the largest glyph so far grew the buffer to, which
                // is work every smaller glyph after it pays for nothing.
                a.clear();
                a.reserve(len);
                // SAFETY: `reserve` made room for `len` elements, `write_bytes` initialises all of
                // them, and all-zero bits are `0.0`. Unlike `resize`, this is a `memset` at every
                // opt-level; at `opt-level = "s"` `resize` is a store loop.
                unsafe {
                    core::ptr::write_bytes(a.as_mut_ptr(), 0, len);
                    a.set_len(len);
                }
            }
            RasterBuffer::Borrowed(a) => {
                a[..len].fill(0.0);
            }
        }
        (self.w, self.h) = (w, h);
    }

    /// Turns the drawing into coverage by the nonzero rule, which font outlines use: a byte a pixel,
    /// in the raster's own memory. The raster is left empty, 0 by 0 pixels, so
    /// [`resize`](Raster::resize) it before drawing in it again.
    pub fn coverage(&mut self) -> Bitmap<'_> {
        self.coverage_by::<NonZero>()
    }

    /// [`coverage`](Raster::coverage) by the even-odd rule: where contours overlap, each overlap
    /// toggles coverage.
    pub fn coverage_even_odd(&mut self) -> Bitmap<'_> {
        self.coverage_by::<EvenOdd>()
    }

    fn coverage_by<R: Rule>(&mut self) -> Bitmap<'_> {
        let (width, height) = (core::mem::take(&mut self.w), core::mem::take(&mut self.h));
        let cells: &mut [f32] = match &mut self.a {
            RasterBuffer::Owned(a) => a,
            RasterBuffer::Borrowed(a) => a,
        };
        Bitmap {
            bytes: cover::<R>(cells, width * height),
            width,
        }
    }
}

/// A drawing's coverage: a byte a pixel, row by row from the top left, 0 for none and 255 for all
/// of it. It is a `[u8]` in the memory of the raster it was drawn in.
#[derive(Debug)]
pub struct Bitmap<'r> {
    bytes: &'r [u8],
    width: usize,
}

impl<'r> Bitmap<'r> {
    /// Each row that has any coverage: its number, the column of its first covered pixel, and the
    /// bytes from there to its last covered pixel.
    pub fn rows(&self) -> impl Iterator<Item = (usize, usize, &'r [u8])> + use<'r> {
        // An empty bitmap has no width, which `chunks_exact` does not take.
        self.bytes.chunks_exact(self.width.max(1)).enumerate().filter_map(|(y, row)| {
            let first = row.iter().position(|&byte| byte != 0)?;
            let last = row.iter().rposition(|&byte| byte != 0)?;
            Some((y, first, &row[first..=last]))
        })
    }
}

impl core::ops::Deref for Bitmap<'_> {
    type Target = [u8];

    #[inline(always)]
    fn deref(&self) -> &[u8] {
        self.bytes
    }
}

/// Float-to-int for the line loops. Every value converted here is a pixel coordinate inside the
/// raster, by `Lines::line`'s contract, so the unchecked convert has its precondition.
#[inline(always)]
fn index_of(value: f32) -> i32 {
    // SAFETY: as above.
    unsafe { as_i32_unchecked(value) }
}

/// A raster being filled: fontdue's rasterizer core, taking lines in pixels with no checks. Every
/// glyph and path is drawn through one.
///
/// Draw every segment of a closed outline with [`line`](Lines::line), then drop the `Lines` and
/// read coverage from [`Raster::coverage`]. Pixels are filled by the nonzero rule, with
/// partial coverage at the edges.
pub struct Lines<'s, 'b> {
    cells: Cells,
    /// Whether the raster has room for a segment longer than `LONGEST`.
    long: bool,
    _raster: PhantomData<&'s mut Raster<'b>>,
}

impl<'s, 'b> Lines<'s, 'b> {
    /// Resizes `raster` to `width` by `height` pixels, all empty.
    ///
    /// # Panics
    ///
    /// If `width * height + 3` exceeds `i32::MAX`, or the raster borrows a slice too short for it.
    #[inline(always)]
    pub fn new(raster: &'s mut Raster<'b>, width: usize, height: usize) -> Self {
        raster.resize(width, height);
        Lines::of(raster)
    }

    /// Lines into `raster` at the size it has.
    #[inline(always)]
    pub(crate) fn of(raster: &'s mut Raster<'b>) -> Self {
        let w = raster.w as i32;
        let long = raster.w + raster.h > LONGEST;
        #[cfg(debug_assertions)]
        let len = raster.w * raster.h + 3;
        let ptr = match &mut raster.a {
            RasterBuffer::Owned(a) => a.as_mut_ptr(),
            RasterBuffer::Borrowed(a) => a.as_mut_ptr(),
        };
        Lines {
            cells: Cells {
                ptr,
                w,
                #[cfg(debug_assertions)]
                len,
            },
            long,
            _raster: PhantomData,
        }
    }

    /// Whether segments have to go through [`line`](Lines::line) rather than `edge`.
    #[inline(always)]
    pub(crate) fn long(&self) -> bool {
        self.long
    }

    /// Adds the segment from `from` to `to`, in pixels with y down.
    ///
    /// # Safety
    ///
    /// Both points must lie inside `[0, width] x [0, height]`, and in each axis the two coordinates
    /// must be equal or differ by at least `f32::MIN_POSITIVE`. Every coordinate being zero or at
    /// least 2^-100 is enough for the second. The walk writes without bounds checks, and the
    /// reciprocals that steer it are only accurate for normal deltas.
    #[inline(always)]
    pub unsafe fn line(&mut self, from: [f32; 2], to: [f32; 2]) {
        let (from, to) = (Point::new(from[0], from[1]), Point::new(to[0], to[1]));
        if self.long {
            self.cells.careful(from, to);
        } else {
            self.cells.edge(from, to);
        }
    }

    /// [`line`](Lines::line) without its test for a long raster, which takes a register the
    /// crossing loop needs. The caller makes it once, outside its loop: `long` must be false.
    #[inline(always)]
    pub(crate) unsafe fn edge(&mut self, from: Point, to: Point) {
        self.cells.edge(from, to);
    }
}

/// A glyph's points on their way to the raster: scaled and offset into it, with the previous
/// point kept for the next segment.
pub(crate) struct Sink<'s, 'b> {
    cells: Cells,
    place: Place,
    /// Where the next segment starts, placed.
    last: Point,
    /// Whether segments need `careful`: set for a long raster, and when the scale or an offset is
    /// too small for the sources' coordinate rule to keep placed deltas normal.
    guard: bool,
    _raster: PhantomData<&'s mut Raster<'b>>,
}

/// The raster's cells, taken out of it once so nothing in the line walk can alias them. The
/// buffer holds `w * h + 3` cells, `resize` having sized it for the glyph. The draw loops copy it
/// into a local, so the compiler can see that writes to the cells leave it alone.
#[derive(Clone, Copy)]
struct Cells {
    ptr: *mut f32,
    w: i32,
    #[cfg(debug_assertions)]
    len: usize,
}

/// Source units to raster space, one scalar per value. Upstream kept scale and offset as
/// four-lane vectors with duplicated lanes; read back from memory in a `dyn` source's `visit`
/// closure, each duplicated lane is a separate load and a separate live register.
#[derive(Clone, Copy)]
struct Place {
    scale_x: f32,
    scale_y: f32,
    offset_x: f32,
    offset_y: f32,
}

impl Place {
    #[inline(always)]
    fn apply(self, [x, y]: [f32; 2]) -> Point {
        Point::new(x * self.scale_x + self.offset_x, y * self.scale_y + self.offset_y)
    }
}

impl<'s, 'b> Sink<'s, 'b> {
    /// Sources' points go to `lines` scaled and then offset. The raster must be sized so that
    /// every point the glyph's source promises lands inside it.
    #[inline(always)]
    pub(crate) fn new(
        lines: Lines<'s, 'b>,
        scale_x: f32,
        scale_y: f32,
        offset_x: f32,
        offset_y: f32,
    ) -> Self {
        Sink {
            cells: lines.cells,
            place: Place {
                scale_x,
                scale_y,
                offset_x,
                offset_y,
            },
            last: Point::new(offset_x, offset_y),
            guard: lines.long
                || !(safe_scale(scale_x)
                    && safe_scale(scale_y)
                    && safe_offset(offset_x)
                    && safe_offset(offset_y)),
            _raster: PhantomData,
        }
    }

    /// Draws stored contours, holding the previous point in registers rather than in the sink.
    #[inline(always)]
    pub(crate) fn contours<P: StoredPoint, E: StoredEnd>(&mut self, points: &[P], contours: &[E]) {
        // Decided once, not per segment: with both edges in one loop body the crossing loop ran a
        // register short.
        if self.guard {
            self.contours_careful(points, contours)
        } else {
            self.contours_with::<false, _, _>(points, contours)
        }
    }

    /// Out of line, which keeps its registers out of the loop that draws nearly every glyph.
    #[cold]
    #[inline(never)]
    fn contours_careful<P: StoredPoint, E: StoredEnd>(&mut self, points: &[P], contours: &[E]) {
        self.contours_with::<true, _, _>(points, contours)
    }

    #[inline(always)]
    fn contours_with<const GUARD: bool, P: StoredPoint, E: StoredEnd>(
        &mut self,
        points: &[P],
        contours: &[E],
    ) {
        let (cells, place) = (self.cells, self.place);
        crate::outline::each_contour(points, contours, |&first, rest| {
            let mut last = place.apply(first.xy());
            for &point in rest {
                let placed = place.apply(point.xy());
                cells.edge_with::<GUARD>(last, placed);
                last = placed;
            }
        });
    }

    /// Draws a `dyn` source's outline through its `visit`, one call per point.
    #[inline(always)]
    pub(crate) fn source(&mut self, source: &dyn crate::OutlineSource, glyph: u16) {
        if self.guard {
            self.source_with::<true>(source, glyph)
        } else {
            self.source_with::<false>(source, glyph)
        }
    }

    #[inline(always)]
    fn source_with<const GUARD: bool>(&mut self, source: &dyn crate::OutlineSource, glyph: u16) {
        let (cells, place) = (self.cells, self.place);
        let mut last = self.last;
        source.visit(glyph, &mut move |event| match event {
            crate::PathEvent::MoveTo(p) => last = place.apply(p),
            crate::PathEvent::LineTo(p) => {
                let placed = place.apply(p);
                cells.edge_with::<GUARD>(last, placed);
                last = placed;
            }
        });
    }

    /// Draws a source's path events, as `contours` does stored points.
    #[inline(always)]
    pub(crate) fn path(&mut self, events: impl Iterator<Item = crate::PathEvent>) {
        if self.guard {
            self.path_with::<true>(events)
        } else {
            self.path_with::<false>(events)
        }
    }

    #[inline(always)]
    fn path_with<const GUARD: bool>(&mut self, events: impl Iterator<Item = crate::PathEvent>) {
        let (cells, place) = (self.cells, self.place);
        let mut last = self.last;
        for event in events {
            match event {
                crate::PathEvent::MoveTo(p) => last = place.apply(p),
                crate::PathEvent::LineTo(p) => {
                    let placed = place.apply(p);
                    cells.edge_with::<GUARD>(last, placed);
                    last = placed;
                }
            }
        }
        self.last = last;
    }
}

impl Cells {
    #[inline(always)]
    fn edge_with<const GUARD: bool>(self, start: Point, end: Point) {
        if GUARD {
            self.careful(start, end);
        } else {
            self.edge(start, end);
        }
    }

    /// A placed segment from a source, skipping it when it has no vertical extent. Only for a
    /// sink without `guard`: then the sources' coordinate rule and the scale keep both deltas zero
    /// or normal.
    #[inline(always)]
    fn edge(self, start: Point, end: Point) {
        if start.y == end.y {
            return;
        }
        self.segment(start, end, end.x - start.x, end.y - start.y, start.x == end.x);
    }

    /// Draws a segment whose points are in raster space and inside it, whatever its length and
    /// deltas. One longer than `LONGEST` is drawn as its halves; their shared point lies between
    /// the ends, so inside the raster.
    #[cold]
    #[inline(never)]
    fn careful(self, start: Point, end: Point) {
        if start.y == end.y {
            return;
        }
        if abs(end.x - start.x) + abs(end.y - start.y) > LONGEST as f32 {
            let mid = Point::new(halve(start.x) + halve(end.x), halve(start.y) + halve(end.y));
            self.careful(start, mid);
            self.careful(mid, end);
            return;
        }
        // From the corner of the segment's own box, so the coordinates are at most `LONGEST` too.
        // Past 2^24 a float cannot hold every column, and the walk needs each one exactly.
        let (x, y) = (index_of(start.x.min(end.x)), index_of(start.y.min(end.y)));
        let corner = x + y * self.w;
        let cells = Cells {
            ptr: self.at(corner),
            w: self.w,
            #[cfg(debug_assertions)]
            len: self.len - corner as usize,
        };
        let (x, y) = (x as f32, y as f32);
        cells.placed(Point::new(start.x - x, start.y - y), Point::new(end.x - x, end.y - y));
    }

    /// Draws a segment whose points are in raster space and inside it, skipping it when it has
    /// no vertical extent. Deltas too small to be normal count as zero, since the reciprocal is
    /// only accurate for normal values; a tiny scale can make them so from normal source deltas.
    #[inline(always)]
    fn placed(self, start: Point, end: Point) {
        let dy = end.y - start.y;
        if !(abs(dy) >= f32::MIN_POSITIVE) {
            return;
        }
        let dx = end.x - start.x;
        let vertical = !(abs(dx) >= f32::MIN_POSITIVE);
        let end_x = if vertical {
            start.x
        } else {
            end.x
        };
        self.segment(start, Point::new(end_x, end.y), dx, dy, vertical);
    }

    /// Walks the segment from `start` to `end`, whose deltas are `dx` and `dy`, `dy` normal. A
    /// `vertical` segment shares x at both ends; any other has `dx` normal.
    #[inline(always)]
    fn segment(self, start: Point, end: Point, dx: f32, dy: f32, vertical: bool) {
        let coords = [start.x, start.y, end.x, end.y];
        // Whether the segment runs up and left, from the deltas' signs.
        let up = dy.to_bits() >> 31;
        let down = 1 - up;
        if vertical {
            self.v_line(coords, up);
        } else {
            let left = dx.to_bits() >> 31;
            let right = 1 - left;
            let (tdx, tdy) = recip2(dx, dy);
            let params = [tdx, tdy, dx, dy];
            let step = [right as i32 - left as i32, down as i32 - up as i32];
            self.m_line(coords, [left, up], step, params);
        }
    }

    /// The cell at `index`. The walks step this pointer rather than an index, which keeps the
    /// buffer's base out of the crossing loop's registers.
    #[inline(always)]
    fn at(self, index: i32) -> *mut f32 {
        self.ptr.wrapping_offset(index as isize)
    }

    #[inline(always)]
    fn add(self, cell: *mut f32, height: f32, mid_x: f32) {
        let m = height * mid_x;
        self.add_parts(cell, height - m, m);
    }

    /// In debug builds, that `cell` and the one after it are inside the buffer.
    #[inline(always)]
    fn check(self, cell: *mut f32) {
        #[cfg(debug_assertions)]
        assert!(
            (cell as usize).wrapping_sub(self.ptr as usize) / 4 + 1 < self.len,
            "raster write out of bounds"
        );
        let _ = cell;
    }

    /// `add_parts(cell, rest, m)` in each of `rows` rows from `cell`, stepping `inc` cells a row.
    /// Returns the cell after the last.
    #[inline(always)]
    fn whole_rows(self, cell: *mut f32, rows: i32, inc: i32, rest: f32, m: f32) -> *mut f32 {
        #[cfg(target_arch = "xtensa")]
        {
            for row in 0..rows {
                self.check(cell.wrapping_offset((row * inc) as isize));
            }
            if rows <= 0 {
                return cell;
            }
            let mut cell = cell;
            let mut rows = rows;
            // SAFETY: the rows are the ones the loop below would visit, each inside the raster
            // as `add_parts` requires. Both loads come before both sums, which LLVM does not do:
            // each sum then waits on its load and the store on its sum only once.
            unsafe {
                core::arch::asm!(
                    "1:",
                    "lsi   {a}, {cell}, 0",
                    "lsi   {b}, {cell}, 4",
                    "add.s {a}, {a}, {rest}",
                    "add.s {b}, {b}, {m}",
                    "addi  {rows}, {rows}, -1",
                    "ssi   {a}, {cell}, 0",
                    "ssi   {b}, {cell}, 4",
                    "add   {cell}, {cell}, {inc}",
                    "bnez  {rows}, 1b",
                    cell = inout(reg) cell,
                    rows = inout(reg) rows,
                    inc = in(reg) inc * 4,
                    rest = in(freg) rest,
                    m = in(freg) m,
                    a = out(freg) _,
                    b = out(freg) _,
                    options(nostack)
                );
            }
            let _ = rows;
            cell
        }
        #[cfg(not(target_arch = "xtensa"))]
        {
            let mut cell = cell;
            for _ in 0..rows {
                self.add_parts(cell, rest, m);
                cell = cell.wrapping_offset(inc as isize);
            }
            cell
        }
    }

    /// Adds a segment's area in a cell: `rest` to the cell and `m` to the one after it.
    #[inline(always)]
    fn add_parts(self, cell: *mut f32, rest: f32, m: f32) {
        self.check(cell);
        // Both loads, then both sums, so the second sum's latency overlaps the first's rather
        // than following it.
        // SAFETY: `Lines::line`'s contract puts `cell` inside the raster and `cell + 1` inside
        // its slack, which `check` asserts in debug builds.
        unsafe {
            let (a, b) = (*cell, *cell.add(1));
            *cell = a + rest;
            *cell.add(1) = b + m;
        }
    }

    #[inline(always)]
    fn v_line(self, coords: [f32; 4], up: u32) {
        let [x0, y0, _, y1] = coords;
        let start_x = index_of(x0);
        let (start_y, end_y, target_y) = span(y0, y1, up);
        let w = self.w;
        let step = 1 - 2 * up as i32;
        let index_y_inc = step * w;
        let dist = (start_y - end_y).abs();
        let mid_x = fract_of(x0);
        let mut cell = self.at(start_x + start_y * w);
        let mut y_prev = y0;
        if dist > 0 {
            self.add(cell, y0 - target_y as f32, mid_x);
            cell = cell.wrapping_offset(index_y_inc as isize);
            // Every row between the first and the last is whole: row edges are integers, so its
            // height is exactly one, against the direction, and so are the two parts of it.
            let height = -step as f32;
            let m = height * mid_x;
            let rest = height - m;
            cell = self.whole_rows(cell, dist - 1, index_y_inc, rest, m);
            y_prev = (target_y + (dist - 1) * step) as f32;
        }
        // `dist` steps of one row from the start cell end in the end cell.
        self.add(cell, y_prev - y1, mid_x);
    }

    #[inline(always)]
    fn m_line(self, coords: [f32; 4], back: [u32; 2], step: [i32; 2], params: [f32; 4]) {
        let [x0, y0, x1, y1] = coords;
        // With the next column and row edge to cross. They are whole numbers, kept as integers so
        // the loop holds two fewer floats; converting one where it is used is exact.
        let (start_x, end_x, target_x) = span(x0, x1, back[0]);
        let (start_y, end_y, mut target_y) = span(y0, y1, back[1]);
        let [tdx, tdy, dx, dy] = params;
        let [step_x, step_y] = step;
        // The column the walk is in, and how far past it the next column edge is. A midpoint's
        // fraction is taken from this column, not by truncating: the sum of two points just left of
        // an edge can round onto it.
        let mut column = start_x;
        let ahead = target_x - start_x;
        let mut tmx = tdx * (target_x as f32 - x0);
        let mut tmy = tdy * (target_y as f32 - y0);
        let tdx = abs(tdx);
        let tdy = abs(tdy);
        let w = self.w;
        // Halved, so each crossing's midpoint is a sum; halving is exact, so the midpoints are
        // the same floats.
        let hx0 = halve(x0);
        let hdx = halve(dx);
        let mut hx_prev = hx0;
        let mut y_prev = y0;
        let mut cell = self.at(start_x + start_y * w);
        let index_y_inc = step_y * w;
        let dist = (start_x - end_x).unsigned_abs() + (start_y - end_y).unsigned_abs();
        // The next crossing: the cell it leaves and that cell's column, and the point it crosses at.
        macro_rules! cross {
            () => {{
                let left = cell;
                let left_x = column as f32;
                let y_next: f32;
                let hx_next: f32;
                if tmx < tmy {
                    y_next = mul_add(tmx, dy, y0);
                    hx_next = half_of(column + ahead);
                    tmx += tdx;
                    column += step_x;
                    cell = cell.wrapping_offset(step_x as isize);
                } else {
                    y_next = target_y as f32;
                    hx_next = mul_add(tmy, hdx, hx0);
                    tmy += tdy;
                    target_y += step_y;
                    cell = cell.wrapping_offset(index_y_inc as isize);
                }
                (left, left_x, y_next, hx_next)
            }};
        }
        let pairs = dist / 2;
        // Two crossings a trip, so the points alternate between two sets of registers instead of
        // being moved from one to the other each crossing.
        #[cfg(target_arch = "xtensa")]
        let rust_pairs = if pairs >= 2 {
            0
        } else {
            pairs
        };
        #[cfg(not(target_arch = "xtensa"))]
        let rust_pairs = pairs;
        for _ in 0..rust_pairs {
            let (cell_a, x_a, y_a, hx_a) = cross!();
            self.add(cell_a, y_prev - y_a, hx_prev + hx_a - x_a);
            let (cell_b, x_b, y_b, hx_b) = cross!();
            self.add(cell_b, y_a - y_b, hx_a + hx_b - x_b);
            hx_prev = hx_b;
            y_prev = y_b;
        }
        // The same two crossings, scheduled by hand: every float operation waits four cycles on
        // the one it depends on, and this core issues in order, so the first crossing's area is
        // worked into the second's step instead of after it. The operations, and the order of the
        // writes, are the loop's above: the second crossing's cell can be the first's plus one,
        // so its loads come after the first's stores.
        #[cfg(target_arch = "xtensa")]
        if pairs >= 2 {
            let mut n = pairs;
            // SAFETY: the cells written are the ones the loop above writes, each inside the
            // raster as `add_parts` requires.
            unsafe {
                core::arch::asm!(
                    "1:",
                    "olt.s   b0, {tmx}, {tmy}",
                    "float.s {t1}, {col}, 0",
                    "bf      b0, 2f",
                    "mov.s   {ya}, {y0}",
                    "madd.s  {ya}, {tmx}, {dy}",
                    "add     {la}, {col}, {ahead}",
                    "float.s {ha}, {la}, 1",
                    "add.s   {tmx}, {tmx}, {tdx}",
                    "mov     {la}, {cell}",
                    "addx4   {cell}, {sx}, {cell}",
                    "add     {col}, {col}, {sx}",
                    "j       3f",
                    "2:",
                    "mov.s   {ha}, {hx0}",
                    "madd.s  {ha}, {tmy}, {hdx}",
                    "float.s {ya}, {ty}, 0",
                    "add.s   {tmy}, {tmy}, {tdy}",
                    "mov     {la}, {cell}",
                    "addx4   {cell}, {iy}, {cell}",
                    "add     {ty}, {ty}, {sy}",
                    "3:",
                    // The first crossing's midpoint and height, over the previous point.
                    "add.s   {hp}, {hp}, {ha}",
                    "sub.s   {yp}, {yp}, {ya}",
                    "olt.s   b0, {tmx}, {tmy}",
                    "float.s {t2}, {col}, 0",
                    "bf      b0, 4f",
                    "mov.s   {yb}, {y0}",
                    "madd.s  {yb}, {tmx}, {dy}",
                    "add     {lb}, {col}, {ahead}",
                    "float.s {hb}, {lb}, 1",
                    "add.s   {tmx}, {tmx}, {tdx}",
                    "mov     {lb}, {cell}",
                    "addx4   {cell}, {sx}, {cell}",
                    "add     {col}, {col}, {sx}",
                    "j       5f",
                    "4:",
                    "mov.s   {hb}, {hx0}",
                    "madd.s  {hb}, {tmy}, {hdx}",
                    "float.s {yb}, {ty}, 0",
                    "add.s   {tmy}, {tmy}, {tdy}",
                    "mov     {lb}, {cell}",
                    "addx4   {cell}, {iy}, {cell}",
                    "add     {ty}, {ty}, {sy}",
                    "5:",
                    // Both crossings' fractions and parts, interleaved; the first's writes, then
                    // the second's.
                    "sub.s   {t1}, {hp}, {t1}",
                    "add.s   {hp}, {ha}, {hb}",
                    "sub.s   {ha}, {ya}, {yb}",
                    "mul.s   {t1}, {yp}, {t1}",
                    "lsi     {ya}, {la}, 4",
                    "sub.s   {yp}, {yp}, {t1}",
                    "add.s   {ya}, {ya}, {t1}",
                    "sub.s   {t2}, {hp}, {t2}",
                    "lsi     {hp}, {la}, 0",
                    "mul.s   {t2}, {ha}, {t2}",
                    "add.s   {hp}, {hp}, {yp}",
                    "ssi     {ya}, {la}, 4",
                    "sub.s   {ha}, {ha}, {t2}",
                    "ssi     {hp}, {la}, 0",
                    "lsi     {ya}, {lb}, 4",
                    "lsi     {hp}, {lb}, 0",
                    "add.s   {ya}, {ya}, {t2}",
                    "add.s   {hp}, {hp}, {ha}",
                    "addi    {n}, {n}, -1",
                    "mov.s   {yp}, {yb}",
                    "ssi     {ya}, {lb}, 4",
                    "ssi     {hp}, {lb}, 0",
                    "mov.s   {hp}, {hb}",
                    "bnez    {n}, 1b",
                    tmx = inout(freg) tmx,
                    tmy = inout(freg) tmy,
                    yp = inout(freg) y_prev,
                    hp = inout(freg) hx_prev,
                    tdx = in(freg) tdx,
                    tdy = in(freg) tdy,
                    dy = in(freg) dy,
                    y0 = in(freg) y0,
                    hdx = in(freg) hdx,
                    hx0 = in(freg) hx0,
                    ya = out(freg) _,
                    ha = out(freg) _,
                    yb = out(freg) _,
                    hb = out(freg) _,
                    t1 = out(freg) _,
                    t2 = out(freg) _,
                    cell = inout(reg) cell,
                    col = inout(reg) column,
                    ty = inout(reg) target_y,
                    n = inout(reg) n,
                    sx = in(reg) step_x,
                    sy = in(reg) step_y,
                    iy = in(reg) index_y_inc,
                    ahead = in(reg) ahead,
                    la = out(reg) _,
                    lb = out(reg) _,
                    out("b0") _,
                    options(nostack)
                );
            }
            let _ = n;
        }
        if dist % 2 == 1 {
            // The last crossing: the walk's state after it is not read.
            #[allow(unused_assignments)]
            let (cell_a, x_a, y_a, hx_a) = cross!();
            self.add(cell_a, y_prev - y_a, hx_prev + hx_a - x_a);
            hx_prev = hx_a;
            y_prev = y_a;
        }
        self.add(self.at(end_x + end_y * w), y_prev - y1, hx_prev + halve(x1) - end_x as f32);
    }
}

/// The longest segment the walk takes, as the sum of its extents in x and y, so that rounding
/// cannot lead it out of the raster.
///
/// The walk makes a fixed number of crossings, each time the earlier of the next column's and the
/// next row's. It leaves the segment's own rows and columns only by crossing an edge past the end
/// of one axis while two or more crossings are left on the other. In units of the segment, the
/// first of those two is due at least `1 / LONGEST` before the end, and the edge past it at the
/// end or later, so the two computed times would have to be off by `1 / LONGEST` between them.
/// Each time is a sum of equal steps. With `u = 2^-24` and `k` steps its relative error is at most
/// `u * (k / 2 + 6)`: `k / 2 + 1` from the additions, the rest from the first term and the
/// reciprocal. Both axes together make at most `LONGEST + 3` steps, so the errors add up to half of
/// `1 / LONGEST`. They would reach it a little below 5800.
const LONGEST: usize = 4096;

/// The cells a segment starts and ends in along one axis, and the first cell edge it crosses,
/// for a segment from `v0` to `v1` that runs toward lower coordinates when `back` is 1. A
/// coordinate exactly on an edge belongs to the cell the segment is inside of there: the one
/// below the edge at the start of a segment running back, or at the end of one running forward.
/// Neither of those coordinates is zero, since the other end is lower still.
#[inline(always)]
fn span(v0: f32, v1: f32, back: u32) -> (i32, i32, i32) {
    if back != 0 {
        let start = ceil_index(v0) - 1;
        (start, index_of(v1), start)
    } else {
        let start = index_of(v0);
        (start, ceil_index(v1) - 1, start + 1)
    }
}

/// `ceil(value)` as an integer, for a coordinate inside the raster, as `index_of` truncates one.
#[inline(always)]
fn ceil_index(value: f32) -> i32 {
    // SAFETY: as in `index_of`.
    unsafe { crate::platform::ceil_i32_unchecked(value) }
}

/// The fractional part of a coordinate inside the raster, through the same unchecked convert.
#[inline(always)]
fn fract_of(value: f32) -> f32 {
    value - index_of(value) as f32
}

/// `magnitude`, negated when `sign`'s sign bit is set, as `copysign` does for floats.
#[inline(always)]
fn with_sign_of(magnitude: i32, sign: f32) -> i32 {
    let mask = (sign.to_bits() as i32) >> 31;
    (magnitude ^ mask) - mask
}

/// Pixels taken at once.
const BLOCK: usize = 4;

/// The coverage of the first `pixels` cells, written over them: four cells become one, so what is
/// written stays behind what is read.
#[inline(never)]
fn cover<R: Rule>(cells: &mut [f32], pixels: usize) -> &mut [u8] {
    let blocks = pixels.div_ceil(BLOCK);
    assert!(blocks * BLOCK <= cells.len());
    let cells = cells.as_mut_ptr();
    // SAFETY: the assertion keeps every block inside the slice. The pixels take a quarter of the
    // cells' memory, and any bits are an `f32` as they are four `u8`s.
    unsafe {
        R::cover(cells, blocks);
        core::slice::from_raw_parts_mut(cells.cast::<u8>(), pixels)
    }
}

/// How a pixel's accumulated winding area becomes coverage.
trait Rule {
    /// The coverage byte for a running total.
    fn coverage(height: f32) -> u8;

    /// Four pixels' coverage, the first pixel's in the lowest byte, advancing the running total.
    #[inline(always)]
    fn block(height: &mut f32, deltas: &[f32; BLOCK]) -> u32 {
        u32::from_le_bytes(block_totals(height, deltas).map(Self::coverage))
    }

    /// Writes the coverage of `blocks` blocks from `cells` over their start, a byte a pixel.
    ///
    /// # Safety
    ///
    /// `cells` must be valid for reads and writes of `blocks` blocks.
    #[inline(always)]
    unsafe fn cover(cells: *mut f32, blocks: usize) {
        let mut height = 0.0;
        for block in 0..blocks {
            // SAFETY: the caller's promise. The word written is at or before the block just read.
            unsafe {
                let covered = Self::block(&mut height, &*cells.add(block * BLOCK).cast());
                cells.cast::<u32>().add(block).write(covered.to_le());
            }
        }
    }
}

/// Covered where the winding number is not zero.
struct NonZero;

/// Covered where the winding number is odd.
struct EvenOdd;

/// Four pixels' running totals, serially: the fewest additions, for the target's in-order core.
#[cfg(target_arch = "xtensa")]
#[inline(always)]
fn block_totals(height: &mut f32, d: &[f32; BLOCK]) -> [f32; BLOCK] {
    let h0 = *height + d[0];
    let h1 = h0 + d[1];
    let h2 = h1 + d[2];
    let h3 = h2 + d[3];
    *height = h3;
    [h0, h1, h2, h3]
}

/// Four pixels' running totals: a prefix sum inside the block, then the total before it added to
/// each. Only that last addition waits on the previous block, so a wide core overlaps blocks, and
/// the SIMD form makes the same additions, so every target but Xtensa renders the same bytes. The
/// grouping changes the rounding, so the bytes depend on blocks starting at the raster's first pixel.
#[cfg(not(target_arch = "xtensa"))]
#[inline(always)]
fn block_totals(height: &mut f32, d: &[f32; BLOCK]) -> [f32; BLOCK] {
    let s1 = d[1] + d[0];
    let s2 = d[2] + d[1];
    let s3 = d[3] + d[2];
    let p2 = s2 + d[0];
    let p3 = s3 + s1;
    let h = *height;
    *height = p3 + h;
    [d[0] + h, s1 + h, p2 + h, p3 + h]
}

impl Rule for NonZero {
    #[inline(always)]
    fn coverage(height: f32) -> u8 {
        let coverage = abs(height) * 255.9;
        // The clamp to 255.0 is an integer `min` on the bits, which has no branch. `abs` leaves
        // `coverage` non-negative or NaN. Non-negative floats order as their bits do, and every NaN
        // pattern is above 255.0's bits, so a NaN lands on 255.0 as well. That makes the
        // conversion below total for every input, with no argument about what the geometry can
        // produce.
        let coverage = f32::from_bits(coverage.to_bits().min(255f32.to_bits()));
        // SAFETY: `coverage` is in `[0.0, 255.0]` by the clamp above.
        unsafe { coverage.to_int_unchecked::<u8>() }
    }

    /// `block_totals`' additions lane for lane, then the four conversions at once.
    #[cfg(all(
        feature = "simd",
        any(
            all(
                any(target_arch = "x86", target_arch = "x86_64"),
                target_feature = "sse2",
                target_feature = "fxsr"
            ),
            all(target_arch = "aarch64", target_feature = "neon"),
            all(target_arch = "wasm32", target_feature = "simd128")
        )
    ))]
    #[inline(always)]
    fn block(height: &mut f32, deltas: &[f32; BLOCK]) -> u32 {
        use fearless_simd::{Level, Simd, dispatch, f32x4, i32x4, prelude::*, u16x8, u32x4};

        #[inline(always)]
        fn block<S: Simd>(simd: S, height: &mut f32, deltas: &[f32; BLOCK]) -> u32 {
            let zero = f32x4::splat(simd, 0.0);
            let x = f32x4::from_slice(simd, deltas);
            // [d0, d1 + d0, d2 + d1, d3 + d2]
            let x = x + zero.slide::<3>(x);
            // [d0, d1 + d0, (d2 + d1) + d0, (d3 + d2) + (d1 + d0)]
            let x = x + zero.slide::<2>(x);
            let x = x + *height;
            *height = x[3];
            // `min_precise` takes 255.0 where a lane is NaN, as `coverage` does.
            let c = (x.abs() * 255.9).min_precise(255.0).to_int::<i32x4<S>>();
            // Narrowed in the vector: shifting four lanes into place needs per-lane shifts, which
            // SSE2 lacks, and costs about ten instructions a block without them.
            let words = simd.relaxed_narrow_i32x4(c, c).bitcast::<u16x8<S>>();
            simd.relaxed_narrow_u16x8(words, words).bitcast::<u32x4<S>>()[0]
        }

        dispatch!(Level::baseline(), simd => block(simd, height, deltas))
    }

    /// The trait's loop with `block_totals` and `coverage`, hand-scheduled. A float operation's
    /// result takes four cycles, so each pixel's conversion fills the wait of the next one's
    /// addition. `utrunc.s` saturates, NaN included, so the clamp comes after it, as an integer.
    #[cfg(target_arch = "xtensa")]
    #[inline(always)]
    unsafe fn cover(cells: *mut f32, blocks: usize) {
        if blocks == 0 {
            return;
        }
        // SAFETY: reads and writes the cells the caller promises. All four loads of a block come before
        // its stores, which go to cells at or before it.
        unsafe {
            core::arch::asm!(
                "1:",
                "l32i   {c0}, {p}, 0",
                "l32i   {c1}, {p}, 4",
                "l32i   {c2}, {p}, 8",
                "addi   {n}, {n}, -1",
                "or     {c0}, {c0}, {c1}",
                "l32i   {c1}, {p}, 12",
                "or     {c0}, {c0}, {c2}",
                "or     {c0}, {c0}, {c1}",
                "bnez   {c0}, 2f",
                // No edge: the last pixel's coverage, four times.
                "mull   {c0}, {c3}, {ones}",
                "addi   {p}, {p}, 16",
                "s32i   {c0}, {out}, 0",
                "addi   {out}, {out}, 4",
                "bnez   {n}, 1b",
                "j      3f",
                "2:",
                "lsi    {d0}, {p}, 0",
                "lsi    {d1}, {p}, 4",
                "add.s  {d0}, {h}, {d0}",
                "lsi    {d2}, {p}, 8",
                "lsi    {d3}, {p}, 12",
                "addi   {p}, {p}, 16",
                "add.s  {d1}, {d0}, {d1}",
                "abs.s  {t0}, {d0}",
                "mul.s  {t0}, {t0}, {k}",
                "add.s  {d2}, {d1}, {d2}",
                "abs.s  {t1}, {d1}",
                "mul.s  {t1}, {t1}, {k}",
                "utrunc.s {c0}, {t0}, 0",
                "add.s  {h}, {d2}, {d3}",
                "abs.s  {t2}, {d2}",
                "mul.s  {t2}, {t2}, {k}",
                "utrunc.s {c1}, {t1}, 0",
                "minu   {c0}, {c0}, {most}",
                "abs.s  {t3}, {h}",
                "mul.s  {t3}, {t3}, {k}",
                "s8i    {c0}, {out}, 0",
                "utrunc.s {c2}, {t2}, 0",
                "minu   {c1}, {c1}, {most}",
                "s8i    {c1}, {out}, 1",
                "utrunc.s {c3}, {t3}, 0",
                "minu   {c2}, {c2}, {most}",
                "s8i    {c2}, {out}, 2",
                "minu   {c3}, {c3}, {most}",
                "s8i    {c3}, {out}, 3",
                "addi   {out}, {out}, 4",
                "bnez   {n}, 1b",
                "3:",
                p = inout(reg) cells => _,
                out = inout(reg) cells => _,
                n = inout(reg) blocks => _,
                most = in(reg) 255,
                ones = in(reg) 0x0101_0101,
                k = in(freg) 255.9f32,
                h = inout(freg) 0f32 => _,
                d0 = out(freg) _, d1 = out(freg) _, d2 = out(freg) _, d3 = out(freg) _,
                t0 = out(freg) _, t1 = out(freg) _, t2 = out(freg) _, t3 = out(freg) _,
                c0 = out(reg) _, c1 = out(reg) _, c2 = out(reg) _, c3 = inout(reg) 0 => _,
                options(nostack),
            );
        }
    }
}

impl Rule for EvenOdd {
    /// The running total folded into `[0, 1]`: its magnitude mod 2, reflected above 1. Infinite or
    /// NaN totals give NaN, which `NonZero::coverage` maps to 255.
    #[inline(always)]
    fn coverage(height: f32) -> u8 {
        let c = abs(height);
        let c = c - 2.0 * floor(c * 0.5);
        NonZero::coverage(if c > 1.0 {
            2.0 - c
        } else {
            c
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The integer clamp in `coverage` against the float comparison it replaced, NaN included.
    #[test]
    fn coverage_matches_the_float_clamp() {
        let float_clamp = |height: f32| {
            let coverage = abs(height) * 255.9;
            let coverage = if coverage < 255.0 {
                coverage
            } else {
                255.0
            };
            unsafe { coverage.to_int_unchecked::<u8>() }
        };
        for bits in (0..=u32::MAX).step_by(251) {
            let height = f32::from_bits(bits);
            assert_eq!(NonZero::coverage(height), float_clamp(height), "height {height:e}");
        }
    }

    /// `NonZero::block`, which is SIMD where the target has it, against `block_totals` and `coverage` a
    /// pixel at a time: the same bytes, and the same total after, NaN aside.
    #[test]
    fn nonzero_block_matches_its_totals() {
        let special = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.5,
            0.9965,
            255.0,
            1e-40,
            1e30,
            -1e30,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
            -f32::NAN,
        ];
        let values: Vec<f32> =
            special.into_iter().chain((0..=u32::MAX).step_by(1_000_003).map(f32::from_bits)).collect();
        for w in values.windows(5).chain(special.windows(5)) {
            let deltas = [w[0], w[1], w[2], w[3]];
            let (mut got, mut want) = (w[4], w[4]);
            let bytes = NonZero::block(&mut got, &deltas);
            let expected = block_totals(&mut want, &deltas).map(NonZero::coverage);
            assert_eq!(bytes.to_le_bytes(), expected, "deltas {deltas:?}, height {:e}", w[4]);
            assert!(got.to_bits() == want.to_bits() || got.is_nan() && want.is_nan(), "{got:e} {want:e}");
        }
    }

    /// A raster's bytes against its blocks taken one by one from a copy, for every size up to 9 by 5: the
    /// bytes are written over the cells they come from, and the last block reads into the slack.
    fn coverage_matches_blocks<R: Rule>() {
        for (w, h) in (0..=9).flat_map(|w| (0..=5).map(move |h| (w, h))) {
            let mut raster = Raster::new(w, h);
            let RasterBuffer::Owned(cells) = &mut raster.a else {
                unreachable!()
            };
            for (i, cell) in cells.iter_mut().enumerate() {
                *cell = match i % 11 {
                    0..=3 => 0.0,
                    7 if i > 30 => f32::NAN,
                    k => (k as f32 - 6.5) * 0.23,
                };
            }
            let copy = cells.clone();
            let mut height = 0.0;
            let want: Vec<u8> = copy
                .chunks_exact(BLOCK)
                .flat_map(|deltas| block_totals(&mut height, deltas.try_into().unwrap()).map(R::coverage))
                .take(w * h)
                .collect();
            let bitmap = raster.coverage_by::<R>();
            assert_eq!(&*bitmap, want, "{w} by {h}");

            let mut spans = vec![0; w * h];
            let mut last = None;
            for (y, x, bytes) in bitmap.rows() {
                assert!(last < Some(y) && x + bytes.len() <= w);
                assert!(bytes[0] != 0 && bytes[bytes.len() - 1] != 0, "a span has an empty end");
                spans[y * w + x..][..bytes.len()].copy_from_slice(bytes);
                last = Some(y);
            }
            assert_eq!(spans, want, "{w} by {h}, by rows");
            assert_eq!((raster.width(), raster.height()), (0, 0));
        }
    }

    #[test]
    fn coverage_is_written_over_its_cells() {
        coverage_matches_blocks::<NonZero>();
        coverage_matches_blocks::<EvenOdd>();
    }

    /// Even-odd coverage of a running total: whole windings alternate between empty and covered,
    /// and a fraction between them is the distance to the nearer even winding.
    #[test]
    fn even_odd_folds_windings() {
        for (height, want) in [
            (0.0, 0),
            (1.0, 255),
            (-1.0, 255),
            (2.0, 0),
            (-2.0, 0),
            (3.0, 255),
            (0.5, 127),
            (1.5, 127),
            (2.25, 63),
            (-2.25, 63),
            (f32::INFINITY, 255),
            (f32::NAN, 255),
        ] {
            assert_eq!(EvenOdd::coverage(height), want, "height {height}");
        }
    }
}
