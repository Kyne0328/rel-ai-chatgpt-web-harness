//! Terminal adapter shared by the two owner-operated configuration CLIs.
//! Configuration observation remains in the canonical config domain.

#[cfg(unix)]
mod config_doctor;
#[cfg(unix)]
mod config_doctor_args;

#[cfg(unix)]
pub use config_doctor::run as run_doctor;
