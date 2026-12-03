//! Android app processes already run under the package sandbox and seccomp policy.
//! This crate cannot strengthen that policy with its desktop Linux mechanisms.
use super::{SandboxPolicy, SandboxReport};
use std::{io, path::Path};

pub(super) fn apply_worker(
    _policy: &SandboxPolicy,
    _temporary: &Path,
) -> io::Result<SandboxReport> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "worker sandbox restrictions are not supported on Android",
    ))
}
