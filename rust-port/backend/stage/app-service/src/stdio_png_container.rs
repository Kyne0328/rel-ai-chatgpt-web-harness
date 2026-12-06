//! Check a deliberately narrow PNG container without decoding, inflating,
//! interpreting pixels, or handing data to a media parser. In particular this
//! is not a guarantee the compressed pixel stream is decodable.
const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_EDGE: u32 = 2_048;
const MAX_PIXELS: u32 = 2_097_152;
const MAX_IDAT_CHUNKS: u8 = 32;

fn u32be(data: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(data.try_into().ok()?))
}

// PNG's IEEE CRC-32, over the type and data. Fixed bounded input, no new
// dependency or table/state, and no interpretation of the compressed payload.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

fn chunk(buf: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let size = usize::try_from(u32be(buf.get(..4)?)?).ok()?;
    let payload_end = 8usize.checked_add(size)?;
    let frame_end = payload_end.checked_add(4)?;
    let frame = buf.get(..frame_end)?;
    let stored_crc = u32be(&frame[payload_end..])?;
    if crc32(&frame[4..payload_end]) != stored_crc {
        return None;
    }
    Some((&frame[4..8], &frame[8..payload_end], &buf[frame_end..]))
}

pub(super) fn checked(bytes: &[u8]) -> bool {
    fn shape(mut rest: &[u8]) -> Option<()> {
        let (b"IHDR", header, next) = chunk(rest)? else {
            return None;
        };
        if header.len() != 13 || !matches!(header[8..], [8, 2 | 6, 0, 0, 0]) {
            // Only RGB or RGBA, 8-bit, standard compression and filtering,
            // non-interlaced. Reject palette, animation, and all ancillary chunks.
            return None;
        }
        let width = u32be(&header[..4])?;
        let height = u32be(&header[4..8])?;
        if !(1..=MAX_EDGE).contains(&width)
            || !(1..=MAX_EDGE).contains(&height)
            || width.checked_mul(height)? > MAX_PIXELS
        {
            return None;
        }
        rest = next;
        let mut count = 0;
        let mut compressed_size = 0usize;
        let mut zlib_header = [0u8; 2];
        loop {
            let (kind, payload, next) = chunk(rest)?;
            match kind {
                b"IDAT" if !payload.is_empty() && count < MAX_IDAT_CHUNKS => {
                    // Zlib's first two bytes can straddle a contiguous IDAT boundary.
                    if compressed_size < zlib_header.len() {
                        let copied = payload.len().min(zlib_header.len() - compressed_size);
                        zlib_header[compressed_size..compressed_size + copied]
                            .copy_from_slice(&payload[..copied]);
                    }
                    count += 1;
                    compressed_size = compressed_size.checked_add(payload.len())?;
                    rest = next;
                }
                b"IEND" if payload.is_empty() && next.is_empty() && compressed_size >= 8 => {
                    let [cmf, flg] = zlib_header;
                    return (cmf & 0x0f == 8
                        && cmf >> 4 <= 7
                        && flg & 0x20 == 0
                        && u16::from_be_bytes(zlib_header) % 31 == 0)
                        .then_some(());
                }
                _ => return None,
            }
        }
    }
    bytes.strip_prefix(SIGNATURE).and_then(shape).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk_of(kind: &[u8; 4], contents: &[u8]) -> Vec<u8> {
        let mut out = (contents.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(contents);
        out.extend_from_slice(&crc32(&out[4..]).to_be_bytes());
        out
    }

    fn header(width: u32, height: u32, format: [u8; 5]) -> Vec<u8> {
        let mut h = width.to_be_bytes().to_vec();
        h.extend_from_slice(&height.to_be_bytes());
        h.extend_from_slice(&format);
        chunk_of(b"IHDR", &h)
    }

    #[test]
    fn container_is_bounded_and_has_no_ancillary_metadata_or_trailer() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        assert_eq!(crc32(b"IEND"), 0xae426082);
        // Real 1x1 RGBA row [filter 0, r 31, g 190, b 43, a 255], zlib
        // stored block. Decoding is not performed by this module.
        let stream = [
            0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, 0x00, 0x1f, 0xbe, 0x2b, 0xff, 0x04, 0x10,
            0x02, 0x08,
        ];
        let h = header(1, 1, [8, 6, 0, 0, 0]);
        let data = chunk_of(b"IDAT", &stream);
        let end = chunk_of(b"IEND", &[]);
        let make = |cols: &[&[u8]]| {
            let mut bytes = SIGNATURE.to_vec();
            for col in cols {
                bytes.extend_from_slice(col);
            }
            bytes
        };
        let valid = make(&[&h, &data, &end]);
        assert!(checked(&valid));
        let split_a = chunk_of(b"IDAT", &stream[..1]);
        let split_b = chunk_of(b"IDAT", &stream[1..]);
        assert!(checked(&make(&[&h, &split_a, &split_b, &end])));
        let corrupt = {
            let mut x = data.clone();
            x[8] ^= 1;
            x
        };
        let metadata = chunk_of(b"tEXt", b"Caption\0disposable");
        let invalid_zlib = chunk_of(b"IDAT", &[0, 0, 0, 0, 0, 0, 0, 0]);
        for bytes in [
            make(&[&h, &data, &end, b"trailer"]),
            make(&[&h, &metadata, &data, &end]),
            make(&[&h, &data, &metadata, &end]),
            make(&[&h, &corrupt, &end]),
            make(&[&h, &end]),
            make(&[&data, &h, &end]),
            make(&[&h, &invalid_zlib, &end]),
            make(&[&header(0, 1, [8, 6, 0, 0, 0]), &data, &end]),
            make(&[&header(2_048, 2_048, [8, 6, 0, 0, 0]), &data, &end]),
            make(&[&header(1, 1, [8, 6, 0, 0, 1]), &data, &end]),
        ] {
            assert!(!checked(&bytes));
        }
        for stop in 0..valid.len() {
            assert!(!checked(&valid[..stop]));
        }
        let mut excessive = vec![h.as_slice()];
        excessive.extend(std::iter::repeat_n(data.as_slice(), 33));
        excessive.push(end.as_slice());
        assert!(!checked(&make(&excessive)));
    }
}
