pub mod baseline_tests;
pub mod letter_render_tests;
pub mod tolerance_tests;

pub static FONT_NAMES: [&str; 8] = [
    "Roboto-Regular",
    "RobotoMono-Regular",
    "Comfortaa-Regular",
    "Inconsolata-Regular",
    "FasterOne-Regular",
    "Exo2-Regular",
    "GreatVibes-Regular",
    "modernpics",
];
pub static FONTS: [&[u8]; 8] = [
    include_bytes!("../../resources/fonts/Roboto-Regular.ttf"),
    include_bytes!("../../resources/fonts/RobotoMono-Regular.ttf"),
    include_bytes!("../../resources/fonts/Comfortaa-Regular.ttf"),
    include_bytes!("../../resources/fonts/Inconsolata-Regular.ttf"),
    include_bytes!("../../resources/fonts/FasterOne-Regular.ttf"),
    include_bytes!("../../resources/fonts/Exo2-Regular.otf"),
    include_bytes!("../../resources/fonts/GreatVibes-Regular.otf"),
    include_bytes!("../../resources/fonts/modernpics.otf"),
];

/// A reference PNG's width, height and 8-bit grayscale pixels.
pub fn decode_png(path: &std::path::Path) -> Option<(usize, usize, Vec<u8>)> {
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut reader = png::Decoder::new(file).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    Some((info.width as usize, info.height as usize, buf))
}
