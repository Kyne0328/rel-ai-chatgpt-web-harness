//! Terminal adapter shared by the two owner-operated configuration CLIs.
//! Configuration observation remains in the canonical config domain.

#[cfg(any(unix, windows))]
mod config_doctor;
#[cfg(any(unix, windows))]
mod config_doctor_args;

#[cfg(any(unix, windows))]
pub use config_doctor::run as run_doctor;
