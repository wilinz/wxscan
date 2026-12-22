//! Camera frames to the two pictures wanted: RGBA for the preview, grey for the scanner.

use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::source::{Frame, Layout};

/// An upright RGBA picture.
#[derive(Default)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

pub fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut decoder = JpegDecoder::new(ZCursor::new(data));
    decoder.decode_headers().ok()?;
    let (w, h) = decoder.dimensions()?;
    Some((w as u32, h as u32))
}

fn yuv(y: u8, u: u8, v: u8) -> [u8; 4] {
    // BT.601 studio range, what UVC cameras send.
    let c = 298 * (i32::from(y) - 16) + 128;
    let (d, e) = (i32::from(u) - 128, i32::from(v) - 128);
    let clip = |x: i32| (x >> 8).clamp(0, 255) as u8;
    [
        clip(c + 409 * e),
        clip(c - 100 * d - 208 * e),
        clip(c + 516 * d),
        255,
    ]
}

/// Convert `frame` into `out`; `false` for a short or undecodable frame, which is dropped.
pub fn to_rgba(frame: &Frame, out: &mut Rgba) -> bool {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let src = &frame.data;
    if w == 0 || h == 0 {
        return false;
    }
    out.width = frame.width;
    out.height = frame.height;
    out.data.resize(w * h * 4, 255);
    match frame.layout {
        Layout::Mjpeg => {
            let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
            let mut decoder = JpegDecoder::new_with_options(ZCursor::new(src.as_slice()), options);
            let Ok(pixels) = decoder.decode() else {
                return false;
            };
            if pixels.len() != out.data.len() {
                return false;
            }
            out.data = pixels;
        }
        Layout::Yuyv => {
            if src.len() < w * h * 2 {
                return false;
            }
            for (px, two) in out.data.chunks_exact_mut(8).zip(src.chunks_exact(4)) {
                px[..4].copy_from_slice(&yuv(two[0], two[1], two[3]));
                px[4..].copy_from_slice(&yuv(two[2], two[1], two[3]));
            }
        }
        Layout::Nv12 => {
            if src.len() < w * h * 3 / 2 {
                return false;
            }
            let (luma, chroma) = src.split_at(w * h);
            for row in 0..h {
                for col in 0..w {
                    let c = (row / 2) * w + (col & !1);
                    let px = yuv(luma[row * w + col], chroma[c], chroma[c + 1]);
                    out.data[(row * w + col) * 4..][..4].copy_from_slice(&px);
                }
            }
        }
        Layout::Rgb24 | Layout::Bgr24 | Layout::Bgr24BottomUp => {
            if src.len() < w * h * 3 {
                return false;
            }
            let swap = frame.layout != Layout::Rgb24;
            for row in 0..h {
                let from = if frame.layout == Layout::Bgr24BottomUp {
                    h - 1 - row
                } else {
                    row
                };
                let line = &src[from * w * 3..][..w * 3];
                for (px, p) in out.data[row * w * 4..][..w * 4]
                    .chunks_exact_mut(4)
                    .zip(line.chunks_exact(3))
                {
                    let (r, b) = if swap { (p[2], p[0]) } else { (p[0], p[2]) };
                    px.copy_from_slice(&[r, p[1], b, 255]);
                }
            }
        }
    }
    true
}

/// The picture as a JPEG; `None` when there is none or it cannot be encoded.
pub fn to_jpeg(picture: &Rgba) -> Option<Vec<u8>> {
    let (w, h) = (
        u16::try_from(picture.width).ok()?,
        u16::try_from(picture.height).ok()?,
    );
    if picture.data.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 90)
        .encode(&picture.data, w, h, jpeg_encoder::ColorType::Rgba)
        .ok()?;
    Some(out)
}

/// The luma of an RGBA picture, one byte a pixel.
pub fn to_grey(picture: &Rgba, out: &mut Vec<u8>) {
    out.clear();
    out.extend(picture.data.chunks_exact(4).map(|p| {
        ((u32::from(p[0]) * 77 + u32::from(p[1]) * 150 + u32::from(p[2]) * 29) >> 8) as u8
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(layout: Layout, width: u32, height: u32, data: Vec<u8>) -> Frame {
        Frame {
            layout,
            width,
            height,
            data,
        }
    }

    #[test]
    fn packed_and_planar_white_and_black() {
        let mut out = Rgba::default();
        assert!(to_rgba(
            &frame(Layout::Yuyv, 2, 1, vec![235, 128, 16, 128]),
            &mut out
        ));
        assert_eq!(out.data, [255, 255, 255, 255, 0, 0, 0, 255]);
        assert!(to_rgba(
            &frame(Layout::Nv12, 2, 2, vec![235, 235, 16, 16, 128, 128]),
            &mut out
        ));
        assert_eq!(&out.data[..4], &[255, 255, 255, 255]);
        assert_eq!(&out.data[8..12], &[0, 0, 0, 255]);
    }

    #[test]
    fn bgr_rows_may_be_bottom_up() {
        let mut out = Rgba::default();
        // Two rows of one pixel: blue then red.
        let data = vec![255, 0, 0, 0, 0, 255];
        assert!(to_rgba(&frame(Layout::Bgr24, 1, 2, data.clone()), &mut out));
        assert_eq!(out.data, [0, 0, 255, 255, 255, 0, 0, 255]);
        assert!(to_rgba(&frame(Layout::Bgr24BottomUp, 1, 2, data), &mut out));
        assert_eq!(out.data, [255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn a_picture_round_trips_through_jpeg() {
        let picture = Rgba {
            width: 8,
            height: 8,
            data: vec![255; 8 * 8 * 4],
        };
        let jpeg = to_jpeg(&picture).unwrap();
        assert_eq!(jpeg_size(&jpeg), Some((8, 8)));
        assert!(to_jpeg(&Rgba::default()).is_none());
    }

    #[test]
    fn short_frames_are_dropped() {
        let mut out = Rgba::default();
        assert!(!to_rgba(&frame(Layout::Yuyv, 4, 4, vec![0; 3]), &mut out));
        assert!(!to_rgba(&frame(Layout::Mjpeg, 4, 4, vec![0; 3]), &mut out));
    }
}
