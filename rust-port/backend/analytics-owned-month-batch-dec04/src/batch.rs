//! Dedicated fixed ordered month batch. The established pinned helper/owned
//! descriptor boundary must authenticate the peer separately. No live paths.
use super::{
    OrderedMonthBatch,
    wire::{MAX, Month, shape},
};
use serde_json::Value;
use std::{
    collections::HashSet,
    io::{self, Read, Write},
    num::NonZeroU64,
};
const REQUEST: &[u8; 4] = b"RAB1";
const REPLY: &[u8; 4] = b"RAB2";
const MAX_MONTHS: usize = 8;
const MAX_BATCH: usize = 3 * 1024 * 1024;
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

#[derive(Debug)]
pub(super) struct Selection {
    id: NonZeroU64,
    months: Vec<Month>,
}
impl Selection {
    pub(super) fn new(id: NonZeroU64, selected: &[&str]) -> io::Result<Self> {
        if selected.is_empty() || selected.len() > MAX_MONTHS {
            return Err(invalid());
        }
        let mut seen = HashSet::new();
        let mut months = Vec::with_capacity(selected.len());
        for raw in selected {
            let m = Month::new(raw.as_bytes()).ok_or_else(invalid)?;
            if !seen.insert(*raw) {
                return Err(invalid());
            }
            months.push(m);
        }
        Ok(Self { id, months })
    }
    pub(super) fn months(&self) -> Vec<String> {
        self.months.iter().map(|x| x.text().to_owned()).collect()
    }
    pub(super) fn write(&self, mut w: impl Write) -> io::Result<()> {
        let mut frame = [0; 13 + 7 * MAX_MONTHS];
        frame[..4].copy_from_slice(REQUEST);
        frame[4..12].copy_from_slice(&self.id.get().to_be_bytes());
        frame[12] = self.months.len() as u8;
        for (i, m) in self.months.iter().enumerate() {
            frame[13 + i * 7..20 + i * 7].copy_from_slice(m.text().as_bytes());
        }
        w.write_all(&frame[..13 + 7 * self.months.len()])
    }
    pub(super) fn read(mut r: impl Read) -> io::Result<Self> {
        let mut h = [0; 13];
        r.read_exact(&mut h)?;
        let n = usize::from(h[12]);
        if &h[..4] != REQUEST || !(1..=MAX_MONTHS).contains(&n) {
            return Err(invalid());
        }
        let id = NonZeroU64::new(u64::from_be_bytes(h[4..12].try_into().unwrap()))
            .ok_or_else(invalid)?;
        let mut b = [0; 7 * MAX_MONTHS];
        r.read_exact(&mut b[..n * 7])?;
        if r.read(&mut [0; 1])? != 0 {
            return Err(invalid());
        }
        let slots = b[..n * 7]
            .chunks_exact(7)
            .map(|b| std::str::from_utf8(b).map_err(|_| invalid()))
            .collect::<io::Result<Vec<_>>>()?;
        Self::new(id, &slots)
    }
    fn check_models(&self, values: &[Value]) -> io::Result<Vec<String>> {
        if values.len() != self.months.len() {
            return Err(invalid());
        }
        let mut out = Vec::with_capacity(self.months.len());
        for (&month, v) in self.months.iter().zip(values) {
            if !shape(month, v) {
                return Err(invalid());
            }
            let text = serde_json::to_string(v).map_err(|_| invalid())?;
            if text.is_empty() || text.len() > MAX {
                return Err(invalid());
            }
            out.push(text);
        }
        Ok(out)
    }
    pub(super) fn reply(&self, mut w: impl Write, payload: Option<Vec<Value>>) -> io::Result<()> {
        // No bytes written before all model collections, order and sizes pass.
        let payload = payload
            .and_then(|v| self.check_models(&v).ok())
            .and_then(|v| {
                let size = v.iter().map(|s| s.len() + 1).sum::<usize>() + 1;
                (size <= MAX_BATCH).then(|| format!("[{}]", v.join(",")))
            });
        let mut h = [0; 18 + MAX_MONTHS * 7];
        h[..4].copy_from_slice(REPLY);
        h[4..12].copy_from_slice(&self.id.get().to_be_bytes());
        h[12] = self.months.len() as u8;
        if let Some(b) = payload.as_ref() {
            h[13] = 1;
            h[14..18].copy_from_slice(&(b.len() as u32).to_be_bytes());
        }
        for (i, m) in self.months.iter().enumerate() {
            h[18 + i * 7..25 + i * 7].copy_from_slice(m.text().as_bytes());
        }
        w.write_all(&h[..18 + self.months.len() * 7])?;
        if let Some(b) = payload {
            w.write_all(b.as_bytes())?;
        }
        Ok(())
    }
    pub(super) fn response(&self, mut r: impl Read) -> io::Result<OrderedMonthBatch> {
        let mut h = [0; 18 + MAX_MONTHS * 7];
        r.read_exact(&mut h[..18 + self.months.len() * 7])?;
        if &h[..4] != REPLY
            || h[4..12] != self.id.get().to_be_bytes()
            || usize::from(h[12]) != self.months.len()
            || self
                .months
                .iter()
                .enumerate()
                .any(|(i, m)| &h[18 + i * 7..25 + i * 7] != m.text().as_bytes())
        {
            return Err(invalid());
        }
        let n = u32::from_be_bytes(h[14..18].try_into().unwrap()) as usize;
        if h[13] == 0 && n == 0 {
            return if r.read(&mut [0; 1])? == 0 {
                Ok(OrderedMonthBatch::Unavailable)
            } else {
                Err(invalid())
            };
        }
        if h[13] != 1 || n == 0 || n > MAX_BATCH {
            return Err(invalid());
        }
        let mut b = vec![0; n];
        r.read_exact(&mut b)?;
        if r.read(&mut [0; 1])? != 0 {
            return Err(invalid());
        }
        let values: Vec<Value> = serde_json::from_slice(&b).map_err(|_| invalid())?;
        let canonical = self.check_models(&values)?;
        if format!("[{}]", canonical.join(",")).as_bytes() != b {
            return Err(invalid());
        }
        Ok(OrderedMonthBatch::Complete(canonical))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(n: u64) -> NonZeroU64 {
        NonZeroU64::new(n).unwrap()
    }
    fn req() -> Selection {
        Selection::new(id(17), &["2026-11", "2026-12"]).unwrap()
    }
    fn payload() -> Vec<Value> {
        let a: Value = serde_json::from_str(include_str!("../proof/synthetic-month.json")).unwrap();
        let mut b = a.clone();
        b["month"] = "2026-12".into();
        for field in [
            "series",
            "transportSeries",
            "taskIntentSeries",
            "activityMatrixSeries",
            "failureCategorySeries",
            "toolSeries",
        ] {
            for item in b[field].as_array_mut().unwrap() {
                item["hour"] = item["hour"]
                    .as_str()
                    .unwrap()
                    .replacen("2026-11", "2026-12", 1)
                    .into();
            }
        }
        vec![a, b]
    }
    #[test]
    fn strict_request_order_and_distinct_month_eof() {
        let request = req();
        let mut b = vec![];
        request.write(&mut b).unwrap();
        assert_eq!(
            Selection::read(&*b).unwrap().months(),
            ["2026-11", "2026-12"]
        );
        for i in [0, 12, 13, 19, 26] {
            let mut bad = b.clone();
            bad[i] = b'X';
            assert!(Selection::read(&*bad).is_err());
        }
        assert!(Selection::read(&b[..26]).is_err());
        b[20..27].copy_from_slice(b"2026-11");
        assert!(Selection::read(&*b).is_err());
        b[20..27].copy_from_slice(b"2026-12");
        b.push(0);
        assert!(Selection::read(&*b).is_err());
        let mut bare = b[..27].to_vec();
        bare[4..12].fill(0);
        assert!(Selection::read(&*bare).is_err());
        for months in [
            &[][..],
            &["2026-11", "2026-11"][..],
            &["2026-00"][..],
            &[" 2026-11"][..],
            &["2026-11\0"][..],
            &["0000-11"][..],
        ] {
            assert!(Selection::new(id(1), months).is_err());
        }
    }
    #[test]
    fn complete_is_bound_to_id_month_order_eof_and_canonical_payload() {
        let r = req();
        let mut bytes = vec![];
        let source = payload();
        r.reply(&mut bytes, Some(source.clone())).unwrap();
        let OrderedMonthBatch::Complete(projections) = r.response(&*bytes).unwrap() else {
            panic!("complete expected")
        };
        assert_eq!(
            projections,
            source
                .iter()
                .map(|x| serde_json::to_string(x).unwrap())
                .collect::<Vec<_>>()
        );
        assert!(
            Selection::new(id(18), &["2026-11", "2026-12"])
                .unwrap()
                .response(&*bytes)
                .is_err()
        );
        assert!(
            Selection::new(id(17), &["2026-12", "2026-11"])
                .unwrap()
                .response(&*bytes)
                .is_err()
        );
        for i in [0, 11, 12, 13, 14, 25, 31] {
            let mut b = bytes.clone();
            b[i] ^= 0x80;
            assert!(r.response(&*b).is_err());
        }
        assert!(r.response(&bytes[..bytes.len() - 1]).is_err());
        let len = bytes.len() - 32;
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(r.response(&*extra).is_err());
        let mut space = bytes.clone();
        space.insert(33, b' ');
        space[14..18].copy_from_slice(&((len + 1) as u32).to_be_bytes());
        assert!(r.response(&*space).is_err());
        let b = String::from_utf8(bytes[32..].to_vec()).unwrap().replacen(
            "\"month\":",
            "\"month\":\"2026-01\",\"month\":",
            1,
        );
        let mut dup = bytes[..32].to_vec();
        dup[14..18].copy_from_slice(&(b.len() as u32).to_be_bytes());
        dup.extend(b.as_bytes());
        assert!(r.response(&*dup).is_err());
    }
    #[test]
    fn any_model_failure_produces_only_tagged_batch_denial() {
        let r = req();
        for bad in [
            Some(vec![payload().remove(0)]),
            Some(payload().into_iter().rev().collect()),
            Some({
                let mut v = payload();
                v[1]["tools"][0]["tool"] = "PRIVATE-RAW".into();
                v
            }),
            None,
        ] {
            let mut frame = vec![];
            r.reply(&mut frame, bad).unwrap();
            assert_eq!(frame.len(), 32);
            assert_eq!(r.response(&*frame).unwrap(), OrderedMonthBatch::Unavailable);
            frame.push(0);
            assert!(r.response(&*frame).is_err());
        }
    }
}
