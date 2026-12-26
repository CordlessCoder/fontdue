/// The nearest whole number, halves away from zero, as `f32::round` gives, saturating to `i32`.
#[inline(always)]
pub fn round_i32(value: f32) -> i32 {
    // Just below 0.5, so that the largest float under a half does not round up in the addition.
    const HALF: f32 = 0.5f32.next_down();
    if super::abs(value) < 8388608.0 {
        // SAFETY: the sum is under 2^23 + 1 in magnitude.
        unsafe { super::as_i32_unchecked(value + super::copysign(HALF, value)) }
    } else {
        value as i32
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rounds_as_std_does() {
        let edges = [0.49999997, 0.5, 1.5, 2.5, 8388607.5, 8388608.0, f32::MAX, f32::INFINITY, f32::NAN];
        for value in edges.into_iter().chain((0..=u32::MAX).step_by(4099).map(f32::from_bits)) {
            assert_eq!(super::round_i32(value), value.round() as i32, "{value:e}");
            assert_eq!(super::round_i32(-value), (-value).round() as i32, "{:e}", -value);
        }
    }
}
