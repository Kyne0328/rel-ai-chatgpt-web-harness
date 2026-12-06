//! Portable meaning of the existing managed stdin monitor.
//! No received bytes are commands, readiness or authorization.
use std::io::{self, Read};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ParentEnd {
    Eof,
    InputFailed,
    MonitorLost,
}

impl ParentEnd {
    pub(crate) fn from_monitor(message: Option<Self>) -> Self {
        message.unwrap_or(Self::MonitorLost)
    }

    pub(crate) fn confirm_eof(self) -> Result<(), &'static str> {
        match self {
            Self::Eof => Ok(()),
            Self::InputFailed => Err("Managed parent input failed before EOF was confirmed."),
            Self::MonitorLost => {
                Err("Managed parent input monitoring ended without confirmed EOF.")
            }
        }
    }
}

pub(crate) fn observe(mut input: impl Read) -> ParentEnd {
    match io::copy(&mut input, &mut io::sink()) {
        Ok(_) => ParentEnd::Eof,
        Err(_) => ParentEnd::InputFailed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Input {
        state: u8,
        end_with_error: bool,
    }
    impl Read for Input {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.state += 1;
            match self.state {
                1 => Err(io::Error::from(io::ErrorKind::Interrupted)),
                2 => {
                    bytes[0] = b'x';
                    Ok(1)
                }
                3 if self.end_with_error => Err(io::Error::other("private fixture detail")),
                3 => Ok(0),
                _ => panic!("must observe exactly one terminal outcome"),
            }
        }
    }

    #[test]
    fn only_a_successful_zero_read_establishes_eof_after_inert_input() {
        for (end_with_error, expected) in [(false, ParentEnd::Eof), (true, ParentEnd::InputFailed)]
        {
            let observed = observe(Input {
                state: 0,
                end_with_error,
            });
            assert_eq!(observed, expected);
            assert_eq!(observed.confirm_eof().is_ok(), !end_with_error);
        }
        assert_eq!(observe(io::empty()).confirm_eof(), Ok(()));
    }

    #[test]
    fn lost_monitor_and_io_failure_never_publish_a_clean_result() {
        assert_eq!(ParentEnd::from_monitor(None), ParentEnd::MonitorLost);
        assert_eq!(
            ParentEnd::from_monitor(None).confirm_eof(),
            Err("Managed parent input monitoring ended without confirmed EOF.")
        );
        assert_eq!(
            ParentEnd::from_monitor(Some(ParentEnd::InputFailed)).confirm_eof(),
            Err("Managed parent input failed before EOF was confirmed.")
        );
        assert_eq!(
            ParentEnd::from_monitor(Some(ParentEnd::Eof)).confirm_eof(),
            Ok(())
        );
    }
}
