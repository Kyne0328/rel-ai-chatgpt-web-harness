//! Authorization for the existing native loopback-only MCP listener.
//!
//! A bearer never supplies a workspace or labels; GrantedRead only selects an
//! already attached owner grant. Tunnel identities, connector policy, and
//! independent Work grants do not enter through this boundary.
use std::net::{Ipv4Addr, SocketAddrV4};
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalScope {
    Metadata,
    GrantedRead,
}

enum ReadPolicy {
    MetadataOnly,
    WithPrimary,
    Separate(Box<str>),
}

pub struct LoopbackAuth {
    host: Box<str>,
    primary: Box<str>,
    read: ReadPolicy,
    normal: bool,
}

/// The bound origin/host check has already passed. An unrecognized bearer
/// may still be handled by the route's separately owned Work authorizer.
pub struct LoopbackRequest<'a> {
    pub credential: &'a str,
    pub scope: Option<LocalScope>,
}

impl LoopbackAuth {
    /// Keep the developer preview's metadata and exact-file credentials
    /// distinct; preview does not mint any local grant.
    pub fn preview(port: u16, primary: &str, read: Option<&str>) -> Result<Self, &'static str> {
        if !strong(primary) {
            return Err("HTTP preview requires a 32–256 character visible ASCII bearer token.");
        }
        let read = match read {
            Some(token) if !strong(token) || matches_token(token, primary) => {
                return Err("Scoped HTTP read requires a distinct valid bearer token.");
            }
            Some(token) => ReadPolicy::Separate(token.into()),
            None => ReadPolicy::MetadataOnly,
        };
        Ok(Self::new(port, primary, read, false))
    }

    /// The normal local HTTP listener may associate its primary credential
    /// with an independently attached Read grant. Without it, metadata only.
    pub fn normal(port: u16, primary: &str, has_read: bool) -> Result<Self, &'static str> {
        if !strong(primary) {
            return Err(
                "The normal local MCP listener requires a strong visible ASCII bearer token.",
            );
        }
        let read = if has_read {
            ReadPolicy::WithPrimary
        } else {
            ReadPolicy::MetadataOnly
        };
        Ok(Self::new(port, primary, read, true))
    }

    fn new(port: u16, primary: &str, read: ReadPolicy, normal: bool) -> Self {
        Self {
            host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)
                .to_string()
                .into_boxed_str(),
            primary: primary.into(),
            read,
            normal,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The transport must supply unique valid Host/Authorization values and the
    /// presence of headers, including values that are malformed or repeated.
    pub fn admit<'a>(
        &self,
        host: Option<&str>,
        has_query: bool,
        has_header: impl Fn(&str) -> bool,
        authorization: Option<&'a str>,
    ) -> Option<LoopbackRequest<'a>> {
        if host != Some(self.host())
            || has_header("origin")
            || (self.normal
                && (has_query
                    || [
                        "cookie",
                        "forwarded",
                        "x-forwarded-host",
                        "x-forwarded-for",
                        "x-forwarded-proto",
                    ]
                    .into_iter()
                    .any(has_header)))
        {
            return None;
        }
        let credential = bearer_candidate(authorization);
        Some(LoopbackRequest {
            credential,
            scope: self.authenticate(credential),
        })
    }

    /// Classify a credential after the caller proves the loopback boundary.
    /// No role is inferred from request metadata or request arguments.
    fn authenticate(&self, credential: &str) -> Option<LocalScope> {
        if matches_token(credential, &self.primary) {
            return Some(match self.read {
                ReadPolicy::WithPrimary => LocalScope::GrantedRead,
                _ => LocalScope::Metadata,
            });
        }
        match &self.read {
            ReadPolicy::Separate(token) if matches_token(credential, token) => {
                Some(LocalScope::GrantedRead)
            }
            _ => None,
        }
    }
}

/// Parse only the exact existing scheme; callers must reject duplicate or
/// non-text Authorization headers before passing a candidate.
pub fn bearer_candidate(authorization: Option<&str>) -> &str {
    authorization
        .and_then(|header| header.strip_prefix("Bearer "))
        .unwrap_or_default()
}

