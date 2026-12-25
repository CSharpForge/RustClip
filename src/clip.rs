//! What a copied item is, independent of any operating system.

use anyhow::{Result, bail};
use image::{DynamicImage, ImageDecoder, RgbaImage, codecs::bmp::BmpDecoder};
use sha2::{Digest, Sha256};
use std::io::Cursor;

/// Bigger copies are left out of the history, so one huge copy can't slow the app down.
pub const MAX_TEXT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 64 * 1024 * 1024;
const THUMB_WIDTH: u32 = 320;
const THUMB_HEIGHT: u32 = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text = 0,
    Image = 1,
    Files = 2,
}

impl Kind {
    pub fn from_i64(value: i64) -> Kind {
        match value {
            1 => Kind::Image,
            2 => Kind::Files,
            _ => Kind::Text,
        }
    }
}

/// Data as it was read from the clipboard, before the slower conversion work.
#[derive(Debug)]
pub enum RawClip {
    Text { text: String, html: Option<Vec<u8>>, rtf: Option<Vec<u8>> },
    Png(Vec<u8>),
    /// A device-independent bitmap without the BMP file header (CF_DIB).
    Dib(Vec<u8>),
    Files(Vec<String>),
}

/// An item ready to be stored, or to be put back on the clipboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text { text: String, html: Option<Vec<u8>>, rtf: Option<Vec<u8>> },
    Image { png: Vec<u8>, thumb: Vec<u8>, width: u32, height: u32 },
    Files(Vec<String>),
}

pub struct NewClip {
    pub content: Content,
    /// Identical copies have the same hash, so copying something twice keeps one entry.
    pub hash: String,
}

impl NewClip {
    /// Returns `None` for copies that aren't worth keeping (blank or too large).
    pub fn from_raw(raw: RawClip) -> Result<Option<NewClip>> {
        let clip = match raw {
            RawClip::Text { text, html, rtf } => {
                if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
                    return Ok(None);
                }
                let hash = hash(&[b"text", text.as_bytes()]);
                let small = |data: &Vec<u8>| data.len() <= MAX_TEXT_BYTES;
                NewClip {
                    content: Content::Text { text, html: html.filter(small), rtf: rtf.filter(small) },
                    hash,
                }
            }
            RawClip::Files(files) => {
                if files.is_empty() {
                    return Ok(None);
                }
                let hash = hash(&[b"files", files.join("\n").as_bytes()]);
                NewClip { content: Content::Files(files), hash }
            }
            RawClip::Png(data) => {
                let decoder = image::codecs::png::PngDecoder::new(Cursor::new(&data))?;
                match decode(decoder)? {
                    Some(pixels) => image_clip(pixels)?,
                    None => return Ok(None),
                }
            }
            RawClip::Dib(data) => {
                let decoder = BmpDecoder::new_without_file_header(Cursor::new(&data))?;
                match decode(decoder)? {
                    Some(pixels) => image_clip(pixels)?,
                    None => return Ok(None),
                }
            }
        };
        Ok(Some(clip))
    }
}

fn decode(decoder: impl ImageDecoder) -> Result<Option<RgbaImage>> {
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Ok(None);
    }
    let mut pixels = DynamicImage::from_decoder(decoder)?.into_rgba8();
    // Some apps leave the alpha channel empty. That means "opaque", not "invisible".
    if pixels.pixels().all(|p| p[3] == 0) {
        pixels.pixels_mut().for_each(|p| p[3] = 255);
    }
    Ok(Some(pixels))
}

fn image_clip(pixels: RgbaImage) -> Result<NewClip> {
    let (width, height) = pixels.dimensions();
    let hash = hash(&[b"image", &width.to_le_bytes(), &height.to_le_bytes(), pixels.as_raw()]);
    let full = DynamicImage::ImageRgba8(pixels);
    let thumb = if width > THUMB_WIDTH || height > THUMB_HEIGHT {
        encode_png(&full.thumbnail(THUMB_WIDTH, THUMB_HEIGHT))?
    } else {
        encode_png(&full)?
    };
    let png = encode_png(&full)?;
    Ok(NewClip { content: Content::Image { png, thumb, width, height }, hash })
}

fn encode_png(image: &DynamicImage) -> Result<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut out = Vec::new();
    image.write_with_encoder(PngEncoder::new_with_quality(
        &mut out,
        CompressionType::Fast,
        FilterType::Adaptive,
    ))?;
    Ok(out)
}

