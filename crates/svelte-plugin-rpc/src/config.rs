use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// Process configuration for an external Svelte plugin.
///
/// Arguments and environment values use platform-native strings so Unicode
/// paths and arguments work consistently on Windows and Unix.
#[derive(Clone, Debug)]
pub struct PluginConfig {
    program: OsString,
    args: Vec<OsString>,
    env_changes: Vec<EnvChange>,
    current_dir: Option<PathBuf>,
    shutdown_timeout: Duration,
}

#[derive(Clone, Debug)]
enum EnvChange {
    Set(OsString, OsString),
    Remove(OsString),
}

impl PluginConfig {
    /// Configure a plugin executable. No shell is involved when it is spawned.
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env_changes: Vec::new(),
            current_dir: None,
            shutdown_timeout: Duration::from_secs(2),
        }
    }

    /// Append one command-line argument.
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Append command-line arguments in iteration order.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Set an environment variable for the child process.
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env_changes
            .push(EnvChange::Set(key.into(), value.into()));
        self
    }

    /// Set several environment variables in iteration order.
    pub fn envs<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<OsString>,
        V: Into<OsString>,
    {
        self.env_changes.extend(
            vars.into_iter()
                .map(|(key, value)| EnvChange::Set(key.into(), value.into())),
        );
        self
    }

    /// Remove an environment variable from the child process.
    pub fn env_remove(mut self, key: impl Into<OsString>) -> Self {
        self.env_changes.push(EnvChange::Remove(key.into()));
        self
    }

    /// Set the child process working directory.
    pub fn current_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.current_dir = Some(dir.into());
        self
    }

    /// Set how long shutdown waits for graceful EOF handling before killing the
    /// child. The default is two seconds.
    pub fn shutdown_timeout(mut self, timeout: Duration) -> Self {
        self.shutdown_timeout = timeout;
        self
    }

    pub fn program(&self) -> &OsStr {
        &self.program
    }

    pub fn arguments(&self) -> &[OsString] {
        &self.args
    }

    pub fn shutdown_timeout_value(&self) -> Duration {
        self.shutdown_timeout
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args);
        for change in &self.env_changes {
            match change {
                EnvChange::Set(key, value) => {
                    command.env(key, value);
                }
                EnvChange::Remove(key) => {
                    command.env_remove(key);
                }
            }
        }
        if let Some(dir) = &self.current_dir {
            command.current_dir(dir);
        }
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        command
    }
}
