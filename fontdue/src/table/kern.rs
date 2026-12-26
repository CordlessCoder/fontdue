use crate::HashMap;
use alloc::vec;
use alloc::vec::Vec;
use core::hash::Hash;
use core::ops::Deref;
use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};
use ttf_parser::kern::{Format, Subtable};
use ttf_parser::opentype_layout::{Feature, LayoutTable, Lookup, LookupSubtable};
use ttf_parser::{Face, GlyphId, Tag};

/// The kerning in a font file, for horizontal text.
pub enum FileKerning<'a> {
    /// The pair subtables of each lookup of the `kern` feature. The lookups add up, and in each the
    /// first subtable that has the pair settles it.
    Gpos(Vec<Vec<PairSubtable<'a>>>),
    /// A subtable that lists its values by pairs of glyphs or of classes.
    Kern(Subtable<'a>),
}

impl<'a> FileKerning<'a> {
    /// A font whose `GPOS` table kerns has its `kern` table ignored, as shapers do.
    pub fn new(face: &Face<'a>) -> Option<Self> {
        let tables = face.tables();
        if let Some((gpos, feature)) = tables.gpos.and_then(|gpos| Some((gpos, kern_feature(&gpos)?))) {
            let pairs = |lookup: Lookup<'a>| {
                (0..lookup.subtables.len()).filter_map(|index| lookup.subtables.get(index)).collect()
            };
            let lookups = feature.lookup_indices.into_iter().filter_map(|index| gpos.lookups.get(index));
            return Some(FileKerning::Gpos(lookups.map(pairs).collect()));
        }
        let mut subtables = tables.kern?.subtables.into_iter();
        let listed = |format: &Format| matches!(format, Format::Format0(_) | Format::Format3(_));
        subtables.find(|subtable| subtable.horizontal && listed(&subtable.format)).map(FileKerning::Kern)
    }

    /// The kerning of a pair in font units, unless it is zero.
    pub fn get(&self, left: u16, right: u16) -> Option<i16> {
        let value = match self {
            FileKerning::Gpos(lookups) => {
                let in_subtable = |pairs: &PairSubtable| pairs.adjustment(pairs.place(left)?, right);
                let in_lookup = |subtables: &Vec<PairSubtable>| subtables.iter().find_map(in_subtable);
                lookups.iter().filter_map(in_lookup).fold(0, i16::saturating_add)
            }
            FileKerning::Kern(subtable) => subtable.glyphs_kerning(GlyphId(left), GlyphId(right))?,
        };
        (value != 0).then_some(value)
    }
}

/// The `kern` feature for Latin text, or else for any script, in the script's default language.
fn kern_feature<'a>(gpos: &LayoutTable<'a>) -> Option<Feature<'a>> {
    let first = [b"latn", b"DFLT"].into_iter().filter_map(|tag| gpos.scripts.find(Tag::from_bytes(tag)));
    first.chain(gpos.scripts).filter_map(|script| script.default_language).find_map(|language| {
        let mut features = language.feature_indices.into_iter().filter_map(|index| gpos.features.get(index));
        features.find(|feature| feature.tag == Tag::from_bytes(b"kern"))
    })
}

/// A pair adjustment subtable, with its bytes for the one thing `ttf-parser` cannot tell: which glyphs
/// a pair set lists.
#[derive(Clone, Copy)]
pub struct PairSubtable<'a> {
    pairs: PairAdjustment<'a>,
    data: &'a [u8],
}

impl<'a> LookupSubtable<'a> for PairSubtable<'a> {
    fn parse(mut data: &'a [u8], mut kind: u16) -> Option<Self> {
        // An extension: the kind of the subtable it stands for, and a 32-bit offset to it.
        if kind == 9 {
            kind = read(data, 2)?;
            let offset = u32::from(read(data, 4)?) << 16 | u32::from(read(data, 6)?);
            data = data.get(usize::try_from(offset).ok()?..)?;
        }
        if kind != 2 {
            return None;
        }
        match PositioningSubtable::parse(data, kind)? {
            PositioningSubtable::Pair(pairs) => Some(PairSubtable {
                pairs,
                data,
            }),
            _ => None,
        }
    }
}

fn read(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..)?.first_chunk().map(|bytes| u16::from_be_bytes(*bytes))
}

