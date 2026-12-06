//! Resolves the bounded 1.3.0 HTTP startup precedence contract without I/O.
//! Only separately admitted native scopes can turn the restricted subset into
//! an IPv4 address; the synthetic JSON receipt cannot.

use serde_json::{Map, Value, json};

const MARKER: &str = "relai-synthetic-service-start-v1";
const TOKEN_MARKER: &str = "fixture-auth-present";
const DEFAULT_BODY: u64 = 10 * 1024 * 1024;
const BODY_SAFE_MAX: u64 = 9_007_199_254_740_991;
const INVALID: &str = "invalid synthetic service options";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Host {
    Ipv4,
    Ipv6,
    Ipv6Bracketed,
    Localhost,
    InertNonLoopback,
}

impl Host {
    fn parse(value: &str) -> Result<Option<Self>> {
        if value.eq_ignore_ascii_case("localhost") {
            return Ok(Some(Self::Localhost));
        }
        match value {
            "" => Ok(None),
            "127.0.0.1" => Ok(Some(Self::Ipv4)),
            "::1" => Ok(Some(Self::Ipv6)),
            "[::1]" => Ok(Some(Self::Ipv6Bracketed)),
            "fixture-non-loopback.invalid" => Ok(Some(Self::InertNonLoopback)),
            _ => Err(INVALID),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ipv4 => "ipv4_loopback",
            Self::Ipv6 => "ipv6_loopback",
            Self::Ipv6Bracketed => "bracketed_ipv6_loopback_label",
            Self::Localhost => "localhost_label",
            Self::InertNonLoopback => "inert_non_loopback",
        }
    }
}

fn object<'a>(value: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>> {
    let value = value.as_object().ok_or(INVALID)?;
    if value.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(INVALID);
    }
    Ok(value)
}

fn field<'a>(value: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>> {
    value
        .get(key)
        .map(|v| v.as_str().ok_or(INVALID))
        .transpose()
}

// Allow only bounded unsigned ASCII decimal (and the JS empty/space -> 0 case).
// No arbitrary Number() coercion, locale, executable arguments or caller text
// can pass into the receipt. Within this input domain values are exact for port
// decisions and safe-integer body checks.
fn decimal(value: &str) -> Result<u64> {
    if value.len() > 24 || !value.bytes().all(|c| c.is_ascii_digit() || c == b' ') {
        return Err(INVALID);
    }
    let value = value.trim_matches(' ');
    if value.is_empty() {
        return Ok(0);
    }
    if value.len() > 16 {
        return Err(INVALID);
    }
    value.parse().map_err(|_| INVALID)
}

fn token(value: &str) -> Result<bool> {
    match value {
        "" => Ok(false),
        TOKEN_MARKER => Ok(true),
        _ => Err(INVALID),
    }
}

fn toggle(value: Option<&str>) -> Result<bool> {
    match value.unwrap_or("") {
        "1" => Ok(true),
        "" | "0" | "true" | "false" | "01" => Ok(false),
        _ => Err(INVALID),
    }
}

#[derive(Default)]
struct Args {
    host: Option<Host>,
    port: Option<u16>,
    token: bool,
    allow_no_auth: bool,
    no_profile_write: bool,
}

fn argv(value: Option<&Value>) -> Result<Args> {
    let mut result = Args::default();
    let Some(value) = value else {
        return Ok(result);
    };
    let words = value.as_array().ok_or(INVALID)?;
    if words.len() > 24 {
        return Err(INVALID);
    }
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let word = word.as_str().ok_or(INVALID)?;
        let (flag, attached) = word
            .split_once('=')
            .map_or((word, None), |(name, value)| (name, Some(value)));
        if matches!(flag, "--allow-no-auth" | "--no-profile-write") {
            if attached.is_some() {
                return Err(INVALID);
            }
            if flag == "--allow-no-auth" {
                result.allow_no_auth = true;
            } else {
                result.no_profile_write = true;
            }
            continue;
        }
        let value = match attached {
            Some(value) => value,
            None => words.next().and_then(Value::as_str).ok_or(INVALID)?,
        };
        match flag {
            "--host" => result.host = Host::parse(value)?,
            "--port" => result.port = Some(decimal(value)?.try_into().map_err(|_| INVALID)?),
            "--token" => result.token = token(value)?,
            _ => return Err(INVALID),
        }
    }
    Ok(result)
}

const KEYS: &[&str] = &[
    "REL_AI_MCP_HOST",
    "REL_AI_MCP_PORT",
    "REL_AI_MCP_TOKEN",
    "REL_AI_MCP_ALLOW_NO_AUTH",
    "REL_AI_MCP_NO_PROFILE_WRITE",
    "REL_AI_MCP_ISOLATED",
    "REL_AI_MCP_MAX_BODY_BYTES",
];

