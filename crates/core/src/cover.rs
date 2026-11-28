//! Cover-art resize / recompress before embedding (#41).
//!
//! Fetched artwork is routinely far larger than a tag needs, and every embedded
//! copy inflates every file in the album. [`resize_cover`] shrinks an oversized
//! image to a maximum dimension and re-encodes it as JPEG at a chosen quality,
//! feeding the same embed path so the result stays previewable and undoable.

use crate::model::CoverArt;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, Rgb, RgbImage};
use std::io::Cursor;

/// Downscale `art` so its longer side is at most `max_px`, re-encoding as JPEG
/// at `quality` (1..=100). Aspect ratio is preserved.
///
/// Left untouched (a clone) when: `max_px` is 0 (the feature is off), the image
/// already fits within `max_px`, or the bytes can't be decoded — a cover we
/// can't read should still embed as-is rather than fail the whole operation.
pub fn resize_cover(art: &CoverArt, max_px: u32, quality: u8) -> CoverArt {
    if max_px == 0 {
        return art.clone();
    }
    // The size from the header alone (#622): a cover that fits is never
    // decoded at all.
    let Ok(reader) = image::ImageReader::new(Cursor::new(&art.data)).with_guessed_format() else {
        return art.clone();
    };
    let is_png = reader.format() == Some(image::ImageFormat::Png);
    let Ok((width, height)) = reader.into_dimensions() else {
        return art.clone();
    };
    if width <= max_px && height <= max_px {
        return art.clone();
    }
    let huge = u64::from(width) * u64::from(height) > ROW_SHRINK_PIXELS;
    let shrunk = (is_png && huge)
        .then(|| shrink_png_rows(&art.data, width, height, max_px.saturating_mul(2)))
        .flatten();
    let image = match shrunk {
        Some(image) => DynamicImage::ImageRgb8(image),
        None => match image::load_from_memory(&art.data) {
            Ok(image) => image,
            Err(_) => return art.clone(),
        },
    };

    // `resize` preserves aspect ratio within the max×max box; Lanczos3 is the
    // quality choice for downscaling photographic art.
    let resized = image.resize(max_px, max_px, FilterType::Lanczos3);

    // Covers are opaque; encode RGB JPEG (drops any alpha channel) — far smaller
    // than PNG for artwork and universally embeddable.
    let rgb = resized.to_rgb8();
    let mut data = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut data, quality.clamp(1, 100));
    if rgb.write_with_encoder(encoder).is_err() {
        return art.clone();
    }
    CoverArt {
        mime: "image/jpeg".to_string(),
        data,
        // Only the bytes change; what the image depicts does not (#56).
        kind: art.kind,
        description: art.description.clone(),
    }
}

/// Whether `art`, as [`resize_cover`] returned it, is still over `max_px`.
///
/// That happens when the image is too large for the decoder to hold (a JPEG of
/// 16000×16000, an interlaced PNG past its limit), which embeds at full size
/// and so has to be said in the preview (#706). An image whose size cannot be
/// read at all is not claimed to be over anything.
pub fn is_over_max(art: &CoverArt, max_px: u32) -> bool {
    max_px != 0
        && image::ImageReader::new(Cursor::new(&art.data))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
            .is_some_and(|(width, height)| width > max_px || height > max_px)
}

/// Why [`rotate_cover`] refused an image (#893).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RotateError {
    /// The bytes are not an image the decoder reads (a format the build has no
    /// codec for, or a damaged file).
    #[error("the image cannot be read")]
    Unreadable,
    /// Past [`ROTATE_MAX_PIXELS`]: decoding it whole would cost more memory
    /// than a cover is worth.
    #[error("the image is too large to rotate")]
    TooLarge,
}

/// The largest image [`rotate_cover`] decodes: 64 megapixels, 256 MB as RGBA.
/// A cover past it is far larger than any tag needs; shrinking it first (the
/// cover size setting) brings it under.
const ROTATE_MAX_PIXELS: u64 = 64_000_000;

