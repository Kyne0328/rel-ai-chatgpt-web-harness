//! Normal service transport on an owner-selected local stdio channel.
use relai_rust::{config, mcp, repo_read::ReadGrant};
use serde_json::Value;
use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::Path,
};

pub fn load_config_and_read_grant(
    path: &Path,
) -> Result<(Value, Option<ReadGrant>), Box<dyn std::error::Error>> {
    if !path.is_absolute() {
        return Err("The explicit configuration path must be absolute".into());
    }
    let file = std::fs::File::open(path)?;
    let data: Value = serde_json::from_reader(file.take(mcp::MAX_FRAME))?;
    let cfg = config::normalize(
        &data,
        &env::home_dir().ok_or("Home directory unavailable")?,
        &env::current_dir()?,
    )?;
    let labels = |name| -> Result<Option<Vec<String>>, Box<dyn std::error::Error>> {
        match env::var(name) {
            Ok(value) if value.len() <= 200_000 => Ok(Some(serde_json::from_str(&value)?)),
            Err(env::VarError::NotPresent) => Ok(None),
            _ => Err("Invalid explicit Read grant parameter.".into()),
        }
    };
    let exact_files = labels("REL_AI_MCP_READ_PATHS")?;
    let exact_dirs = labels("REL_AI_MCP_READ_DIRECTORIES")?;
    let grant = match (env::var("REL_AI_MCP_READ_WORKSPACE"), exact_files, exact_dirs) {
        (Ok(alias), files, dirs) if files.is_some() || dirs.is_some() => {
            Some(ReadGrant::new_for_local_stdio(&cfg, &alias, files.unwrap_or_default(), dirs.unwrap_or_default())?)
        }
        (Err(env::VarError::NotPresent), None, None) => None,
        _ => return Err("Provide an owner-selected workspace and exact Read file or directory labels, or neither.".into()),
    };
    Ok((cfg, grant))
}

pub fn run(
    path: &Path,
    work_paths: Option<(&Path, &Path)>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (cfg, grant) = load_config_and_read_grant(path)?;
    let mut work = if let Some((source, destination)) = work_paths {
        if grant.is_some() {
            return Err("Work-only stdio cannot use a file read grant.".into());
        }
        let copy = relai_rust::released_work_session::OwnedWorkCopy::create_from_closed(
            source,
            destination,
        )
        .map_err(|fault| fault.code())?;
        Some(
            relai_rust::released_work_session::StdioWork::attach(&copy)
                .map_err(|fault| fault.code())?,
        )
    } else {
        None
    };
    // Coincident transport metadata cannot grant this capability: it lives
    // only on the owner-selected file-grant stdio loop, never an HTTP grant.
    let mut file_resources = mcp::StdioFileResources::new(grant.as_ref());
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let ordinary = work.is_none();
    serve_stdio_frames(
        &mut input,
        &mut output,
        ordinary,
        |frame| match serde_json::from_slice::<Value>(frame) {
            Ok(message) => match &mut work {
                Some(work) => mcp::dispatch_work_stdio(&message, work),
                None => file_resources.dispatch(&message, &cfg),
            },
            Err(_) => Some(mcp::error(&Value::Null, -32700, "Parse error", None)),
        },
    )
}

fn serve_stdio_frames(
    input: &mut impl BufRead,
    output: &mut impl Write,
    ordinary: bool,
    mut dispatch: impl FnMut(&[u8]) -> Option<Value>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut frame = Vec::new();
    while read_stdio_frame(input, &mut frame, ordinary)? {
        // Ordinary NDJSON clients may separate messages with blank LF/CRLF
        // lines. The tagged stdio transport emits no JSON-RPC reply to those.
        // read_stdio_frame has already checked the maximum frame length.
        if ordinary && frame.iter().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) {
            continue;
        }
        if let Some(reply) = dispatch(&frame)
            && !write_stdio_reply(output, &reply, ordinary)?
        {
            // The ordinary peer has closed its read end. Drop this connection
            // immediately; don't dispatch any more buffered requests.
            return Ok(());
        }
    }
    Ok(())
}