fn hash(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Turns a stored PNG into a CF_DIB block, the image format every Windows app can paste.
pub fn png_to_dib(png: &[u8]) -> Result<Vec<u8>> {
    let pixels = image::load_from_memory(png)?.into_rgba8();
    let (width, height) = pixels.dimensions();
    let size = u64::from(width) * u64::from(height) * 4;
    if size > u64::from(u32::MAX) {
        bail!("image is too large for the clipboard");
    }
    let mut dib = Vec::with_capacity(40 + size as usize);
    dib.extend(40u32.to_le_bytes());
    dib.extend((width as i32).to_le_bytes());
    dib.extend((height as i32).to_le_bytes()); // positive: rows run bottom to top
    dib.extend(1u16.to_le_bytes());
    dib.extend(32u16.to_le_bytes());
    dib.extend(0u32.to_le_bytes()); // BI_RGB
    dib.extend((size as u32).to_le_bytes());
    dib.extend([0u8; 16]);
    for row in pixels.rows().rev() {
        for p in row {
            dib.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    Ok(dib)
}

/// One tidy line for the list, whatever was copied.
pub fn preview(kind: Kind, text: &str, width: u32, height: u32) -> String {
    match kind {
        Kind::Image => format!("Image, {width} × {height}"),
        Kind::Files => {
            let mut lines = text.lines();
            let first = lines.next().unwrap_or_default();
            let name = first.rsplit(['\\', '/']).find(|s| !s.is_empty()).unwrap_or(first);
            match lines.count() {
                0 => name.to_string(),
                more => format!("{name} and {more} more"),
            }
        }
        Kind::Text => {
            let mut line = String::new();
            for word in text.split_whitespace() {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
                if line.len() > 300 {
                    break;
                }
            }
            line
        }
    }
}

pub fn age(seconds: i64) -> String {
    match seconds {
        ..60 => "Just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        86400..172800 => "Yesterday".into(),
        _ => format!("{} days ago", seconds / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> RawClip {
        RawClip::Text { text: s.into(), html: None, rtf: None }
    }

    fn sample() -> RgbaImage {
        RgbaImage::from_fn(5, 3, |x, y| image::Rgba([x as u8 * 40, y as u8 * 80, 7, 255]))
    }

    #[test]
    fn blank_and_huge_text_is_skipped() {
        assert!(NewClip::from_raw(text(" \r\n\t")).unwrap().is_none());
        assert!(NewClip::from_raw(text(&"a".repeat(MAX_TEXT_BYTES + 1))).unwrap().is_none());
        assert!(NewClip::from_raw(text("hello")).unwrap().is_some());
    }

    #[test]
    fn image_survives_the_trip_through_the_clipboard() {
        let original = image_clip(sample()).unwrap();
        let Content::Image { png, width, height, .. } = &original.content else { panic!() };
        assert_eq!((*width, *height), (5, 3));

        let from_dib = NewClip::from_raw(RawClip::Dib(png_to_dib(png).unwrap())).unwrap().unwrap();
        let from_png = NewClip::from_raw(RawClip::Png(png.clone())).unwrap().unwrap();
        assert_eq!(from_dib.hash, original.hash);
        assert_eq!(from_png.hash, original.hash);
    }

    #[test]
    fn empty_alpha_means_opaque() {
        let clear = RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 0]));
        let png = encode_png(&DynamicImage::ImageRgba8(clear)).unwrap();
        let clip = NewClip::from_raw(RawClip::Png(png)).unwrap().unwrap();
        let Content::Image { png, .. } = clip.content else { panic!() };
        assert_eq!(image::load_from_memory(&png).unwrap().into_rgba8().get_pixel(0, 0)[3], 255);
    }

    #[test]
    fn broken_images_are_errors_not_panics() {
        assert!(NewClip::from_raw(RawClip::Dib(vec![1, 2, 3])).is_err());
        assert!(NewClip::from_raw(RawClip::Png(vec![0; 50])).is_err());
    }

    #[test]
    fn previews_are_one_line() {
        assert_eq!(preview(Kind::Text, "  a\r\n\tb  c ", 0, 0), "a b c");
        assert_eq!(preview(Kind::Files, "C:\\x\\one.txt", 0, 0), "one.txt");
        assert_eq!(preview(Kind::Files, "C:\\x\\one.txt\nC:\\two\nC:\\three", 0, 0), "one.txt and 2 more");
    }
}