/// `art` turned by `quarter_turns` quarter turns clockwise (negative turns go
/// counter-clockwise), for a scan or a photo that came in on its side (#893).
///
/// A PNG stays a PNG, so a lossless image stays lossless; anything else is
/// re-encoded as JPEG at `quality`, which is what a JPEG cover already is and
/// what [`resize_cover`] makes of every other format. What the image depicts
/// and its description are kept. A whole number of turns is the image as it
/// was, returned untouched rather than re-encoded.
pub fn rotate_cover(
    art: &CoverArt,
    quarter_turns: i32,
    quality: u8,
) -> Result<CoverArt, RotateError> {
    let turns = quarter_turns.rem_euclid(4);
    if turns == 0 {
        return Ok(art.clone());
    }
    let reader = image::ImageReader::new(Cursor::new(&art.data))
        .with_guessed_format()
        .map_err(|_| RotateError::Unreadable)?;
    let format = reader.format().ok_or(RotateError::Unreadable)?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| RotateError::Unreadable)?;
    if u64::from(width) * u64::from(height) > ROTATE_MAX_PIXELS {
        return Err(RotateError::TooLarge);
    }
    let image = image::load_from_memory_with_format(&art.data, format)
        .map_err(|_| RotateError::Unreadable)?;
    let turned = match turns {
        1 => image.rotate90(),
        2 => image.rotate180(),
        _ => image.rotate270(),
    };
    let mut data = Vec::new();
    let mime = if format == image::ImageFormat::Png {
        turned
            .write_to(&mut Cursor::new(&mut data), image::ImageFormat::Png)
            .map_err(|_| RotateError::Unreadable)?;
        "image/png"
    } else {
        let encoder = JpegEncoder::new_with_quality(&mut data, quality.clamp(1, 100));
        turned
            .to_rgb8()
            .write_with_encoder(encoder)
            .map_err(|_| RotateError::Unreadable)?;
        "image/jpeg"
    };
    Ok(CoverArt {
        mime: mime.to_string(),
        data,
        kind: art.kind,
        description: art.description.clone(),
    })
}

/// The size past which a PNG cover is shrunk by [`shrink_png_rows`] before the
/// final pass instead of being decoded whole: 16 megapixels, 64 MB as RGBA.
/// Covers below it, which is nearly all of them, come out exactly as before.
const ROW_SHRINK_PIXELS: u64 = 16_000_000;

