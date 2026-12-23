pub mod audio;
pub mod hevc;
pub mod rtp;
pub mod video;

fn av(code: i32) -> anyhow::Result<i32> {
    if code >= 0 {
        return Ok(code);
    }
    let mut text = [0 as std::ffi::c_char; 128];
    let text = unsafe {
        ffmpeg_sys_next::av_strerror(code, text.as_mut_ptr(), text.len());
        std::ffi::CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
    };
    anyhow::bail!("{text}")
}

pub struct Still {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Still {
    pub fn new(picture: &video::Picture, turns: u32) -> Self {
        let (w, h) = (picture.width as usize, picture.height as usize);
        let rgb = picture.to_rgb();
        if turns.is_multiple_of(4) {
            return Self { width: picture.width, height: picture.height, rgb };
        }
        let (tw, th) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        let mut turned = Vec::with_capacity(rgb.len());
        for y in 0..th {
            for x in 0..tw {
                let (sx, sy) = match turns % 4 {
                    1 => (y, h - 1 - x),
                    2 => (w - 1 - x, h - 1 - y),
                    _ => (w - 1 - y, x),
                };
                let at = (sy * w + sx) * 3;
                turned.extend_from_slice(&rgb[at..at + 3]);
            }
        }
        Self { width: tw as u32, height: th as u32, rgb: turned }
    }

    pub fn to_png(&self) -> anyhow::Result<Vec<u8>> {
        encode_png(self.width, self.height, png::ColorType::Rgb, &self.rgb)
    }
}

pub fn encode_png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.write_header()?.write_image_data(pixels)?;
    Ok(out)
}

pub fn decode_png(bytes: &[u8]) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info()?;
    let size = reader.output_buffer_size().ok_or_else(|| anyhow::anyhow!("the image is too big"))?;
    let mut pixels = vec![0; size];
    let info = reader.next_frame(&mut pixels)?;
    pixels.truncate(info.buffer_size());
    if info.color_type == png::ColorType::GrayscaleAlpha {
        pixels = pixels.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
    }
    Ok((info.width, info.height, pixels))
}
