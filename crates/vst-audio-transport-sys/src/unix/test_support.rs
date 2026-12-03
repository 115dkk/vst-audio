#![allow(unsafe_code)]

//! Direct Unix process probes used by integration-test fixtures.

use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessState {
    Exists,
    Missing,
    PermissionDenied,
}

fn checked_pid(pid: u32) -> io::Result<libc::pid_t> {
    let pid = libc::pid_t::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "PID does not fit pid_t"))?;
    if pid <= 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "test fixture requires a PID greater than one",
        ));
    }
    Ok(pid)
}

pub fn process_state(pid: u32) -> io::Result<ProcessState> {
    let pid = checked_pid(pid)?;
    // SAFETY: a positive PID names one process, signal zero has no side effects,
    // and kill validates whether the caller may address that PID.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return Ok(ProcessState::Exists);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(ProcessState::Missing),
        Some(libc::EPERM) => Ok(ProcessState::PermissionDenied),
        _ => Err(error),
    }
}

/// Sends `SIGKILL` to one positive PID. `Ok(false)` means it disappeared before
/// the signal; every other inspection or signalling failure is returned.
pub fn kill_process(pid: u32) -> io::Result<bool> {
    let pid = checked_pid(pid)?;
    // SAFETY: a positive PID addresses one process and SIGKILL has no pointer or
    // lifetime preconditions. This test helper intentionally terminates it.
    if unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(false)
    } else {
        Err(error)
    }
}
