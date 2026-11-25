//! Tiny PNG encoder for save-game screenshots. Thumbnails are nearest-neighbour
//! scaled so a corrupt header cannot ask for a full-screen allocation twice.

use flate2::Compression;
use flate2::write::ZlibEncoder;
use std::io::Write;

const MAX_EDGE: u32 = 160;

pub fn encode_png(width: u32, height: u32, pixels: &[u8], bpp: usize) -> Option<Vec<u8>> {
    if bpp != 3 && bpp != 4 {
        return None;
    }
    let (width, height, pixels) = downscale(width, height, pixels, bpp)?;
    let stride = (width as usize).checked_mul(bpp)?;
    let rows = height as usize;
    let mut raw = Vec::with_capacity(rows.saturating_mul(stride.saturating_add(1)));
    for row in 0..rows {
        let start = row.checked_mul(stride)?;
        let end = start.checked_add(stride)?;
        raw.push(0);
        raw.extend_from_slice(pixels.get(start..end)?);
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&raw).ok()?;
    let compressed = encoder.finish().ok()?;

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, if bpp == 4 { 6 } else { 2 }, 0, 0, 0]);

    let mut out = Vec::with_capacity(8 + 12 + ihdr.len() + 12 + compressed.len() + 12);
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &compressed);
    chunk(&mut out, b"IEND", &[]);
    Some(out)
}

fn downscale(width: u32, height: u32, pixels: &[u8], bpp: usize) -> Option<(u32, u32, Vec<u8>)> {
    if width == 0 || height == 0 {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let need = w.checked_mul(h)?.checked_mul(bpp)?;
    let pixels = pixels.get(..need)?;
    let long = w.max(h);
    if long <= MAX_EDGE as usize {
        return Some((width, height, pixels.to_vec()));
    }
    let nw = ((w as u64) * (MAX_EDGE as u64) / (long as u64)).max(1) as usize;
    let nh = ((h as u64) * (MAX_EDGE as u64) / (long as u64)).max(1) as usize;
    let mut out = Vec::with_capacity(nw.checked_mul(nh)?.checked_mul(bpp)?);
    for y in 0..nh {
        let sy = y * h / nh;
        for x in 0..nw {
            let sx = x * w / nw;
            let index = (sy * w + sx) * bpp;
            out.extend_from_slice(pixels.get(index..index + bpp)?);
        }
    }
    Some((nw as u32, nh as u32, out))
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_bytes = Vec::with_capacity(4 + data.len());
    crc_bytes.extend_from_slice(kind);
    crc_bytes.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_bytes).to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
