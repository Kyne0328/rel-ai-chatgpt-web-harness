//! Canonical byte-cursor execution. The host holds the authorized spill,
//! services one positional read, and revalidates its identity. This type
//! cannot find or authorize a spill, file, task, principal or workspace.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::borrow::Cow;

pub const MAX_CHUNK: usize = 64 * 1024;
pub const CHANGED: &str = "Output spill changed during this read; retry the read cursor.";
pub const HINT: &str = "Continue relai_read with the same outputRef and byteOffset set to nextOffset. Decode base64 when invalidUtf8 is true for exact byte reconstruction.";
const SAFE: u64 = (1u64 << 53) - 1;

#[derive(Clone, Copy)]
pub struct Plan {
    bytes: u64,
    at: u64,
    count: usize,
}
impl Plan {
    pub fn new(bytes: u64, requested: u64, budget: usize) -> Option<Self> {
        if bytes > SAFE || requested > SAFE || !(1000..=10 * 1024 * 1024).contains(&budget) {
            return None;
        }
        let at = requested.min(bytes);
        let count = (bytes - at).min(budget.min(MAX_CHUNK) as u64) as usize;
        Some(Self { bytes, at, count })
    }
    pub fn offset(self) -> u64 {
        self.at
    }
    pub fn length(self) -> usize {
        self.count
    }
    /// Accept a positive short OS read (advance by its actual length), but
    /// never interpret premature zero progress as EOF. Opaque labels may be
    /// rebound by the host instead of sending principals/aliases to WASM.
    pub fn finish(
        self,
        data: &[u8],
        workspace: Option<&str>,
        reference: Option<&str>,
    ) -> Result<Value, &'static str> {
        if data.len() > self.count || (data.is_empty() && self.count > 0) {
            return Err(CHANGED);
        }
        let next = self.at + data.len() as u64;
        let truncated = next < self.bytes;
        let content = String::from_utf8_lossy(data);
        let invalid = matches!(content, Cow::Owned(_));
        let mut item = json!({"type":"output","outputRef":reference,"bytes":self.bytes,"byteOffset":self.at,
            "nextOffset":next,"returnedBytes":data.len(),"truncated":truncated,"encoding":"utf8","content":content});
        if invalid {
            item["invalidUtf8"] = json!(true);
            item["base64"] = json!(STANDARD.encode(data));
        }
        if truncated {
            item["hint"] = json!(HINT);
        }
        let mut body = json!({"ok":true,"workspace":workspace,"items":[item],"skipped":[],"requestedCount":1,"returnedCount":1});
        if truncated {
            body["truncated"] = json!(true);
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plans_and_short_reads_never_derive_scope_or_guess_progress() {
        let p = Plan::new(5, 1, 1000).unwrap();
        assert_eq!((p.offset(), p.length()), (1, 4));
        assert_eq!(p.finish(&[], None, None), Err(CHANGED));
        assert_eq!(p.finish(&[1; 5], None, None), Err(CHANGED));
        let r = p.finish(&[0xff], Some("scope"), Some("ref")).unwrap();
        assert_eq!(r["workspace"], "scope");
        assert_eq!(r["items"][0]["nextOffset"], 2);
        assert_eq!(r["items"][0]["base64"], "/w==");
        assert_eq!(r["items"][0]["content"], "�");
        assert_eq!(r["items"][0]["hint"], HINT);
        let e = Plan::new(5, SAFE, 1000).unwrap();
        assert_eq!((e.offset(), e.length()), (5, 0));
        assert!(
            e.finish(&[], None, None)
                .unwrap()
                .get("truncated")
                .is_none()
        );
        assert_eq!(
            Plan::new(SAFE, 0, 10 * 1024 * 1024).unwrap().length(),
            MAX_CHUNK
        );
        assert!(Plan::new(SAFE + 1, 0, 1000).is_none());
        assert!(Plan::new(0, SAFE + 1, 1000).is_none());
    }
}
