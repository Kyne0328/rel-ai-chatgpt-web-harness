//! Project a bounded, already-fetched, complete HTTP response body.
//! Connection selection, redirects, timeouts, status and admission belong to
//! the caller. This library has no network, filesystem or process authority.
#![forbid(unsafe_code)]

/// Matches the legacy title sample size. This API does not accept a prefix of
/// a larger body: the reported count is for the complete supplied response.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct Receipt {
    pub response_bytes: usize,
    pub title: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ResponseTooLarge;

/// Reproduce the legacy Node receipt fields for a complete bounded body.
pub fn project_complete_response(body: &[u8]) -> Result<Receipt, ResponseTooLarge> {
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(ResponseTooLarge);
    }
    Ok(Receipt {
        response_bytes: body.len(),
        title: String::from_utf8_lossy(first_title(body).unwrap_or_default()).into_owned(),
    })
}

/// Match /<title[^>]*>([^<]*)<\/title>/i, not HTML syntax. In a regex
/// without Unicode mode the ASCII pattern folds ASCII case only.
/// Lossy UTF-8 decoding neither introduces nor consumes ASCII delimiters,
/// so matching in bytes and decoding only the capture gives the same result.
fn first_title(mut rest: &[u8]) -> Option<&[u8]> {
    const OPEN: &[u8] = b"<title";
    const CLOSE: &[u8] = b"</title>";

    loop {
        let start = rest
            .windows(OPEN.len())
            .position(|w| w.eq_ignore_ascii_case(OPEN))?;
        let suffix = &rest[start + OPEN.len()..];
        let end = suffix.iter().position(|&b| b == b'>')?;
        let content = &suffix[end + 1..];
        let next = content.iter().position(|&b| b == b'<')?;
        if content
            .get(next..next + CLOSE.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(CLOSE))
        {
            return Some(&content[..next]);
        }
        // A different opener before the same '>' has the same failed capture.
        // Nothing between that '>' and this '<' starts another opener.
        rest = &content[next..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(body: &[u8], expected: &str) {
        assert_eq!(
            project_complete_response(body),
            Ok(Receipt {
                response_bytes: body.len(),
                title: expected.to_owned()
            }),
        );
    }

    #[test]
    fn normal_health_and_empty_payloads_have_no_title() {
        check(br#"{"ok":true}"#, "");
        check(b"", "");
    }

    #[test]
    fn preserves_raw_first_title_including_space_and_entities() {
        check(
            b"prefix<TiTlE data-name='a'>  One &amp;\r\nTwo\t </tItLe><title>second</title>",
            "  One &amp;\r\nTwo\t ",
        );
        check(b"<title></title><title>second</title>", "");
    }

    #[test]
    fn compatibility_is_not_an_html_parser() {
        check(b"<titler suffix>x</title>", "x");
        check(b"<title x='>'>tail</title>", "'>tail");
        check(
            b"<title>reject<span></span></title><title>keep</title>",
            "keep",
        );
        check(
            b"<title>reject<title>nested opener</title>",
            "nested opener",
        );
        check(
            b"<title>close tag has a space</title ><title>keep</title>",
            "keep",
        );
        check(
            "<tİtle>non-ASCII</title><title>keep</title>".as_bytes(),
            "keep",
        );
        check(b"<title>unfinished", "");
        check(b"<title unmatched", "");
    }

    #[test]
    fn preserves_nuls_bom_and_node_utf8_replacement_spans() {
        check(
            b"<title>\xef\xbb\xbf\xc3\xa9\0\xe2\x82\xed\xa0\x80\xff\xf0\x9f\x92</title>",
            "\u{feff}é\0\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}",
        );
        check(b"\xf0\x9f<title>ok</title>", "ok");
    }

    #[test]
    fn exact_bound_is_accepted_but_oversized_input_is_not_a_receipt() {
        let prefix = b"<title>hi</title>";
        let mut body = prefix.to_vec();
        body.resize(MAX_RESPONSE_BYTES, b'x');
        check(&body, "hi");
        body.push(b'x');
        assert_eq!(project_complete_response(&body), Err(ResponseTooLarge));
    }

    #[test]
    fn many_invalid_openers_can_still_find_the_last_valid_ones() {
        let mut body = b"<title <title <title>bad<".repeat(1_000);
        body.extend_from_slice(b"<title>last</title>");
        check(&body, "last");
    }
}
