use relai_rust::{
    config,
    mcp::{MAX_FRAME, dispatch_stdio, error},
    repo_read::ReadGrant,
};
use serde_json::Value;
use std::{
    env,
    error::Error,
    fs,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

#[cfg(unix)]
#[path = "../native_alias_fixture.rs"]
mod native_alias_fixture;

enum Startup {
    Ordinary(Value, Option<ReadGrant>),
    #[cfg(unix)]
    SealedAliases(Value),
}

impl Startup {
    fn dispatch(&self, message: &Value) -> Option<Value> {
        match self {
            Self::Ordinary(config, grant) => dispatch_stdio(message, config, grant.as_ref()),
            #[cfg(unix)]
            Self::SealedAliases(aliases) => {
                // Run the existing handshake/addressing guards with no configured
                // workspace paths or grant. Only replace a successful response's
                // metadata document; never canonicalize a project from this config.
                let mut reply = dispatch_stdio(message, &Value::Null, None)?;
                if message["method"] == "resources/read"
                    && let Some(text) = reply.pointer_mut("/result/contents/0/text")
                {
                    *text = Value::String(format!("{aliases}\n"));
                }
                Some(reply)
            }
        }
    }
}

#[cfg(unix)]
fn sealed_aliases(fixture: &std::path::Path, expected: &std::ffi::OsStr) -> io::Result<Value> {
    use relai_rust::native_config_revision::{ConfigRevision, read_snapshot};
    use serde_json::json;
    use std::{
        ffi::{CString, OsStr},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{ffi::OsStrExt, fs::OpenOptionsExt},
        },
    };

    let invalid = || io::Error::new(io::ErrorKind::InvalidData, native_alias_fixture::INVALID);
    let expected = ConfigRevision::parse(expected)?;
    if ["RELAI_PREVIEW_READ_WORKSPACE", "RELAI_PREVIEW_READ_PATHS"]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        return Err(invalid());
    }
    // SAFETY: geteuid takes no arguments and has no memory preconditions.
    let owner = unsafe { libc::geteuid() };
    let snapshot = read_snapshot(
        fixture,
        owner,
        |path| {
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
        },
        |root, name: &OsStr| {
            let name = CString::new(name.as_bytes()).map_err(|_| invalid())?;
            // SAFETY: The validated directory descriptor is borrowed and name is
            // NUL-terminated. The read-only flags do not require a mode argument.
            let fd = unsafe {
                libc::openat(
                    root.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
                )
            };
            if fd < 0 {
                return Err(invalid());
            }
            // SAFETY: openat returned a new owned descriptor.
            Ok(unsafe { fs::File::from_raw_fd(fd) })
        },
    )?;
    let bytes = snapshot.verify(&expected)?;
    let mut names = native_alias_fixture::validated_aliases(&bytes)?;
    relai_rust::workspace::alias_sort(&mut names);
    let entries: Vec<_> = names
        .into_iter()
        .map(|alias| {
            // The established native workspace frame requires an absolute path
            // string. This is a fixed non-authoritative label, never opened.
            json!({"alias":alias,"path":"/fixture-alias-only"})
        })
        .collect();
    Ok(json!({"ok":true,"count":entries.len(),"workspaces":entries,
        "metadataOnly":true,"workspaceIdentityVerified":false}))
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let fixture = PathBuf::from(
        args.next()
            .ok_or("Usage: relai-rust-stdio-preview <config.json>")?,
    );
    let startup = match args.next() {
        None => {
            let home = env::home_dir().ok_or("Cannot determine home directory")?;
            let cfg = config::normalize(
                &serde_json::from_reader(fs::File::open(fixture)?)?,
                &home,
                &env::current_dir()?,
            )?;
            let grant = ReadGrant::from_environment(&cfg)?;
            Startup::Ordinary(cfg, grant)
        }
        #[cfg(unix)]
        Some(flag) if flag == "--verify-fixture-config-sha256" => {
            let expected = args
                .next()
                .filter(|_| args.next().is_none())
                .ok_or("Explicit sealed fixture revision is required.")?;
            Startup::SealedAliases(sealed_aliases(&fixture, &expected)?)
        }
        Some(_) => return Err("Unexpected argument.".into()),
    };
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut frame = Vec::new();
    loop {
        frame.clear();
        if (&mut input)
            .take(MAX_FRAME + 1)
            .read_until(b'\n', &mut frame)?
            == 0
        {
            break;
        }
        if frame.len() as u64 > MAX_FRAME {
            writeln!(
                output,
                "{}",
                error(
                    &Value::Null,
                    -32600,
                    "Request exceeds preview frame limit.",
                    None
                )
            )?;
            output.flush()?;
            break;
        }
        if frame.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let response = match serde_json::from_slice(&frame) {
            Ok(message) => startup.dispatch(&message),
            Err(_) => Some(error(&Value::Null, -32700, "Parse error", None)),
        };
        if let Some(response) = response {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