fn strong(token: &str) -> bool {
    (32..=256).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic())
}

fn matches_token(candidate: &str, configured: &str) -> bool {
    bool::from(candidate.as_bytes().ct_eq(configured.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    const PRIMARY: &str = "temporary-Metadata.Synthetic-01234";
    const EXACT: &str = "temporary-ExactRead.Synthetic-01234";

    #[test]
    fn routing_roles_are_fixed_at_startup() {
        for (auth, main, read) in [
            (
                LoopbackAuth::normal(7661, PRIMARY, false).unwrap(),
                LocalScope::Metadata,
                None,
            ),
            (
                LoopbackAuth::normal(7661, PRIMARY, true).unwrap(),
                LocalScope::GrantedRead,
                None,
            ),
            (
                LoopbackAuth::preview(7661, PRIMARY, Some(EXACT)).unwrap(),
                LocalScope::Metadata,
                Some(LocalScope::GrantedRead),
            ),
        ] {
            assert_eq!(auth.authenticate(PRIMARY), Some(main));
            assert_eq!(auth.authenticate(EXACT), read);
            for header in [
                None,
                Some("Bearer "),
                Some("bearer temporary-Metadata.Synthetic-01234"),
                Some("Bearer  temporary-Metadata.Synthetic-01234"),
                Some("Bearer temporary-Metadata.Synthetic-01234 "),
            ] {
                assert_eq!(auth.authenticate(bearer_candidate(header)), None);
            }
            assert_eq!(
                auth.authenticate(bearer_candidate(Some(
                    "Bearer temporary-Metadata.Synthetic-01234",
                ))),
                Some(main)
            );
        }
    }

    #[test]
    fn host_origin_and_proxy_rules_are_fixed_before_authentication() {
        let native = LoopbackAuth::normal(7661, PRIMARY, true).unwrap();
        let preview = LoopbackAuth::preview(7661, PRIMARY, None).unwrap();
        let host = Some("127.0.0.1:7661");
        let bearer = Some("Bearer temporary-Metadata.Synthetic-01234");
        for auth in [&native, &preview] {
            assert!(auth.admit(host, false, |_| false, bearer).is_some());
            for wrong in [
                None,
                Some("127.0.0.1"),
                Some("127.0.0.1:7662"),
                Some("localhost:7661"),
            ] {
                assert!(auth.admit(wrong, false, |_| false, bearer).is_none());
            }
            assert!(
                auth.admit(host, false, |key| key == "origin", bearer)
                    .is_none()
            );
        }
        for header in [
            "cookie",
            "forwarded",
            "x-forwarded-host",
            "x-forwarded-for",
            "x-forwarded-proto",
        ] {
            assert!(
                native
                    .admit(host, false, |key| key == header, bearer)
                    .is_none()
            );
            assert!(
                preview
                    .admit(host, false, |key| key == header, bearer)
                    .is_some()
            );
        }
        assert!(native.admit(host, true, |_| false, bearer).is_none());
        assert!(preview.admit(host, true, |_| false, bearer).is_some());
        assert_eq!(
            native.admit(host, false, |_| false, bearer).unwrap().scope,
            Some(LocalScope::GrantedRead)
        );
    }

    #[test]
    fn malformed_or_reused_input_does_not_construct_a_scope() {
        for invalid in [
            "",
            "short",
            "temporary Metadata Synthetic Unicode 🧭",
            &"a".repeat(257),
        ] {
            assert!(LoopbackAuth::normal(7661, invalid, false).is_err());
            assert!(LoopbackAuth::preview(7661, invalid, None).is_err());
            assert!(LoopbackAuth::preview(7661, PRIMARY, Some(invalid)).is_err());
        }
        assert!(LoopbackAuth::preview(7661, PRIMARY, Some(PRIMARY)).is_err());
        assert!(LoopbackAuth::normal(7661, &"a".repeat(32), false).is_ok());
        assert!(LoopbackAuth::normal(7661, &"a".repeat(256), true).is_ok());
    }
}
