//! No config, environment, descriptor or application access at argument dispatch.
use std::{ffi::OsString, os::unix::ffi::OsStrExt};

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Doctor {
    Help,
    Check,
    FixRefused,
    Invalid,
}

pub(super) fn doctor(args: &[OsString]) -> Doctor {
    let mut literal = false;
    let mut positional = false;
    for arg in args {
        match (literal, arg.as_bytes()) {
            (false, b"-h" | b"--help") => return Doctor::Help,
            (false, b"--") => literal = true,
            (false, b"--fix") => return Doctor::FixRefused,
            (false, value) if value.len() > 1 && value.starts_with(b"-") => return Doctor::Invalid,
            _ if positional => return Doctor::Invalid,
            _ => positional = true,
        }
    }
    Doctor::Check
}
