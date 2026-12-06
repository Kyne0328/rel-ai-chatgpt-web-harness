//! Standalone local service usage. No environment, filesystem or runtime input.
use std::{
    ffi::OsString,
    io::{self, Write},
};

pub(super) fn help_requested(args: &[OsString]) -> bool {
    matches!(args, [only] if only == "--help" || only == "-h")
}

pub(super) fn print_help(out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "Rel.AI MCP local service\n\nUsage:")?;
    writeln!(
        out,
        "  relai-service --public <absolute-release-assets-dir> --port <0..65535>"
    )?;
    #[cfg(target_os = "linux")]
    writeln!(out, "  relai-service --stdio --config <absolute-config>")?;
    writeln!(
        out,
        "  relai-service --help\n\nThe ordinary HTTP Dashboard binds only to 127.0.0.1; port 0 selects a local ephemeral port.\nThis Dashboard invocation does not enable MCP. For normal desktop use, start Rel.AI MCP.\n-h is an alias for --help. Help must be used on its own and does not start the service."
    )?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(args: &[&str]) -> Vec<OsString> {
        args.iter().copied().map(OsString::from).collect()
    }

    #[test]
    fn only_exact_standalone_help_preempts_normal_startup() {
        for spec in [["--help"], ["-h"]] {
            assert!(help_requested(&arguments(&spec)));
        }
        for spec in [
            &[][..],
            &["--version"][..],
            &["--version", "--help"],
            &["--help", "--port", "0"],
            &["--public", "--help", "--port", "0"],
            &["--stdio", "--config", "--help"],
            &["--help", "--managed"],
            &["--help=1"],
            &["--", "--help"],
            &["--build-info"],
        ] {
            assert!(!help_requested(&arguments(spec)));
        }
    }

    #[test]
    fn help_documents_only_existing_public_local_invocations() {
        let mut out = Vec::new();
        print_help(&mut out).unwrap();
        let text = std::str::from_utf8(&out).unwrap();
        assert!(text.contains("relai-service --public"));
        assert!(text.contains("relai-service --help"));
        assert!(text.contains("does not enable MCP"));
        assert_eq!(
            text.contains("relai-service --stdio"),
            cfg!(target_os = "linux")
        );
        for not_documented in [
            "--managed",
            "--mcp-config",
            "--token",
            "--allow-no-auth",
            "--host",
            "--build-info",
            "--version",
        ] {
            assert!(!text.contains(not_documented));
        }
    }
}