fn write_stdio_reply(
    output: &mut impl Write,
    reply: &Value,
    ordinary: bool,
) -> Result<bool, Box<dyn std::error::Error>> {
    if let Err(error) = serde_json::to_writer(&mut *output, reply) {
        if ordinary && error.io_error_kind() == Some(io::ErrorKind::BrokenPipe) {
            return Ok(false);
        }
        return Err(error.into());
    }
    if let Err(error) = output.write_all(b"\n").and_then(|()| output.flush()) {
        if ordinary && error.kind() == io::ErrorKind::BrokenPipe {
            return Ok(false);
        }
        return Err(error.into());
    }
    Ok(true)
}

fn read_stdio_frame(
    input: &mut impl BufRead,
    frame: &mut Vec<u8>,
    require_delimiter: bool,
) -> io::Result<bool> {
    frame.clear();
    let size = input.take(mcp::MAX_FRAME + 1).read_until(b'\n', frame)?;
    if size as u64 > mcp::MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MCP frame exceeds one MiB",
        ));
    }
    // The normal MCP stdio channel is newline delimited, not EOF delimited.
    // A valid JSON object in the final incomplete frame never reaches dispatch.
    // The separate Work attachment retains its existing framing contract.
    if size == 0 || (require_delimiter && !frame.ends_with(b"\n")) {
        frame.clear();
        return Ok(false);
    }
    Ok(true)
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn ordinary_stdio_drains_lf_and_crlf_then_discards_valid_json_tail() {
        let mut reader = Cursor::new(b"{}\n{ \r}\r\n{}");
        let mut frame = Vec::new();
        assert!(read_stdio_frame(&mut reader, &mut frame, true).unwrap());
        assert_eq!(frame, b"{}\n");
        assert!(read_stdio_frame(&mut reader, &mut frame, true).unwrap());
        assert_eq!(frame, b"{ \r}\r\n");
        assert!(!read_stdio_frame(&mut reader, &mut frame, true).unwrap());
        assert!(frame.is_empty());
        assert!(!read_stdio_frame(&mut reader, &mut frame, true).unwrap());
    }

    #[test]
    fn existing_bound_is_checked_before_eof_and_work_behavior_is_not_changed() {
        let mut frame = Vec::new();
        let mut prior_work = Cursor::new(b"{}");
        assert!(read_stdio_frame(&mut prior_work, &mut frame, false).unwrap());
        assert_eq!(frame, b"{}");
        assert!(!read_stdio_frame(&mut prior_work, &mut frame, false).unwrap());

        let mut capped = vec![b' '; mcp::MAX_FRAME as usize];
        *capped.last_mut().unwrap() = b'\n';
        assert!(read_stdio_frame(&mut Cursor::new(&capped), &mut frame, true).unwrap());
        assert_eq!(frame.len() as u64, mcp::MAX_FRAME);
        capped.push(b' ');
        capped.fill(b' ');
        for require_delimiter in [false, true] {
            let err = read_stdio_frame(&mut Cursor::new(&capped), &mut frame, require_delimiter)
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert_eq!(err.to_string(), "MCP frame exceeds one MiB");
        }
    }

    enum FaultAt {
        Body,
        Delimiter,
        Flush,
    }

    struct ReplyFault {
        stage: FaultAt,
        kind: io::ErrorKind,
    }

    impl Write for ReplyFault {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let delimiter = bytes == b"\n";
            if (delimiter && matches!(self.stage, FaultAt::Delimiter))
                || (!delimiter && matches!(self.stage, FaultAt::Body))
            {
                Err(self.kind.into())
            } else {
                Ok(bytes.len())
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            if matches!(self.stage, FaultAt::Flush) {
                Err(self.kind.into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn ordinary_broken_output_stops_before_next_buffered_dispatch() {
        for stage in [FaultAt::Body, FaultAt::Delimiter, FaultAt::Flush] {
            let mut reader = Cursor::new(b"{}\n{}\n");
            let mut writer = ReplyFault {
                stage,
                kind: io::ErrorKind::BrokenPipe,
            };
            let mut calls = 0;
            serve_stdio_frames(&mut reader, &mut writer, true, |_| {
                calls += 1;
                Some(Value::Null)
            })
            .unwrap();
            assert_eq!(calls, 1);
            assert_eq!(reader.position(), 3);
        }
    }

    #[test]
    fn real_output_failures_and_all_work_output_errors_still_propagate() {
        for (ordinary, kind) in [
            (true, io::ErrorKind::WriteZero),
            (true, io::ErrorKind::PermissionDenied),
            (false, io::ErrorKind::BrokenPipe),
        ] {
            for stage in [FaultAt::Body, FaultAt::Delimiter, FaultAt::Flush] {
                let mut writer = ReplyFault { stage, kind };
                let error =
                    serve_stdio_frames(&mut Cursor::new(b"{}\n"), &mut writer, ordinary, |_| {
                        Some(Value::Null)
                    })
                    .unwrap_err();
                let actual = error
                    .downcast_ref::<io::Error>()
                    .map(io::Error::kind)
                    .or_else(|| error.downcast_ref::<serde_json::Error>()?.io_error_kind());
                assert_eq!(actual, Some(kind));
            }
        }
    }

    #[test]
    fn ordinary_read_error_is_not_clean_output_disconnect() {
        struct BadInput;
        impl Read for BadInput {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        impl BufRead for BadInput {
            fn fill_buf(&mut self) -> io::Result<&[u8]> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn consume(&mut self, _: usize) {}
        }
        let error = serve_stdio_frames(&mut BadInput, &mut Vec::new(), true, |_| {
            panic!("read failure must not dispatch")
        })
        .unwrap_err();
        assert_eq!(
            error.downcast::<io::Error>().unwrap().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn only_ordinary_blank_json_whitespace_is_skipped_after_the_frame_bound() {
        for ordinary in [true, false] {
            let mut received = Vec::new();
            let mut replies = Vec::new();
            serve_stdio_frames(
                &mut Cursor::new(b"\n \t\r\n{bad}\n\x0b\n{}\n"),
                &mut replies,
                ordinary,
                |frame| {
                    received.push(frame.to_vec());
                    Some(Value::Null)
                },
            )
            .unwrap();
            let mut expected: Vec<Vec<u8>> = vec![];
            if !ordinary {
                expected.extend([b"\n".to_vec(), b" \t\r\n".to_vec()]);
            }
            expected.extend([b"{bad}\n".to_vec(), b"\x0b\n".to_vec(), b"{}\n".to_vec()]);
            assert_eq!(received, expected);
            assert_eq!(replies, b"null\n".repeat(expected.len()));
        }
        let mut oversized_blank = vec![b' '; mcp::MAX_FRAME as usize];
        oversized_blank.push(b'\n');
        let error = serve_stdio_frames(
            &mut Cursor::new(oversized_blank), &mut Vec::new(), true, |_| {
                panic!("oversized whitespace must not dispatch")
            },
        )
        .unwrap_err();
        assert_eq!(error.downcast::<io::Error>().unwrap().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn ordinary_drains_complete_frames_without_replying_to_notification() {
        let mut output = Vec::new();
        let mut received = Vec::new();
        serve_stdio_frames(
            &mut Cursor::new(b"1\n2\r\n3\n4"),
            &mut output,
            true,
            |frame| {
                let n: u64 = serde_json::from_slice(frame).unwrap();
                received.push(n);
                (n != 2).then(|| Value::from(n))
            },
        )
        .unwrap();
        assert_eq!(received, [1, 2, 3]);
        assert_eq!(output, b"1\n3\n");
    }
}
