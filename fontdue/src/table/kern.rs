use crate::HashMap;
use ttf_parser::GlyphId;
use ttf_parser::kern::{Format, Subtable, Table};

/// The first horizontal subtable that lists its values by pairs of glyphs or of classes.
pub fn horizontal_kerning(table: Table<'_>) -> Option<Subtable<'_>> {
    table.subtables.into_iter().find(|subtable| {
        subtable.horizontal && matches!(subtable.format, Format::Format0(_) | Format::Format3(_))
    })
}

/// What `glyphs_kerning` finds for every pair of a font's `glyphs`, keyed by the left glyph in the
/// high half and the right in the low. `LazyFont` asks it for each pair as it comes up. It misses
/// pairs that are listed out of order, so they are left out here too.
pub fn kerned_pairs(kerning: &Subtable<'_>, glyphs: u16) -> HashMap<u32, i16> {
    let kerned = |left: u16, right: u16| {
        let value = kerning.glyphs_kerning(GlyphId(left), GlyphId(right))?;
        Some((u32::from(left) << 16 | u32::from(right), value))
    };
    if let Format::Format0(listed) = &kerning.format {
        listed.pairs.into_iter().filter_map(|pair| kerned(pair.left().0, pair.right().0)).collect()
    } else {
        (0..glyphs).flat_map(|left| (0..glyphs).filter_map(move |right| kerned(left, right))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// An Apple subtable. Bit 7 of `coverage` is set when it is for vertical text.
    fn subtable(format: u8, coverage: u8, data: &[u8]) -> Vec<u8> {
        let header = (8 + data.len() as u32).to_be_bytes();
        [&header, &[coverage, format, 0, 0], data].concat()
    }

    fn pairs(pairs: &[(u16, u16, i16)]) -> Vec<u8> {
        let mut data = [pairs.len() as u16, 0, 0, 0].map(u16::to_be_bytes).concat();
        for &(left, right, value) in pairs {
            data.extend([left, right, value as u16].map(u16::to_be_bytes).concat());
        }
        data
    }

    /// The pairs of a table of `subtables` in a font of three glyphs, in order.
    fn kerned(subtables: &[Vec<u8>]) -> Vec<(u32, i16)> {
        let mut data = [1, 0, 0, subtables.len() as u16].map(u16::to_be_bytes).concat();
        data.extend(subtables.concat());
        let kerning = horizontal_kerning(Table::parse(&data).unwrap()).unwrap();
        let mut kerned: Vec<_> = kerned_pairs(&kerning, 3).into_iter().collect();
        kerned.sort_unstable();
        kerned
    }

    #[test]
    fn a_vertical_subtable_is_passed_over() {
        let vertical = subtable(0, 0x80, &pairs(&[(1, 1, 9)]));
        let horizontal = subtable(0, 0, &pairs(&[(1, 1, -50), (1, 2, 30)]));
        assert_eq!(kerned(&[vertical, horizontal]), [(0x1_0001, -50), (0x1_0002, 30)]);
    }

    #[test]
    fn classes_are_expanded_to_pairs() {
        // Three glyphs, two values, two classes on each side; the values; the left and the right
        // classes of the glyphs; and the value for each pair of classes.
        let classes =
            [&[0, 3, 2, 2, 2, 0][..], &[0, 0, 0xff, 0xce], &[0, 1, 0], &[0, 1, 1], &[0, 0, 0, 1]].concat();
        let kerned = kerned(&[subtable(3, 0, &classes)]);
        assert_eq!(kerned.len(), 9);
        let some: Vec<_> = kerned.into_iter().filter(|&(_, value)| value != 0).collect();
        assert_eq!(some, [(0x1_0001, -50), (0x1_0002, -50)]);
    }

    #[test]
    fn pairs_out_of_order_are_as_a_search_finds_them() {
        let listed = [(2, 2, 1), (2, 1, 2), (1, 2, 3), (1, 1, 4)];
        let data = [&[0, 1, 0, 0, 0, 0, 0, 1][..], &subtable(0, 0, &pairs(&listed))].concat();
        let kerning = horizontal_kerning(Table::parse(&data).unwrap()).unwrap();
        let kerned = kerned_pairs(&kerning, 3);
        for (left, right, _) in listed {
            let found = kerning.glyphs_kerning(GlyphId(left), GlyphId(right));
            assert_eq!(kerned.get(&(u32::from(left) << 16 | u32::from(right))).copied(), found);
        }
    }
}
