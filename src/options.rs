//! Command-line options.
//!
//! The daemon starts the driver with the `args` or `command` array of its agent
//! entry in `~/.config/ruvi/config.toml`, so these flags are where the driver's
//! settings live. Every flag has a documented default (README, `--help`).

use std::ffi::OsString;
use std::fmt;

use crate::hook;
use crate::sign_in::Step;

/// Default Antigravity CLI executable, looked up on `PATH`.
pub const DEFAULT_AGY: &str = "agy";
/// Default provider id reported in quota events.
pub const DEFAULT_PROVIDER_ID: &str = "antigravity";

/// Usage text printed by `--help`.
pub const USAGE: &str = "\
ruvi-harness-antigravity-driver: runs the unmodified Antigravity CLI for ruvi-harnessd,
with its own tools refused.

Speaks the ruvi-harness-driver v1 protocol on stdin/stdout. Started by ruvi-harnessd
from [plugin.ruvi-harness.config.agents.<id>] in ~/.config/ruvi/config.toml.

Options:
  --agy <path>         Antigravity CLI executable (default: agy, from PATH)
  --provider-id <id>   Provider id in quota events (default: antigravity)
  --print-settings     Print the settings.json the agent's home needs
  --print-hooks        Print the hooks.json the agent's home needs
  -h, --help           Print this help
  -V, --version        Print the version

`sign-in status`, `sign-in start` and `sign-in end`, after the options, check, start and
end the login of the agents. `sign-in start-code` starts it with a code that the user
pastes, one line on its input. The harness runs them.

`hook` as the only argument is how Antigravity calls the driver before each tool.
";

/// Parsed driver settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Antigravity CLI executable.
    pub agy: OsString,
    /// Provider id reported in quota events.
    pub provider_id: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            agy: OsString::from(DEFAULT_AGY),
            provider_id: DEFAULT_PROVIDER_ID.to_owned(),
        }
    }
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Serve the driver protocol.
    Run(Options),
    /// Check, start or end the agents' own login.
    SignIn(Options, Step),
    /// Answer one hook event.
    Hook,
    /// Print the settings file.
    PrintSettings,
    /// Print the hooks file.
    PrintHooks,
    /// Print help.
    Help,
    /// Print the version.
    Version,
}

/// A command line the driver cannot use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (see --help)", self.0)
    }
}

/// Parses the arguments after the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, UsageError> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let name = arg.to_string_lossy().into_owned();
        match name.as_str() {
            hook::COMMAND => return Ok(Command::Hook),
            "--print-settings" => return Ok(Command::PrintSettings),
            "--print-hooks" => return Ok(Command::PrintHooks),
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "sign-in" => {
                let step = step(&value(&name, args.next())?.to_string_lossy())?;
                return match args.next() {
                    None => Ok(Command::SignIn(options, step)),
                    Some(_) => Err(UsageError("`sign-in` goes last".into())),
                };
            }
            "--agy" => options.agy = value(&name, args.next())?,
            "--provider-id" => {
                options.provider_id = value(&name, args.next())?
                    .into_string()
                    .map_err(|_| UsageError(format!("{name} must be valid UTF-8")))?;
            }
            other => return Err(UsageError(format!("unknown argument `{other}`"))),
        }
    }
    Ok(Command::Run(options))
}

fn step(name: &str) -> Result<Step, UsageError> {
    match name {
        "status" => Ok(Step::Status),
        "start" => Ok(Step::Start),
        "start-code" => Ok(Step::StartCode),
        "end" => Ok(Step::End),
        other => Err(UsageError(format!("unknown sign-in step `{other}`"))),
    }
}

fn value(flag: &str, next: Option<OsString>) -> Result<OsString, UsageError> {
    match next {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(UsageError(format!("{flag} needs a value"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn flags_override_defaults() {
        assert_eq!(parse(args(&[])), Ok(Command::Run(Options::default())));
        assert_eq!(
            parse(args(&["--agy", "/opt/agy", "--provider-id", "work"])),
            Ok(Command::Run(Options {
                agy: OsString::from("/opt/agy"),
                provider_id: "work".into(),
            }))
        );
        assert_eq!(parse(args(&["hook"])), Ok(Command::Hook));
    }

    /// No option may loosen what Antigravity is allowed to do.
    #[test]
    fn refuses_unknown_and_empty_options() {
        assert!(parse(args(&["--dangerously-skip-permissions"])).is_err());
        assert!(parse(args(&["--agy"])).is_err());
        assert!(parse(args(&["--agy", ""])).is_err());
    }
}