impl PairSubtable<'_> {
    /// Which of the subtable's pair sets, or of its left classes, `left` has.
    fn place(&self, left: u16) -> Option<u16> {
        let left = GlyphId(left);
        match &self.pairs {
            PairAdjustment::Format1 {
                coverage,
                ..
            } => coverage.get(left),
            PairAdjustment::Format2 {
                coverage,
                classes,
                ..
            } => coverage.contains(left).then(|| classes.0.get(left)),
        }
    }

    /// What the subtable adds between a left glyph with this place and `right`, or `None` if it leaves
    /// the pair to the subtable after it. One of classes settles every pair of a glyph it covers.
    fn adjustment(&self, place: u16, right: u16) -> Option<i16> {
        let right = GlyphId(right);
        let (left_value, _) = match &self.pairs {
            PairAdjustment::Format1 {
                sets,
                ..
            } => sets.get(place)?.get(right)?,
            PairAdjustment::Format2 {
                classes,
                matrix,
                ..
            } => matrix.get((place, classes.1.get(right)))?,
        };
        Some(left_value.x_advance)
    }

    /// The right glyphs in pair set `place`. None in a subtable of classes.
    fn listed(&self, place: u16) -> impl Iterator<Item = u16> + use<'_> {
        let read = |at| read(self.data, at);
        let set = match self.pairs {
            PairAdjustment::Format1 {
                ..
            } => read(10 + 2 * usize::from(place)).map(usize::from),
            PairAdjustment::Format2 {
                ..
            } => None,
        };
        // A record is the right glyph and two values, with 16 bits for each bit set in the low half of
        // their formats.
        let fields = |format| read(format).map_or(0, |format| (format as u8).count_ones() as usize);
        let record = 2 + 2 * (fields(4) + fields(6));
        let records = set.into_iter().flat_map(move |set| {
            (0..usize::from(read(set).unwrap_or(0))).map(move |index| set + 2 + index * record)
        });
        records.map_while(read)
    }
}

/// Kerning by classes: glyphs that kern alike on one side of a pair share a class for that side.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClassKerning<C = Vec<u16>, V = Vec<i16>> {
    /// Each glyph's class on the left of a pair, which is a row of `values`. It and the other tables
    /// are empty in a font without kerning.
    pub left: C,
    /// Each glyph's class on the right, which is a column.
    pub right: C,
    pub columns: usize,
    /// In font units, row by row.
    pub values: V,
}

impl<C: Deref<Target = [u16]>, V: Deref<Target = [i16]>> ClassKerning<C, V> {
    /// The kerning of a pair, unless it is zero.
    #[inline(always)]
    pub fn get(&self, left: u16, right: u16) -> Option<i16> {
        let row = usize::from(*self.left.get(usize::from(left))?);
        let column = usize::from(*self.right.get(usize::from(right))?);
        let value = *self.values.get(row * self.columns + column)?;
        (value != 0).then_some(value)
    }
}

impl ClassKerning {
    /// What `file` gives for each pair of a font's `glyphs`.
    pub fn new(file: &FileKerning<'_>, glyphs: u16) -> Self {
        match file {
            FileKerning::Gpos(lookups) => Self::from_lookups(lookups, glyphs),
            FileKerning::Kern(subtable) => Self::from_pairs(&kerned_pairs(subtable, glyphs), glyphs),
        }
        .merged()
    }

    /// The same kerning for `glyphs` alone, numbered in that order.
    pub fn subset(&self, glyphs: &[u16]) -> Self {
        if self.values.is_empty() {
            return Self::default();
        }
        let classes = |of: &[u16]| glyphs.iter().map(|&glyph| of[usize::from(glyph)]).collect();
        ClassKerning {
            left: classes(&self.left),
            right: classes(&self.right),
            ..self.clone()
        }
        .merged()
    }