fn from_optional_object<'a>(
    value: Option<&'a Value>,
    allowed: &[&str],
    fallback: &'a Map<String, Value>,
) -> Result<&'a Map<String, Value>> {
    value.map_or(Ok(fallback), |v| object(v, allowed))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Argument,
    Environment,
    Snapshot,
    Default,
    Absent,
}

impl Source {
    const fn label(self) -> &'static str {
        match self {
            Self::Argument => "argv",
            Self::Environment => "environment",
            Self::Snapshot => "saved_snapshot",
            Self::Default => "default",
            Self::Absent => "none",
        }
    }
}

struct PolicyInputs {
    args: Args,
    environment: Environment,
    snapshot: Snapshot,
}

#[derive(Default)]
struct Environment {
    host: Option<Host>,
    port: Option<u64>,
    token: bool,
    allow_no_auth: bool,
    no_profile_write: bool,
    isolated: bool,
    max_body: Option<u64>,
}

#[derive(Default)]
struct Snapshot {
    host: Option<Host>,
    token: bool,
}

struct ResolvedOptions {
    host: Host,
    host_source: Source,
    port: Option<u16>,
    port_source: Source,
    token_source: Source,
    allow_no_auth: bool,
    isolated: bool,
    would_write_profile: bool,
    max_body: u64,
    failure: Option<&'static str>,
}

impl PolicyInputs {
    fn resolve(self) -> ResolvedOptions {
        let Self {
            args,
            environment: env,
            snapshot,
        } = self;
        // 1.3.0 tests the explicit option, not the resolved port. An
        // environment port of zero is not sufficient for profile isolation.
        let isolated = args.port == Some(0) || env.isolated;
        let (host, host_source) = if let Some(host) = args.host {
            (host, Source::Argument)
        } else if let Some(host) = env.host {
            (host, Source::Environment)
        } else if let Some(host) = snapshot.host.filter(|_| !isolated) {
            (host, Source::Snapshot)
        } else {
            (Host::Ipv4, Source::Default)
        };
        let (port, port_source) = if let Some(port) = args.port {
            (Some(port), Source::Argument)
        } else if let Some(port) = env.port {
            (u16::try_from(port).ok(), Source::Environment)
        } else {
            (Some(3333), Source::Default)
        };
        let token_source = if args.token {
            Source::Argument
        } else if env.token {
            Source::Environment
        } else if snapshot.token && !isolated {
            Source::Snapshot
        } else {
            Source::Absent
        };
        let allow_no_auth = args.allow_no_auth || env.allow_no_auth;
        let failure = if token_source == Source::Absent && !allow_no_auth {
            Some("authentication_required")
        } else if allow_no_auth && host == Host::InertNonLoopback {
            Some("no_auth_requires_loopback")
        } else if port.is_none() {
            Some("invalid_port")
        } else {
            None
        };
        ResolvedOptions {
            host,
            host_source,
            port,
            port_source,
            token_source,
            allow_no_auth,
            isolated,
            would_write_profile: failure.is_none()
                && !isolated
                && !args.no_profile_write
                && !env.no_profile_write,
            max_body: env
                .max_body
                .filter(|size| (1..=BODY_SAFE_MAX).contains(size))
                .unwrap_or(DEFAULT_BODY),
            failure,
        }
    }
}

#[cfg(unix)]
impl ResolvedOptions {
    /// A release-compatible label such as localhost is not a bind capability.
    /// The only admissible native address is an explicit numeric IPv4 loopback.
    fn admitted_fixture_address(&self) -> Result<std::net::SocketAddrV4> {
        use std::net::{Ipv4Addr, SocketAddrV4};

        if self.host != Host::Ipv4
            || self.host_source != Source::Argument
            || self.port_source != Source::Argument
            || self.token_source != Source::Argument
            || self.allow_no_auth
            || !self.isolated
            || self.would_write_profile
            || self.failure.is_some()
        {
            return Err(INVALID);
        }
        Ok(SocketAddrV4::new(
            Ipv4Addr::LOCALHOST,
            self.port.ok_or(INVALID)?,
        ))
    }
}

#[cfg(unix)]
fn native_fixture_policy(port: u16) -> PolicyInputs {
    PolicyInputs {
        args: Args {
            host: Some(Host::Ipv4),
            port: Some(port),
            token: true, // an admitted endpoint is the sole credential proof
            allow_no_auth: false,
            no_profile_write: true,
        },
        environment: Environment {
            // Keep an explicit fixed port isolated as well. These are trusted
            // options, not a read of REL_AI_* from the process environment.
            isolated: true,
            ..Environment::default()
        },
        snapshot: Snapshot::default(),
    }
}

