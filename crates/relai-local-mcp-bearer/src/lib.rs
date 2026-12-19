//! One standalone installed local MCP bearer admission. The existing HTTP
//! parser and launch resolver supply normalized UTF-8; no credential source,
//! request metadata, tool scope or alternate principal exists inside this ABI.

#[cfg(any(target_arch = "wasm32", test))]
mod owner {
    use subtle::ConstantTimeEq;

    pub(super) const CHUNK: usize = 4096;
    pub(super) const SCHEME: &[u8; 7] = b"Bearer ";
    pub(super) const DENIED: u32 = 0;
    pub(super) const LOCAL_ADMIN: u32 = 1;
    pub(super) const MORE: u32 = 2;
    pub(super) const FAULT: u32 = 3;

    pub(super) struct Verifier {
        remaining: u32,
        first: bool,
        matched: u8,
    }

    impl Verifier {
        pub(super) const fn empty() -> Self {
            Self {
                remaining: 0,
                first: true,
                matched: 1,
            }
        }

        pub(super) fn begin(&mut self, token_len: u32, offered_len: u32) -> u32 {
            if self.remaining != 0 {
                *self = Self::empty();
                return FAULT;
            }
            // A trimmed empty token cannot match a trimmed header containing
            // the required scheme plus its trailing space.
            if token_len == 0 || token_len.checked_add(SCHEME.len() as u32) != Some(offered_len) {
                return DENIED;
            }
            self.remaining = token_len;
            MORE
        }

        pub(super) fn feed(&mut self, token: &[u8], offered: &[u8]) -> u32 {
            let count = (self.remaining as usize).min(CHUNK);
            let prefix = if self.first { SCHEME.len() } else { 0 };
            if count == 0 || token.len() != count || offered.len() != count + prefix {
                *self = Self::empty();
                return FAULT;
            }
            if self.first {
                self.matched &= SCHEME.ct_eq(&offered[..prefix]).unwrap_u8();
                self.first = false;
            }
            self.matched &= token.ct_eq(&offered[prefix..]).unwrap_u8();
            self.remaining -= count as u32;
            if self.remaining != 0 {
                return MORE;
            }
            let result = if self.matched == 1 {
                LOCAL_ADMIN
            } else {
                DENIED
            };
            *self = Self::empty();
            result
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::owner::{CHUNK, FAULT, SCHEME, Verifier};

    // This import-free instance executes one synchronous host call at a time.
    // Fixed, nonoverlapping scratch ranges are wiped by the host on every exit.
    static mut TOKEN: [u8; CHUNK] = [0; CHUNK];
    static mut OFFER: [u8; CHUNK + SCHEME.len()] = [0; CHUNK + SCHEME.len()];
    static mut STATE: Verifier = Verifier::empty();

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn token_ptr() -> *mut u8 {
        (&raw mut TOKEN).cast()
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn offer_ptr() -> *mut u8 {
        (&raw mut OFFER).cast()
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn begin(token_len: u32, offered_len: u32) -> u32 {
        // No imports or shared memory; no host callbacks can reenter this borrow.
        unsafe { (&mut *(&raw mut STATE)).begin(token_len, offered_len) }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn feed(token_len: usize, offered_len: usize) -> u32 {
        if token_len > CHUNK || offered_len > CHUNK + SCHEME.len() {
            return FAULT;
        }
        // Offsets are fixed ABI exports, not inputs. Slices are disjoint and
        // lengths have been checked before observing either scratch buffer.
        unsafe {
            (&mut *(&raw mut STATE)).feed(
                core::slice::from_raw_parts(token_ptr(), token_len),
                core::slice::from_raw_parts(offer_ptr(), offered_len),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::owner::*;

    fn admit(token: &[u8], header: &[u8]) -> u32 {
        let mut owner = Verifier::empty();
        let result = owner.begin(token.len() as u32, header.len() as u32);
        if result != MORE {
            return result;
        }
        let mut result = MORE;
        for (index, chunk) in token.chunks(CHUNK).enumerate() {
            let pos = index * CHUNK;
            let start = if pos == 0 { 0 } else { pos + SCHEME.len() };
            result = owner.feed(chunk, &header[start..pos + chunk.len() + SCHEME.len()]);
        }
        result
    }

    #[test]
    fn exact_scheme_and_complete_input() {
        assert_eq!(admit(b"one", b"Bearer one"), LOCAL_ADMIN);
        assert_eq!(admit(b"one", b"bearer one"), DENIED);
        assert_eq!(admit(b"one", b"Bearer two"), DENIED);
        assert_eq!(admit(b"one", b"Bearer  one"), DENIED);
        assert_eq!(admit(b"", b"Bearer "), DENIED);
        let mut token = vec![b'a'; CHUNK * 3 + 5];
        let header = [SCHEME.as_slice(), &token].concat();
        assert_eq!(admit(&token, &header), LOCAL_ADMIN);
        token[CHUNK + 1] = b'b';
        assert_eq!(admit(&token, &header), DENIED);
    }

    #[test]
    fn rejects_impossible_chunk_transitions() {
        let mut owner = Verifier::empty();
        assert_eq!(owner.feed(b"a", b"Bearer a"), FAULT);
        assert_eq!(owner.begin(4, 11), MORE);
        assert_eq!(owner.begin(1, 8), FAULT);
        assert_eq!(owner.begin(4, 11), MORE);
        assert_eq!(owner.feed(b"ab", b"Bearer ab"), FAULT);
        assert_eq!(owner.begin(0, 7), DENIED);
        assert_eq!(owner.begin(u32::MAX, 0), DENIED);
        assert_eq!(owner.begin(1, 8), MORE);
        assert_eq!(owner.feed(b"a", b"Bearer a"), LOCAL_ADMIN);
    }
}
