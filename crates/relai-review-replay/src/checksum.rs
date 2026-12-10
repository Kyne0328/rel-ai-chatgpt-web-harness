//! Checksum of exactly the issuer's JSON bytes, not checkpoint authority.
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

#[derive(Default)]
pub struct ReplayChecksum(Sha256);

impl ReplayChecksum {
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn matches(self, expected_hex: &[u8]) -> bool {
        const HEX: &[u8] = b"0123456789abcdef";
        let actual = self.0.finalize();
        let mut hex = [0; 64];
        for (byte, chars) in actual.into_iter().zip(hex.chunks_exact_mut(2)) {
            chars[0] = HEX[(byte >> 4) as usize];
            chars[1] = HEX[(byte & 15) as usize];
        }
        bool::from(hex.ct_eq(expected_hex))
    }
}
