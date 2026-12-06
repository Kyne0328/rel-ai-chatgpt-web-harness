//! Closed release CLI dispatch: no default call to the developer settings CLI.
use std::ffi::OsString;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Command<'a> {
    Help,
    Doctor(&'a [OsString]),
    Invalid,
}

pub(super) fn parse(args: &[OsString]) -> Command<'_> {
    match args {
        [] => Command::Help,
        [only] if only == "--help" || only == "-h" => Command::Help,
        [command, rest @ ..] if command == "doctor" => Command::Doctor(rest),
        _ => Command::Invalid,
    }
}
