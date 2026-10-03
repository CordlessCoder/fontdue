/// The square root, correctly rounded. `libm` takes the hardware instruction on x86, aarch64 and
/// wasm32, and a software one elsewhere, Xtensa included.
#[inline(always)]
pub fn sqrt(x: f32) -> f32 {
    libm::sqrtf(x)
}
