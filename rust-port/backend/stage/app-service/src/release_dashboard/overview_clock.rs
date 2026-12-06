//! Calendar ordering only for timestamps already in the closed Dashboard
//! summary. Never reinterpret a local/ambient or implementation-defined date.

pub(super) fn iso_millis(clock: &str) -> Option<i64> {
    let b = clock.as_bytes();
    if !(20..=29).contains(&b.len())
        || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':'
    {
        return None;
    }
    let year = digits(&b[0..4])?;
    let month = digits(&b[5..7])?;
    let day = digits(&b[8..10])?;
    let hour = digits(&b[11..13])?;
    let minute = digits(&b[14..16])?;
    let second = digits(&b[17..19])?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = [31, 28 + i64::from(leap), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if year < 1970 || !(1..=12).contains(&month) || hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let month = (month - 1) as usize;
    if !(1..=month_days[month]).contains(&day) {
        return None;
    }
    let mut tail = &b[19..];
    let mut fraction = 0;
    if let Some(rest) = tail.strip_prefix(b".") {
        let n = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        if !(1..=3).contains(&n) {
            return None;
        }
        fraction = digits(&rest[..n])? * 10i64.pow((3 - n) as u32);
        tail = &rest[n..];
    }
    let offset = match tail {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), h0, h1, b':', m0, m1] => {
            let h = digits(&[*h0, *h1])?;
            let m = digits(&[*m0, *m1])?;
            if h >= 24 || m >= 60 {
                return None;
            }
            (h * 60 + m) * if *sign == b'-' { -1 } else { 1 }
        }
        _ => return None,
    };
    let leaps_before = |year: i64| {
        let n = year - 1;
        n / 4 - n / 100 + n / 400
    };
    let date = (year - 1970) * 365 + leaps_before(year) - leaps_before(1970)
        + month_days[..month].iter().sum::<i64>() + day - 1;
    Some((((date * 24 + hour) * 60 + minute - offset) * 60 + second) * 1000 + fraction)
}

fn digits(bytes: &[u8]) -> Option<i64> {
    bytes.iter().try_fold(0, |n, &b| b.is_ascii_digit().then(|| n * 10 + i64::from(b - b'0')))
}

#[cfg(test)]
mod tests {
    use super::iso_millis;

    #[test]
    fn project_details_scope_clocks_follow_utc_including_day_boundary_and_tie() {
        let sooner = iso_millis("2026-11-01T18:30:00+08:00").unwrap();
        let checks = iso_millis("2026-11-01T11:00:00Z").unwrap();
        let later = iso_millis("2026-11-02T01:15:00+08:00").unwrap();
        assert!(sooner < checks && checks < later);
        assert_eq!(checks, iso_millis("2026-11-01T06:00:00-05:00").unwrap());
        assert_eq!(later, iso_millis("2026-11-01T17:15:00.000Z").unwrap());
        assert_eq!(iso_millis("2000-03-01T00:00:01.1+00:00"), Some(951868801100));
        assert_eq!(iso_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_millis("1970-01-01T00:00:00+00:01"), Some(-60000));
        assert_eq!(iso_millis("2026-11-02T01:15:00.01+08:00"), Some(later + 10));
    }

    #[test]
    fn unsupported_project_clocks_are_not_inferred_or_normalized() {
        for bad in [
            "2026-11-02T01:15:00", "2026-11-02T01:15:00+0800",
            "2026-11-02T01:15:00+24:00", "2026-11-02T01:15:00-00:60",
            "2026-11-02T01:15:00.0000Z", "2026-11-02T01:15:00.Z",
            "2026-11-02T01:15:60Z", "2026-11-02T24:00:00Z",
            "2026-02-29T00:00:00.000Z", "2100-02-29T00:00:00Z",
            "2026-04-31T00:00:00-05:00", "2026-01-00T00:00:00Z",
            "not a date", " 2026-11-02T01:15:00Z", "2026-11-02T01:15:00Ｚ",
        ] {
            assert_eq!(iso_millis(bad), None, "{bad}");
        }
    }
}
