//! Exact UTF-16 units of the ordinary Snapshot's first 20,000 JS code units.
//! A scalar occupies <=3 UTF-8 bytes per UTF-16 unit except when the second
//! surrogate falls beyond the cut (one extra byte); three lookahead bytes
//! also cover an incomplete final UTF-8 sequence without changing the prefix.
pub const STOCK_UNITS: usize = 20_000;
pub const STOCK_INPUT: usize = 3 * STOCK_UNITS + 3;

pub fn stock_prefix(input: &[u8], out: &mut [u16]) -> usize {
    let mut written = 0;
    let limit = STOCK_UNITS.min(out.len());
    for chunk in input[..input.len().min(STOCK_INPUT)].utf8_chunks() {
        let replacement = (!chunk.invalid().is_empty()).then_some(0xfffd);
        for unit in chunk.valid().encode_utf16().chain(replacement) {
            if written == limit {
                return written;
            }
            out[written] = unit;
            written += 1;
        }
    }
    written
}

/// Native grant policy is deliberately not the stock lossy prefix view:
/// the caller must have already observed the entire, explicitly granted leaf.
pub fn strict_granted(input: &[u8]) -> Option<&str> {
    if input.len() > 8000 {
        return None;
    }
    let text = std::str::from_utf8(input).ok()?;
    let ordinary=!text.char_indices().any(|(offset,ch)|
        (ch.is_control() && !matches!(ch,'\n'|'\t') && !(ch=='\r' && text.as_bytes().get(offset+1)==Some(&b'\n')))
        || matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'));
    ordinary.then_some(text)
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::*;
    static mut INPUT: [u8; STOCK_INPUT] = [0; STOCK_INPUT];
    static mut OUTPUT: [u16; STOCK_UNITS] = [0; STOCK_UNITS];
    #[unsafe(no_mangle)]
    pub extern "C" fn input_ptr() -> u32 {
        (&raw mut INPUT).cast::<u8>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn output_ptr() -> u32 {
        (&raw mut OUTPUT).cast::<u16>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn manifest_units(size: u32) -> i32 {
        if size as usize > STOCK_INPUT {
            return -1;
        }
        // Fixed disjoint buffers; import-free, single-threaded, synchronous ABI.
        let input =
            unsafe { core::slice::from_raw_parts((&raw const INPUT).cast::<u8>(), size as usize) };
        let output = unsafe {
            core::slice::from_raw_parts_mut((&raw mut OUTPUT).cast::<u16>(), STOCK_UNITS)
        };
        stock_prefix(input, output) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_contracts_do_not_confuse_lossy_text_with_authority() {
        let mut out = [0; 8];
        let data = b"\xef\xbb\xbf\x00\xf0\x9f";
        let n = stock_prefix(data, &mut out);
        assert_eq!(&out[..n], &[0xfeff, 0, 0xfffd]);
        assert_eq!(strict_granted(data), None);
        assert_eq!(strict_granted(b"ordinary\r\n"), Some("ordinary\r\n"));
        assert_eq!(strict_granted(b"bare\r"), None);
        assert_eq!(strict_granted(&vec![b'z'; 8001]), None);
    }
    #[test]
    fn never_extends_a_split_surrogate_or_changes_original_bom() {
        let s = format!("{}😀after", "雪".repeat(STOCK_UNITS - 1));
        let mut result = vec![0; STOCK_UNITS];
        assert_eq!(stock_prefix(s.as_bytes(), &mut result), STOCK_UNITS);
        assert_eq!(result[STOCK_UNITS - 1], 0xd83d);
        assert_eq!(
            result,
            s.encode_utf16().take(STOCK_UNITS).collect::<Vec<_>>()
        );
    }
}
