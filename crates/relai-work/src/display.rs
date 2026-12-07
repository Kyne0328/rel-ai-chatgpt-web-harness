//! Shared secret-safe display text for Work and retained history.
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

static DISPLAY_RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
    (r"(?is)-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----.*?-----END (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----", "[redacted-private-key]"),
    (r"(?i)\b(Authorization)\s*:\s*(Bearer|Basic)\s+[^\s,;]+", "$1: $2 [redacted]"),
    (r"(?i)\b(Set-Cookie|Cookie)\s*:\s*[^\r\n]+", "$1: [redacted]"),
    (r"(?i)\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=:-]{6,}", "$1 [redacted]"),
    (r#"(?i)\b(api[_-]?key|token|access[_-]?token|refresh[_-]?token|session[_-]?token|auth[_-]?token|client[_-]?secret|password|passwd|authorization[_-]?code|approval[_-]?code|cookie|set-cookie|secret)\b\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)"#, "$1=[redacted]"),
    (r#"\b([A-Z][A-Z0-9_]*(?:TOKEN|SECRET|PASSWORD|PASSWD|API_KEY|PRIVATE_KEY|AUTH_CODE|CLIENT_SECRET)[A-Z0-9_]*)\s*=\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)"#, "$1=[redacted]"),
].into_iter().map(|(rule,replacement)| (Regex::new(rule).unwrap(),replacement)).collect()
});
static HTTP_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>"')\]]+"#).unwrap());
static SENSITIVE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)token|secret|password|authorization|cookie|credential|private.?key|environment|command.?env|approval|content|stdout|stderr|output|prompt|header").unwrap()
});
static SENSITIVE_HASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)token|secret|password|credential|code").unwrap());

fn sanitize_url(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw) else {
        return "[redacted-url]".into();
    };
    if url.set_username("").is_err() || url.set_password(None).is_err() {
        return "[redacted-url]".into();
    }
    let pairs = url.query_pairs().into_owned().collect::<Vec<_>>();
    if pairs.iter().any(|(k, _)| SENSITIVE_KEY.is_match(k)) {
        let mut filtered = Vec::new();
        for (key, val) in &pairs {
            if SENSITIVE_KEY.is_match(key) {
                if !filtered.iter().any(|(seen, _)| seen == key) {
                    filtered.push((key.clone(), "[redacted]".to_owned()));
                }
            } else {
                filtered.push((key.clone(), val.clone()));
            }
        }
        url.query_pairs_mut().clear().extend_pairs(filtered);
    }
    if url
        .fragment()
        .is_some_and(|text| SENSITIVE_HASH.is_match(text))
    {
        url.set_fragment(Some("[redacted]"));
    }
    url.into()
}

pub fn redact_display_text(text: &str) -> String {
    let mut clean = text.to_owned();
    for (rule, replacement) in DISPLAY_RULES.iter() {
        clean = rule.replace_all(&clean, *replacement).into_owned();
    }
    HTTP_URL
        .replace_all(&clean, |cap: &regex::Captures| sanitize_url(&cap[0]))
        .into_owned()
}