    fn from_lookups(lookups: &[Vec<PairSubtable<'_>>], glyphs: u16) -> Self {
        // Left glyphs with the same places kern alike, and so do right glyphs that no pair set lists
        // and that have the same classes. One glyph of each kind stands for the rest.
        let subtables = || lookups.iter().flatten();
        let (left, lefts) =
            classes(0..glyphs, |left| subtables().map(|pairs| pairs.place(left)).collect::<Vec<_>>());
        let mut listed = vec![false; usize::from(glyphs)];
        for (pairs, &left) in subtables().flat_map(|pairs| lefts.iter().map(move |left| (pairs, left))) {
            for right in pairs.place(left).into_iter().flat_map(|place| pairs.listed(place)) {
                if let Some(listed) = listed.get_mut(usize::from(right)) {
                    *listed = true;
                }
            }
        }
        let right_classes = |right| {
            let classes = subtables().filter_map(|pairs| match &pairs.pairs {
                PairAdjustment::Format2 {
                    classes,
                    ..
                } => Some(classes.1.get(GlyphId(right))),
                PairAdjustment::Format1 {
                    ..
                } => None,
            });
            (listed[usize::from(right)].then_some(right), classes.collect::<Vec<_>>())
        };
        let (right, rights) = classes(0..glyphs, right_classes);

        let mut values = vec![0i16; lefts.len() * rights.len()];
        let mut settled = vec![None; rights.len()];
        // Many left glyphs share a class, so what each gives is worked out once.
        let mut class_rows: HashMap<(usize, usize, u16), Vec<Option<i16>>> = HashMap::default();
        for (&left, row) in lefts.iter().zip(values.chunks_exact_mut(rights.len())) {
            for (lookup, subtables) in lookups.iter().enumerate() {
                settled.fill(None);
                for (subtable, pairs) in subtables.iter().enumerate() {
                    let Some(place) = pairs.place(left) else {
                        continue;
                    };
                    if let PairAdjustment::Format1 {
                        ..
                    } = pairs.pairs
                    {
                        for glyph in pairs.listed(place).filter(|&glyph| glyph < glyphs) {
                            let settled = &mut settled[usize::from(right[usize::from(glyph)])];
                            *settled = settled.or_else(|| pairs.adjustment(place, glyph));
                        }
                    } else {
                        let class_row = class_rows.entry((lookup, subtable, place)).or_insert_with(|| {
                            rights.iter().map(|&glyph| pairs.adjustment(place, glyph)).collect()
                        });
                        for (settled, &given) in settled.iter_mut().zip(&*class_row) {
                            *settled = settled.or(given);
                        }
                    }
                    if settled.iter().all(Option::is_some) {
                        break;
                    }
                }
                for (value, settled) in row.iter_mut().zip(&settled) {
                    *value = value.saturating_add(settled.unwrap_or(0));
                }
            }
        }
        ClassKerning {
            left,
            right,
            columns: rights.len(),
            values,
        }
    }

    fn from_pairs(pairs: &[(u16, u16, i16)], glyphs: u16) -> Self {
        // Class 0 is for the glyphs in no pair.
        let classed = |glyph: &dyn Fn(&(u16, u16, i16)) -> u16| {
            let mut classes = vec![0; usize::from(glyphs)];
            let mut count = 1;
            for pair in pairs {
                let class = &mut classes[usize::from(glyph(pair))];
                if *class == 0 {
                    *class = count as u16;
                    count += 1;
                }
            }
            (classes, count)
        };
        let (left, rows) = classed(&|pair| pair.0);
        let (right, columns) = classed(&|pair| pair.1);
        let mut values = vec![0; rows * columns];
        for &(l, r, value) in pairs {
            values[usize::from(left[usize::from(l)]) * columns + usize::from(right[usize::from(r)])] = value;
        }
        ClassKerning {
            left,
            right,
            columns,
            values,
        }
    }

    /// The same kerning in as few classes as it takes, numbered in glyph order.
    fn merged(&self) -> Self {
        let at = |row: u16, column: u16| self.values[usize::from(row) * self.columns + usize::from(column)];
        let mut used = self.right.clone();
        used.sort_unstable();
        used.dedup();
        let row = |row| used.iter().map(|&column| at(row, column)).collect::<Vec<_>>();
        let (left, rows) = classes(self.left.iter().copied(), row);
        let column = |column| rows.iter().map(|&row| at(row, column)).collect::<Vec<_>>();
        let (right, columns) = classes(self.right.iter().copied(), column);
        let values: Vec<i16> =
            rows.iter().flat_map(|&row| columns.iter().map(move |&column| at(row, column))).collect();
        if values.iter().all(|&value| value == 0) {
            return Self::default();
        }
        ClassKerning {
            left,
            right,
            columns: columns.len(),
            values,
        }
    }
}

/// The class of each of `items`, by what `key` gives for it, and the first item of each class. Classes
/// are numbered as they come, which does not depend on the hash.
fn classes<K: Eq + Hash>(items: impl Iterator<Item = u16>, key: impl Fn(u16) -> K) -> (Vec<u16>, Vec<u16>) {
    let (mut by_item, mut by_key) = (HashMap::<u16, u16>::default(), HashMap::<K, u16>::default());
    let mut firsts = Vec::new();
    let classes = items.map(|item| {
        *by_item.entry(item).or_insert_with(|| {
            *by_key.entry(key(item)).or_insert_with(|| {
                firsts.push(item);
                (firsts.len() - 1) as u16
            })
        })
    });
    (classes.collect(), firsts)
}

/// The pairs that `glyphs_kerning` finds among a font's `glyphs`. It misses those that are listed out
/// of order, and `LazyFont`, which asks it for each pair, has to agree with this.
fn kerned_pairs(subtable: &Subtable<'_>, glyphs: u16) -> Vec<(u16, u16, i16)> {
    let kerned = |left: u16, right: u16| {
        let value = subtable.glyphs_kerning(GlyphId(left), GlyphId(right))?;
        (left < glyphs && right < glyphs && value != 0).then_some((left, right, value))
    };
    if let Format::Format0(listed) = &subtable.format {
        listed.pairs.into_iter().filter_map(|pair| kerned(pair.left().0, pair.right().0)).collect()
    } else {
        (0..glyphs).flat_map(|left| (0..glyphs).filter_map(move |right| kerned(left, right))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttf_parser::RawFaceTables;

    const GLYPHS: u16 = 6;

    /// The nonzero pairs of a font with these tables, with the left glyph in the high byte, after
    /// checking that every pair is the same read from the file and from the classes.
    fn kerned(gpos: Option<Vec<u16>>, kern: Option<Vec<u8>>) -> Vec<(u16, i16)> {
        let gpos: Option<Vec<u8>> = gpos.map(|words| words.into_iter().flat_map(u16::to_be_bytes).collect());
        let mut head = [0; 54];
        head[18] = 4;
        let face = Face::from_raw_tables(RawFaceTables {
            head: &head,
            hhea: &[0; 36],
            maxp: &[0, 0, 0x50, 0, 0, GLYPHS as u8],
            gpos: gpos.as_deref(),
            kern: kern.as_deref(),
            ..RawFaceTables::default()
        });
        let file = FileKerning::new(&face.unwrap()).unwrap();
        let classes = ClassKerning::new(&file, GLYPHS);
        let pairs = (0..GLYPHS).flat_map(|left| (0..GLYPHS).map(move |right| (left, right)));
        pairs
            .filter_map(|(left, right)| {
                assert_eq!(file.get(left, right), classes.get(left, right), "{left} {right}");
                Some((left << 8 | right, file.get(left, right)?))
            })
            .collect()
    }

    /// `head`, then the offset of each of `parts` from the start, then the parts.
    fn offsets(head: &[u16], parts: &[Vec<u16>]) -> Vec<u16> {
        let mut at = head.len() + parts.len();
        let mut words = head.to_vec();
        for part in parts {
            words.push(2 * at as u16);
            at += part.len();
        }
        words.extend(parts.concat());
        words
    }

    /// Records of a tag and an offset, as scripts and features are listed.
    fn tagged(parts: &[(&[u8; 4], Vec<u16>)]) -> Vec<u16> {
        let mut words = vec![parts.len() as u16];
        let mut at = 1 + 3 * parts.len();
        for (tag, part) in parts {
            words.extend([[tag[0], tag[1]], [tag[2], tag[3]]].map(u16::from_be_bytes));
            words.push(2 * at as u16);
            at += part.len();
        }
        parts.iter().for_each(|(_, part)| words.extend(part));
        words
    }

    /// A `GPOS` table of scripts, each with the feature it has, of features, each with the lookups it
    /// has, and of lookups, each of one kind of subtable.
    fn gpos(
        scripts: &[(&[u8; 4], u16)],
        features: &[(&[u8; 4], &[u16])],
        lookups: &[(u16, &[Vec<u16>])],
    ) -> Option<Vec<u16>> {
        let scripts: Vec<_> =
            scripts.iter().map(|&(tag, feature)| (tag, vec![4, 0, 0, 0xffff, 1, feature])).collect();
        let features: Vec<_> = features
            .iter()
            .map(|&(tag, lookups)| (tag, [&[0, lookups.len() as u16], lookups].concat()))
            .collect();
        let lookups: Vec<_> = lookups
            .iter()
            .map(|(kind, subtables)| offsets(&[*kind, 0, subtables.len() as u16], subtables))
            .collect();
        let lookups = offsets(&[lookups.len() as u16], &lookups);
        Some(offsets(&[1, 0], &[tagged(&scripts), tagged(&features), lookups]))
    }

    /// Each left glyph, in order, with its right glyphs and their kerning.
    fn pair_sets(sets: &[(u16, &[(u16, i16)])]) -> Vec<u16> {
        // The left glyph's value is a placement and an advance, and the right's is an advance.
        let mut words = vec![1, 0, 0b101, 0b100, sets.len() as u16];
        words.resize(5 + sets.len(), 0);
        for (index, (_, pairs)) in sets.iter().enumerate() {
            words[5 + index] = 2 * words.len() as u16;
            words.push(pairs.len() as u16);
            words.extend(pairs.iter().flat_map(|&(right, value)| [right, 99, value as u16, 77]));
        }
        words[1] = 2 * words.len() as u16;
        words.extend([1, sets.len() as u16]);
        words.extend(sets.iter().map(|(left, _)| left));
        words
    }

    /// Two classes on each side: `value` between the glyphs of `left` and those of `right`, and zero
    /// between those of `left` and any other.
    fn two_classes(left: &[u16], right: &[u16], value: i16) -> Vec<u16> {
        let coverage = [&[1, left.len() as u16], left].concat();
        let of = |glyphs: &[u16]| {
            let classes = (0..GLYPHS).map(|glyph| glyphs.contains(&glyph) as u16);
            [1, 0, GLYPHS].into_iter().chain(classes).collect::<Vec<_>>()
        };
        let mut words = vec![2, 0, 4, 0, 0, 0, 2, 2, 0, 0, 0, value as u16];
        for (offset, part) in [(1, coverage), (4, of(left)), (5, of(right))] {
            words[offset] = 2 * words.len() as u16;
            words.extend(part);
        }
        words
    }

    #[test]
    fn the_first_subtable_with_the_pair_settles_it() {
        // 1 before 2 is an exception to the classes, and so is 1 before 3, which is not to kern. The
        // last subtable would kern 1 before 5, had the classes not settled every pair of 1.
        let subtables = [
            pair_sets(&[(1, &[(2, -7), (3, 0)])]),
            two_classes(&[1, 4], &[2, 3, 4], -50),
            two_classes(&[1, 5], &[5], -9),
        ];
        let table = gpos(&[(b"latn", 0)], &[(b"kern", &[0])], &[(2, &subtables)]);
        let want = [(0x102, -7), (0x104, -50), (0x402, -50), (0x403, -50), (0x404, -50), (0x505, -9)];
        assert_eq!(kerned(table, None), want);
    }

    #[test]
    fn lookups_add_up_and_extensions_stand_for_their_subtable() {
        // The subtable starts right after the extension's four words.
        let extension = [vec![1, 2, 0, 8], two_classes(&[1], &[2], -5)].concat();
        let lookups: [(u16, &[_]); 3] = [
            (2, &[pair_sets(&[(1, &[(2, -30), (3, 4)])])]),
            (2, &[two_classes(&[1], &[2], 1)]),
            (9, &[extension]),
        ];
        let table = gpos(&[(b"latn", 0)], &[(b"kern", &[0, 2])], &lookups);
        assert_eq!(kerned(table, None), [(0x102, -35), (0x103, 4)]);
    }

    #[test]
    fn latin_kerning_is_taken_before_that_of_other_scripts() {
        let lookups: [(u16, &[_]); 2] =
            [(2, &[pair_sets(&[(1, &[(1, 1)])])]), (2, &[pair_sets(&[(2, &[(2, 2)])])])];
        let features: [(&[u8; 4], &[u16]); 3] = [(b"kern", &[0]), (b"kern", &[1]), (b"mark", &[0])];
        let from = |scripts: &[(&[u8; 4], u16)]| kerned(gpos(scripts, &features, &lookups), None);
        assert_eq!(from(&[(b"DFLT", 0), (b"latn", 1)]), [(0x202, 2)]);
        assert_eq!(from(&[(b"DFLT", 0), (b"cyrl", 1)]), [(0x101, 1)]);
        assert_eq!(from(&[(b"DFLT", 2), (b"cyrl", 1)]), [(0x202, 2)]);
    }

    /// An Apple `kern` table. Bit 7 of a subtable's `coverage` is set when it is for vertical text.
    fn kern(subtables: &[(u8, u8, Vec<u8>)]) -> Option<Vec<u8>> {
        let mut data = [1, 0, 0, subtables.len() as u16].map(u16::to_be_bytes).concat();
        for (format, coverage, subtable) in subtables {
            data.extend((8 + subtable.len() as u32).to_be_bytes());
            data.extend([*coverage, *format, 0, 0]);
            data.extend(subtable);
        }
        Some(data)
    }

    fn listed(pairs: &[(u16, u16, i16)]) -> Vec<u8> {
        let mut data = [pairs.len() as u16, 0, 0, 0].map(u16::to_be_bytes).concat();
        for &(left, right, value) in pairs {
            data.extend([left, right, value as u16].map(u16::to_be_bytes).concat());
        }
        data
    }

    #[test]
    fn a_kern_table_is_for_fonts_whose_gpos_does_not_kern() {
        let old = kern(&[(0, 0, listed(&[(3, 3, 3)]))]);
        let lookups: [(u16, &[_]); 1] = [(2, &[pair_sets(&[(1, &[(1, 1)])])])];
        let table = |feature| gpos(&[(b"latn", 0)], &[(feature, &[0])], &lookups);
        assert_eq!(kerned(table(b"kern"), old.clone()), [(0x101, 1)]);
        assert_eq!(kerned(table(b"mark"), old), [(0x303, 3)]);
    }

    #[test]
    fn a_vertical_subtable_is_passed_over() {
        let table = kern(&[(0, 0x80, listed(&[(1, 1, 9)])), (0, 0, listed(&[(1, 1, -50), (1, 2, 30)]))]);
        assert_eq!(kerned(None, table), [(0x101, -50), (0x102, 30)]);
    }

    #[test]
    fn a_kern_table_of_classes_is_read() {
        // Six glyphs, two values, two classes on each side; the values; the left and the right
        // classes of the glyphs; and the value for each pair of classes.
        let classes: [&[u8]; 5] = [
            &[0, 6, 2, 2, 2, 0],
            &[0, 0, 0xff, 0xce],
            &[0, 1, 0, 0, 0, 0],
            &[0, 1, 1, 0, 0, 0],
            &[0, 0, 0, 1],
        ];
        assert_eq!(kerned(None, kern(&[(3, 0, classes.concat())])), [(0x101, -50), (0x102, -50)]);
    }

    #[test]
    fn pairs_out_of_order_are_as_a_search_finds_them() {
        let pairs = kerned(None, kern(&[(0, 0, listed(&[(2, 2, 1), (2, 1, 2), (1, 2, 3), (1, 1, 4)]))]));
        assert!(pairs.len() < 4, "the search finds all of {pairs:?}");
    }

    #[test]
    fn a_subset_has_only_the_classes_it_needs() {
        let all = ClassKerning {
            left: vec![0, 1, 0, 2],
            right: vec![0, 0, 1, 2],
            columns: 3,
            values: vec![0, 0, 0, 0, -7, -50, 0, -50, -50],
        };
        // Without glyph 1, glyphs 2 and 3 kern alike on the right.
        let some = all.subset(&[3, 2, 0]);
        assert_eq!(some.left, [0, 1, 1]);
        assert_eq!(some.right, [0, 0, 1]);
        assert_eq!((some.columns, &some.values[..]), (2, &[-50, 0, 0, 0][..]));
        assert_eq!(all.subset(&[0, 2]), ClassKerning::default());
    }
}
