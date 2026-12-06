//! Typed startup for the existing read-only native summary service. Only a
//! privately marked and admitted summary can reach the loopback listener.
use crate::{
    desktop_fixture_summary::SummaryEndpoint,
    service_start_options_preview::admitted_summary_address,
};
use std::{
    io,
    net::{SocketAddr, SocketAddrV4},
    path::Path,
};
use tokio::net::TcpListener;

/// Prepared before acquiring a socket. Fields stay private so the directory
/// and bearer gates cannot be skipped and no generic router can be started.
pub struct NativeSummaryStart {
    endpoint: SummaryEndpoint,
    address: SocketAddrV4,
}

impl NativeSummaryStart {
    pub fn prepare(root: &Path, summary_bearer: String, port: u16) -> io::Result<Self> {
        let endpoint = SummaryEndpoint::open(root, summary_bearer)?;
        let address = admitted_summary_address(&endpoint, port).map_err(io::Error::other)?;
        Ok(Self { endpoint, address })
    }

    /// Bind the same exact address whose actual port is applied to the endpoint's
    /// Host guard. In particular, that guard never receives requested port zero.
    pub async fn bind(self) -> io::Result<(TcpListener, axum::Router, SocketAddrV4)> {
        let listener = TcpListener::bind(self.address).await?;
        let actual = match listener.local_addr()? {
            SocketAddr::V4(actual)
                if actual.ip() == self.address.ip()
                    && actual.port() != 0
                    && (self.address.port() == 0 || actual.port() == self.address.port()) =>
            {
                actual
            }
            _ => return Err(io::Error::other("Unexpected native summary address.")),
        };
        Ok((listener, self.endpoint.router(actual.port()), actual))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{connection_fixture, onboarding::Store, workspace_registry};
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use std::{
        fs::{self, DirBuilder},
        net::Ipv4Addr,
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    };
    use tower::ServiceExt;

    const TOKEN: &str = "synthetic-native-summary-bearer-constant";

    fn private_root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("relai-native-fixture-start-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap())
            .unwrap()
    }

    fn owned(root: &Path) {
        for name in ["launcher", "registry"] {
            DirBuilder::new()
                .mode(0o700)
                .create(root.join(name))
                .unwrap();
        }
        connection_fixture::init_local(&Store::open(&root.join("launcher")).unwrap(), 3333)
            .unwrap();
        workspace_registry::bootstrap(&Store::open(&root.join("registry")).unwrap()).unwrap();
    }

    #[test]
    fn only_owned_marker_and_valid_summary_bearer_can_prepare() {
        let root = private_root();
        assert!(NativeSummaryStart::prepare(root.path(), TOKEN.into(), 0).is_err());
        owned(root.path());
        assert!(NativeSummaryStart::prepare(root.path(), "short".into(), 0).is_err());
        let prepared = NativeSummaryStart::prepare(root.path(), TOKEN.into(), 0).unwrap();
        assert_eq!(prepared.address, SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
        let prepared = NativeSummaryStart::prepare(root.path(), TOKEN.into(), 3772).unwrap();
        assert_eq!(
            prepared.address,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 3772)
        );
        let marker = root
            .path()
            .join("registry/.relai-workspace-registry-fixture.json");
        let sentinel = root.path().join("unrelated");
        fs::rename(&marker, &sentinel).unwrap();
        symlink(&sentinel, marker).unwrap();
        assert!(NativeSummaryStart::prepare(root.path(), TOKEN.into(), 0).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn actual_ephemeral_port_scopes_the_same_read_only_router() {
        let root = private_root();
        owned(root.path());
        let config = root.path().join("registry/config.json");
        let original = fs::read(&config).unwrap();
        let (listener, router, address) = NativeSummaryStart::prepare(root.path(), TOKEN.into(), 0)
            .unwrap()
            .bind()
            .await
            .unwrap();
        assert_eq!(listener.local_addr().unwrap(), SocketAddr::V4(address));
        assert_eq!(*address.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(address.port(), 0);
        let competing = NativeSummaryStart::prepare(root.path(), TOKEN.into(), address.port())
            .unwrap()
            .bind()
            .await
            .unwrap_err();
        assert_eq!(competing.kind(), io::ErrorKind::AddrInUse);
        for (host, token, method, route, status) in [
            (
                address.to_string(),
                TOKEN,
                "GET",
                "/api/native/setup-summary",
                StatusCode::OK,
            ),
            (
                "127.0.0.1:0".into(),
                TOKEN,
                "GET",
                "/api/native/setup-summary",
                StatusCode::FORBIDDEN,
            ),
            (
                address.to_string(),
                "missing-private-bearer",
                "GET",
                "/api/native/setup-summary",
                StatusCode::UNAUTHORIZED,
            ),
            (
                address.to_string(),
                TOKEN,
                "POST",
                "/api/native/setup-summary",
                StatusCode::METHOD_NOT_ALLOWED,
            ),
            (
                address.to_string(),
                TOKEN,
                "POST",
                "/mcp",
                StatusCode::NOT_FOUND,
            ),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(route)
                        .header(header::HOST, host)
                        .header(header::AUTHORIZATION, format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status);
        }
        assert_eq!(fs::read(config).unwrap(), original);
    }
}
