use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

/// How to start a worker: a program, arguments placed before the worker's own
/// arguments, and environment changes.
///
/// Launchers must replace themselves with the worker, or retain the inherited
/// descriptors and process group for their entire lifetime. Otherwise process
/// death detection and deadline termination cannot supervise the worker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerCommand {
    program: PathBuf,
    prefix: Vec<OsString>,
    env: Vec<(OsString, Option<OsString>)>,
}

impl WorkerCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            prefix: Vec::new(),
            env: Vec::new(),
        }
    }

    pub fn prefix_arg(mut self, arg: impl Into<OsString>) -> Self {
        self.prefix.push(arg.into());
        self
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.set_env(key.into(), Some(value.into()));
        self
    }

    pub fn env_remove(mut self, key: impl Into<OsString>) -> Self {
        self.set_env(key.into(), None);
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub(crate) fn prefix(&self) -> &[OsString] {
        &self.prefix
    }

    pub(crate) fn environment(&self) -> &[(OsString, Option<OsString>)] {
        &self.env
    }

    fn set_env(&mut self, key: OsString, value: Option<OsString>) {
        if let Some(entry) = self.env.iter_mut().find(|entry| entry.0 == key) {
            entry.1 = value;
        } else {
            self.env.push((key, value));
        }
    }
}

impl From<PathBuf> for WorkerCommand {
    fn from(program: PathBuf) -> Self {
        Self::new(program)
    }
}

impl From<&Path> for WorkerCommand {
    fn from(program: &Path) -> Self {
        Self::new(program)
    }
}

impl From<&OsStr> for WorkerCommand {
    fn from(program: &OsStr) -> Self {
        Self::new(program)
    }
}

impl From<&str> for WorkerCommand {
    fn from(program: &str) -> Self {
        Self::new(program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders_preserve_order_and_replace_environment_keys() {
        let command = WorkerCommand::new("launcher")
            .prefix_arg("--first")
            .prefix_arg("worker")
            .env("CHECK", "old")
            .env_remove("REMOVE")
            .env("CHECK", "new");
        assert_eq!(command.program(), Path::new("launcher"));
        assert_eq!(command.prefix(), ["--first", "worker"]);
        assert_eq!(
            command.environment(),
            [
                (OsString::from("CHECK"), Some(OsString::from("new"))),
                (OsString::from("REMOVE"), None),
            ]
        );
        assert_eq!(
            WorkerCommand::from(Path::new("plain")),
            WorkerCommand::new("plain")
        );
    }
}