/// Shrink a PNG of `width`×`height` so its longer side is at most `box_px`,
/// reading it a row at a time and averaging each output pixel over the input
/// pixels it covers (#622).
///
/// A PNG decoded whole costs its full size in memory however small the file:
/// an 11500 px square of a few hundred kilobytes took 600 MB to resize. Read
/// this way, it costs one input row and one output image. The result is left
/// at twice the target so the final Lanczos pass still decides the detail.
///
/// `None` for what this does not handle (an interlaced PNG, whose rows arrive
/// in passes, or a stream it cannot read), so the caller decodes it whole.
fn shrink_png_rows(data: &[u8], width: u32, height: u32, box_px: u32) -> Option<RgbImage> {
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    if reader.info().interlaced {
        return None;
    }
    let channels = match reader.output_color_type().0 {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return None,
    };
    let scale = f64::from(box_px) / f64::from(width.max(height));
    let out_w = ((f64::from(width) * scale).round() as u32).clamp(1, width);
    let out_h = ((f64::from(height) * scale).round() as u32).clamp(1, height);
    let mut out = RgbImage::new(out_w, out_h);
    let mut sums = vec![0u64; out_w as usize * 3];
    let mut counts = vec![0u64; out_w as usize];
    let flush = |out: &mut RgbImage, row: u32, sums: &mut [u64], counts: &mut [u64]| {
        for x in 0..out_w as usize {
            let count = counts[x].max(1);
            let pixel = std::array::from_fn(|c| (sums[x * 3 + c] / count) as u8);
            out.put_pixel(x as u32, row, Rgb(pixel));
        }
        sums.fill(0);
        counts.fill(0);
    };
    let mut current = 0u32;
    for y in 0..height {
        let row = reader.next_row().ok()??;
        let target = (u64::from(y) * u64::from(out_h) / u64::from(height)) as u32;
        if target != current {
            flush(&mut out, current, &mut sums, &mut counts);
            current = target;
        }
        for (x, pixel) in row.data().chunks_exact(channels).enumerate() {
            let column = (x as u64 * u64::from(out_w) / u64::from(width)) as usize;
            // Gray is spread over the three channels; alpha is dropped, as
            // the JPEG it becomes has none.
            let rgb = if channels < 3 {
                [pixel[0]; 3]
            } else {
                [pixel[0], pixel[1], pixel[2]]
            };
            for (c, value) in rgb.into_iter().enumerate() {
                sums[column * 3 + c] += u64::from(value);
            }
            counts[column] += 1;
        }
    }
    flush(&mut out, current, &mut sums, &mut counts);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    /// A solid-colour PNG of the given size, as bytes.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let buf = ImageBuffer::from_fn(width, height, |_, _| Rgb([120u8, 40, 200]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(buf)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn dimensions(data: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(data).unwrap();
        (img.width(), img.height())
    }

    #[test]
    fn downscales_oversized_art_and_reencodes_jpeg() {
        let art = CoverArt {
            mime: "image/png".into(),
            data: png(2000, 1000),
            ..CoverArt::default()
        };
        let out = resize_cover(&art, 500, 85);
        assert_eq!(out.mime, "image/jpeg");
        // Longer side clamped to 500, aspect ratio (2:1) preserved.
        assert_eq!(dimensions(&out.data), (500, 250));
        // A JPEG of a solid colour is far smaller than the source PNG.
        assert!(out.data.len() < art.data.len());
    }

    #[test]
    fn leaves_small_or_disabled_or_undecodable_art_untouched() {
        let small = CoverArt {
            mime: "image/png".into(),
            data: png(300, 300),
            ..CoverArt::default()
        };
        // Already within bounds -> unchanged.
        assert_eq!(resize_cover(&small, 500, 85), small);
        // Disabled (max_px == 0) -> unchanged even when oversized.
        let big = CoverArt {
            mime: "image/png".into(),
            data: png(2000, 2000),
            ..CoverArt::default()
        };
        assert_eq!(resize_cover(&big, 0, 85), big);
        // Undecodable bytes -> unchanged, never an error.
        let junk = CoverArt {
            mime: "image/jpeg".into(),
            data: vec![1, 2, 3, 4],
            ..CoverArt::default()
        };
        assert_eq!(resize_cover(&junk, 500, 85), junk);
        assert!(!is_over_max(&junk, 500));
        assert!(!is_over_max(&small, 500));
        assert!(!is_over_max(&big, 0));
        assert!(is_over_max(&big, 500));
    }

    /// #706: an image the decoder cannot hold is embedded as it is, and
    /// [`is_over_max`] is what tells the preview so. Only the header is real,
    /// which is all this path reads before giving up.
    #[test]
    fn a_cover_too_large_to_decode_stays_over_the_limit() {
        let mut data = Vec::new();
        let mut encoder = ::png::Encoder::new(&mut data, 30_000, 30_000);
        encoder.set_color(::png::ColorType::Rgb);
        encoder.set_depth(::png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_chunk(::png::chunk::IDAT, &[]).unwrap();
        drop(writer);
        let art = CoverArt {
            mime: "image/png".into(),
            data,
            ..CoverArt::default()
        };
        let out = resize_cover(&art, 500, 85);
        assert_eq!(out, art);
        assert!(is_over_max(&out, 500));
        assert!(!is_over_max(&out, 30_000));
    }

    /// #622: the row-by-row shrink averages each output pixel over the input
    /// it covers, keeps the aspect ratio, spreads gray over the three channels
    /// and drops alpha.
    #[test]
    fn a_png_shrinks_row_by_row() {
        // Left half red, right half blue, 400×200 down to a 100 px box.
        let halves = ImageBuffer::from_fn(400, 200, |x, _| {
            if x < 200 {
                Rgb([255u8, 0, 0])
            } else {
                Rgb([0, 0, 255])
            }
        });
        let encode = |image: image::DynamicImage| {
            let mut out = Vec::new();
            image
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            out
        };
        let shrunk = shrink_png_rows(
            &encode(image::DynamicImage::ImageRgb8(halves)),
            400,
            200,
            100,
        )
        .unwrap();
        assert_eq!(shrunk.dimensions(), (100, 50));
        assert_eq!(shrunk.get_pixel(10, 25), &Rgb([255, 0, 0]));
        assert_eq!(shrunk.get_pixel(90, 25), &Rgb([0, 0, 255]));

        // Alternating black and white rows average to mid-gray.
        let stripes = ImageBuffer::from_fn(64, 64, |_, y| {
            image::Luma([if y % 2 == 0 { 0u8 } else { 254 }])
        });
        let shrunk = shrink_png_rows(
            &encode(image::DynamicImage::ImageLuma8(stripes)),
            64,
            64,
            32,
        )
        .unwrap();
        assert_eq!(shrunk.get_pixel(5, 5), &Rgb([127, 127, 127]));

        let translucent = ImageBuffer::from_pixel(50, 50, image::Rgba([10u8, 20, 30, 0]));
        let shrunk = shrink_png_rows(
            &encode(image::DynamicImage::ImageRgba8(translucent)),
            50,
            50,
            10,
        )
        .unwrap();
        assert_eq!(shrunk.get_pixel(3, 3), &Rgb([10, 20, 30]));
    }

    /// #622: a PNG past the pixel threshold takes the row-by-row path and comes
    /// out the size and colour the whole decode gave.
    #[test]
    fn a_huge_png_cover_is_resized() {
        let art = CoverArt {
            mime: "image/png".into(),
            data: png(4100, 4000),
            ..CoverArt::default()
        };
        let out = resize_cover(&art, 500, 95);
        assert_eq!(out.mime, "image/jpeg");
        assert_eq!(dimensions(&out.data), (500, 488));
        let pixel = image::load_from_memory(&out.data).unwrap().to_rgb8();
        let Rgb([r, g, b]) = *pixel.get_pixel(250, 244);
        assert!(r.abs_diff(120) <= 3 && g.abs_diff(40) <= 3 && b.abs_diff(200) <= 3);
    }

    /// A 3x2 PNG whose top-left pixel is red and every other pixel blue, so
    /// where the red pixel lands says which way the image turned.
    fn marked_png() -> Vec<u8> {
        let buf = ImageBuffer::from_fn(3, 2, |x, y| {
            if (x, y) == (0, 0) {
                Rgb([255u8, 0, 0])
            } else {
                Rgb([0u8, 0, 255])
            }
        });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(buf)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn red_corner(data: &[u8]) -> (u32, u32, (u32, u32)) {
        let img = image::load_from_memory(data).unwrap().to_rgb8();
        let red = img
            .enumerate_pixels()
            .find(|(_, _, p)| p.0[0] > 200)
            .map(|(x, y, _)| (x, y))
            .unwrap();
        (img.width(), img.height(), red)
    }

    #[test]
    fn a_quarter_turn_moves_the_top_left_corner_where_it_should() {
        let art = CoverArt {
            mime: "image/png".into(),
            data: marked_png(),
            kind: crate::model::CoverKind::Back,
            description: "booklet".into(),
        };
        let right = rotate_cover(&art, 1, 85).unwrap();
        assert_eq!(red_corner(&right.data), (2, 3, (1, 0)));
        let half = rotate_cover(&art, 2, 85).unwrap();
        assert_eq!(red_corner(&half.data), (3, 2, (2, 1)));
        let left = rotate_cover(&art, -1, 85).unwrap();
        assert_eq!(red_corner(&left.data), (2, 3, (0, 2)));
        assert_eq!(rotate_cover(&art, 3, 85).unwrap(), left);
        // A PNG stays lossless, and what the image depicts is kept.
        assert_eq!(right.mime, "image/png");
        assert_eq!(right.kind, crate::model::CoverKind::Back);
        assert_eq!(right.description, "booklet");
    }

    #[test]
    fn a_whole_turn_leaves_the_bytes_alone() {
        let art = CoverArt {
            mime: "image/png".into(),
            data: marked_png(),
            ..CoverArt::default()
        };
        assert_eq!(rotate_cover(&art, 4, 85).unwrap(), art);
        assert_eq!(rotate_cover(&art, -4, 85).unwrap(), art);
        assert_eq!(rotate_cover(&art, 0, 85).unwrap(), art);
    }

    #[test]
    fn a_jpeg_turns_into_a_jpeg_of_the_swapped_size() {
        let source = resize_cover(
            &CoverArt {
                mime: "image/png".into(),
                data: png(400, 200),
                ..CoverArt::default()
            },
            300,
            90,
        );
        assert_eq!(source.mime, "image/jpeg");
        let turned = rotate_cover(&source, 1, 90).unwrap();
        assert_eq!(turned.mime, "image/jpeg");
        assert_eq!(dimensions(&turned.data), (150, 300));
    }

    #[test]
    fn what_cannot_be_decoded_is_refused() {
        let art = CoverArt {
            mime: "image/jpeg".into(),
            data: b"not an image at all".to_vec(),
            ..CoverArt::default()
        };
        assert_eq!(rotate_cover(&art, 1, 85), Err(RotateError::Unreadable));
    }

    #[test]
    fn an_image_too_large_to_decode_is_refused_from_its_header() {
        // A PNG that states 9000x9000 (81 megapixels) in its header and has no
        // pixels: the size is all the check reads, so nothing is decoded.
        fn crc(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &byte in bytes {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        let mut chunk = b"IHDR".to_vec();
        chunk.extend_from_slice(&9000u32.to_be_bytes());
        chunk.extend_from_slice(&9000u32.to_be_bytes());
        chunk.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        data.extend_from_slice(&13u32.to_be_bytes());
        data.extend_from_slice(&chunk);
        data.extend_from_slice(&crc(&chunk).to_be_bytes());
        // The decoder reads the header up to where the pixels start.
        for name in [&b"IDAT"[..], &b"IEND"[..]] {
            data.extend_from_slice(&0u32.to_be_bytes());
            data.extend_from_slice(name);
            data.extend_from_slice(&crc(name).to_be_bytes());
        }
        let art = CoverArt {
            mime: "image/png".into(),
            data,
            ..CoverArt::default()
        };
        assert_eq!(rotate_cover(&art, 1, 85), Err(RotateError::TooLarge));
    }
}