/// Requires the dedicated endpoint's ownership and authentication proof by
/// type. The bearer itself never enters policy resolution. Accepts the existing
/// native ordinal port only, not JSON, environment, an address or saved data.
#[cfg(unix)]
pub(crate) fn admitted_summary_address(
    _admitted: &crate::desktop_fixture_summary::SummaryEndpoint,
    port: u16,
) -> Result<std::net::SocketAddrV4> {
    native_fixture_policy(port)
        .resolve()
        .admitted_fixture_address()
}

/// The separate setup-only authentication and private-root proof. Never
/// reinterprets a synthetic plan as a setup token or allows a stored fallback.
#[cfg(unix)]
pub(crate) fn admitted_setup_address(
    _admitted: &crate::setup_http::Setup,
    port: u16,
) -> Result<std::net::SocketAddrV4> {
    native_fixture_policy(port)
        .resolve()
        .admitted_fixture_address()
}

pub fn project(input: &Value) -> Result<Value> {
    let root = object(input, &["fixture", "argv", "environment", "savedSnapshot"])?;
    if field(root, "fixture")? != Some(MARKER) {
        return Err(INVALID);
    }
    let empty = Map::new();
    let args = argv(root.get("argv"))?;
    let env = from_optional_object(root.get("environment"), KEYS, &empty)?;
    let get = |key| field(env, key);
    let environment = Environment {
        host: Host::parse(get(KEYS[0])?.unwrap_or(""))?,
        port: get(KEYS[1])?.map(decimal).transpose()?,
        token: token(get(KEYS[2])?.unwrap_or(""))?,
        allow_no_auth: toggle(get(KEYS[3])?)?,
        no_profile_write: toggle(get(KEYS[4])?)?,
        isolated: toggle(get(KEYS[5])?)?,
        max_body: get(KEYS[6])?.map(decimal).transpose()?,
    };
    let saved = from_optional_object(root.get("savedSnapshot"), &["host", "token"], &empty)?;
    let snapshot = Snapshot {
        host: Host::parse(field(saved, "host")?.unwrap_or(""))?,
        token: token(field(saved, "token")?.unwrap_or(""))?,
    };
    let options = PolicyInputs {
        args,
        environment,
        snapshot,
    }
    .resolve();
    let loopback_label = options.host != Host::InertNonLoopback;
    let request_timeout = (300_000_f64 * (options.max_body as f64 / DEFAULT_BODY as f64))
        .ceil()
        .clamp(300_000.0, f64::from(i32::MAX)) as u32;
    Ok(json!({
        "syntheticFixture": true,
        "evaluationOnly": true,
        "processesStarted": 0,
        "socketOpened": false,
        "profileRead": false,
        "profileWritten": false,
        "projection": {
            "hostKind": options.host.label(), "hostSource": options.host_source.label(),
            "releaseLoopbackLabel": loopback_label,
            "requestedPort": options.port, "portSource": options.port_source.label(),
            "releaseIsolated": options.isolated, "releaseWouldReadSavedState": !options.isolated,
            "releaseWouldWriteProfileIfListening": options.would_write_profile,
            "authenticationSource": options.token_source.label(),
            "allowNoAuthRequested": options.allow_no_auth,
            "projectedAuth": if options.token_source != Source::Absent { "bearer" }
                else if options.allow_no_auth && loopback_label { "local_test_only" }
                else { "unavailable" },
            "maxBodyBytes": options.max_body, "requestTimeoutMs": request_timeout,
            "failure": options.failure,
        }
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn release_option_success_alone_cannot_authorize_summary_binding() {
        let policy = |host, port, isolated, allow_no_auth, token| {
            PolicyInputs {
                args: Args {
                    host,
                    port,
                    token,
                    allow_no_auth,
                    no_profile_write: false,
                },
                environment: Environment {
                    isolated,
                    token: true,
                    ..Environment::default()
                },
                snapshot: Snapshot::default(),
            }
            .resolve()
        };
        let port = Some(3210);
        for host in [
            Host::Ipv6,
            Host::Ipv6Bracketed,
            Host::Localhost,
            Host::InertNonLoopback,
        ] {
            let resolved = policy(Some(host), port, true, false, true);
            assert!(resolved.failure.is_none());
            assert!(resolved.admitted_fixture_address().is_err());
        }
        let local = Some(Host::Ipv4);
        for resolved in [
            policy(local, port, true, true, true),
            policy(local, port, false, false, true),
            policy(local, port, true, false, false),
            policy(local, None, true, false, true),
            policy(None, port, true, false, true),
        ] {
            assert!(resolved.failure.is_none());
            assert!(resolved.admitted_fixture_address().is_err());
        }
        for port in [0, 3210, 65535] {
            let bound = native_fixture_policy(port)
                .resolve()
                .admitted_fixture_address()
                .unwrap();
            assert_eq!(*bound.ip(), std::net::Ipv4Addr::LOCALHOST);
            assert_eq!(bound.port(), port);
        }
    }
}
