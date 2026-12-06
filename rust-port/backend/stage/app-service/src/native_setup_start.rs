//! Startup adapter for the existing native-owned loopback setup fixture.
//!
//! An omitted port is the existing fixture's ephemeral request. An explicitly
//! invalid or undecodable argument is not omission and cannot reach admission.

use crate::{service_start_options_preview::admitted_setup_address, setup_http::Setup};
use serde_json::Value;
use std::{
    ffi::OsStr,
    io,
    net::{SocketAddr, SocketAddrV4},
    path::Path,
};
use tokio::net::TcpListener;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixtureSetupPort(u16);

impl FixtureSetupPort {
    pub fn from_arg(arg: Option<&OsStr>) -> io::Result<Self> {
        match arg {
            None => Ok(Self(0)),
            Some(port) => port
                .to_str()
                .and_then(|text| text.parse::<u16>().ok())
                .map(Self)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Explicit native setup port must be an integer from 0 through 65535.",
                    )
                }),
        }
    }
}

pub struct NativeSetupStart {
    setup: Setup,
    address: SocketAddrV4,
}

impl NativeSetupStart {
    pub fn prepare(
        root: &Path,
        port: FixtureSetupPort,
        setup_bearer: String,
        metadata_bearer: &str,
        read_bearer: Option<&str>,
    ) -> io::Result<Self> {
        let setup = Setup::open(root, setup_bearer, metadata_bearer, read_bearer)?;
        let address = admitted_setup_address(&setup, port.0).map_err(io::Error::other)?;
        Ok(Self { setup, address })
    }

    // Only a checked config and existing optional read-scope admission can
    // yield the second phase. Setup retains full ownership of the profile.
    pub fn start_config<T>(
        self,
        preflight: impl FnOnce(&Value) -> Result<T, &'static str>,
    ) -> io::Result<(Value, T, ConfiguredNativeSetup)> {
        let (config, admission) = self.setup.start_config(preflight)?;
        Ok((config, admission, ConfiguredNativeSetup(self)))
    }
}

pub struct ConfiguredNativeSetup(NativeSetupStart);

impl ConfiguredNativeSetup {
    pub async fn bind(self) -> io::Result<(TcpListener, SocketAddr, Setup)> {
        let NativeSetupStart { setup, address } = self.0;
        let listener = TcpListener::bind(address).await?;
        let actual = listener.local_addr()?;
        if !matches!(actual, SocketAddr::V4(ip) if ip.ip()==address.ip() && ip.port()!=0
            && (address.port()==0 || address.port()==ip.port()))
        {
            return Err(io::Error::other(
                "Unexpected native setup listener address.",
            ));
        }
        Ok((listener, actual, setup))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, net::Ipv4Addr, os::unix::ffi::OsStrExt, os::unix::fs::PermissionsExt};

    const SETUP: &str = "synthetic-setup-bearer-one-constant";
    const META: &str = "synthetic-meta-bearer-two-constant-";

    #[test]
    fn omitted_and_explicit_port_fields_are_distinct() {
        assert_eq!(
            FixtureSetupPort::from_arg(None).unwrap(),
            FixtureSetupPort(0)
        );
        for (arg, expected) in [("0", 0), ("3333", 3333), ("65535", 65535)] {
            assert_eq!(
                FixtureSetupPort::from_arg(Some(arg.as_ref())).unwrap(),
                FixtureSetupPort(expected)
            );
        }
        for arg in [
            b"".as_slice(),
            b"-1",
            b"65536",
            b"one",
            b"0.0",
            b"\xff",
            b"11\xff",
        ] {
            let error = FixtureSetupPort::from_arg(Some(OsStr::from_bytes(arg))).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(
                error.to_string(),
                "Explicit native setup port must be an integer from 0 through 65535."
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn malformed_explicit_port_cannot_touch_setup_and_valid_start_stays_loopback() {
        let root = tempfile::Builder::new()
            .prefix("relai-owned-setup-start-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap())
            .unwrap();
        let config = root.path().join("config.json");
        let original = serde_json::to_vec(&json!({
            "version":1, "stateDir":root.path(), "telemetry":{"diagnosticsEnabled":false},
        }))
        .unwrap();
        fs::write(&config, &original).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();

        // An otherwise valid fixture with a present malformed ordinal must not
        // acquire a state lock or create a config backup.
        let result = FixtureSetupPort::from_arg(Some(OsStr::from_bytes(b"\xff")))
            .and_then(|port| NativeSetupStart::prepare(root.path(), port, SETUP.into(), META, None))
            .and_then(|start| start.start_config(|_| Ok(())));
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidInput));
        assert_eq!(fs::read(&config).unwrap(), original);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);

        let prepared = NativeSetupStart::prepare(
            root.path(),
            FixtureSetupPort::from_arg(None).unwrap(),
            SETUP.into(),
            META,
            None,
        )
        .unwrap();
        assert_eq!(fs::read(&config).unwrap(), original);
        let (result, _, start) = prepared
            .start_config(|value| {
                if value["version"] == 7 {
                    Ok(())
                } else {
                    Err("Unexpected configuration version.")
                }
            })
            .unwrap();
        assert_eq!(result["version"], 7);
        let (listener, address, _) = start.bind().await.unwrap();
        assert_eq!(listener.local_addr().unwrap(), address);
        assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(address.port(), 0);
        assert_eq!(
            fs::read(root.path().join("config.json.bak")).unwrap(),
            original
        );
    }
}
