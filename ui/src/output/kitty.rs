//! Kitty graphics protocol commands: transmit and place an image, place it
//! again, delete it. https://sw.kovidgoyal.net/kitty/graphics-protocol/
//!
//! Every command has `q=2` (the terminal sends no replies, which would land in
//! the input stream) and `C=1` (the cursor does not move). Images are raw RGB
//! (`f=24`), zlib compressed (`o=z`), base64 in chunks of 4096 bytes.

use std::io::Write;

const CHUNK: usize = 4096;

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

fn zlib(data: &[u8]) -> Vec<u8> {
    use flate2::{write::ZlibEncoder, Compression};
    let mut encoder = ZlibEncoder::new(Vec::with_capacity(data.len() / 4), Compression::fast());
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

/// Move the cursor to a cell (0-based).
fn goto(out: &mut Vec<u8>, col: u32, row: u32) {
    let _ = write!(out, "\x1b[{};{}H", row + 1, col + 1);
}

/// Transmit `rgb` (`width` x `height` pixels, RGB or, when it is 4 bytes a
/// pixel, RGBA) as image `id` and show it at
/// cell (`col`, `row`), scaled to `cols` x `rows` cells, above the text
/// (`z=1`). Replaces image `id` and its placement if it exists.
pub fn transmit(out: &mut Vec<u8>, id: u32, rgb: &[u8], width: u32, height: u32, col: u32, row: u32, cols: u32, rows: u32) {
    let data = base64(&zlib(rgb));
    let format = if rgb.len() == (width * height * 4) as usize { 32 } else { 24 };
    goto(out, col, row);
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(CHUNK).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let more = (i + 1 < chunks.len()) as u8;
        if i == 0 {
            let _ = write!(out, "\x1b_Ga=T,f={format},o=z,t=d,i={id},p=1,s={width},v={height},c={cols},r={rows},C=1,z=1,q=2,m={more};");
        } else {
            let _ = write!(out, "\x1b_Gm={more},q=2;");
        }
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
}

/// Show image `id`, already transmitted, at cell (`col`, `row`) over `cols` x
/// `rows` cells: replaces its placement (same placement id), no pixel data.
pub fn place(out: &mut Vec<u8>, id: u32, col: u32, row: u32, cols: u32, rows: u32) {
    goto(out, col, row);
    let _ = write!(out, "\x1b_Ga=p,i={id},p=1,c={cols},r={rows},C=1,z=1,q=2\x1b\\");
}

/// Remove image `id` from the screen and free its data.
pub fn delete(out: &mut Vec<u8>, id: u32) {
    let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn transmit_is_chunked_with_keys_on_the_first_chunk() {
        // Noise does not compress: several chunks.
        let mut seed = 1u32;
        let rgb: Vec<u8> = (0..30000)
            .map(|_| {
                seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                (seed >> 16) as u8
            })
            .collect();
        let mut out = Vec::new();
        transmit(&mut out, 7, &rgb, 100, 100, 4, 2, 10, 5);
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("\x1b[3;5H\x1b_Ga=T,f=24,o=z,t=d,i=7,p=1,s=100,v=100,c=10,r=5,C=1,z=1,q=2,m=1;"));
        assert!(text.contains("\x1b_Gm=1,q=2;"));
        assert!(text.ends_with("\x1b\\"));
        assert_eq!(text.matches("m=0").count(), 1);
        let last = text.rfind("\x1b_G").unwrap();
        assert!(text[last..].starts_with("\x1b_Gm=0,q=2;"));
    }

    #[test]
    fn place_and_delete() {
        let mut out = Vec::new();
        place(&mut out, 3, 0, 0, 2, 1);
        delete(&mut out, 3);
        assert_eq!(String::from_utf8(out).unwrap(), "\x1b[1;1H\x1b_Ga=p,i=3,p=1,c=2,r=1,C=1,z=1,q=2\x1b\\\x1b_Ga=d,d=I,i=3,q=2\x1b\\");
    }
}
