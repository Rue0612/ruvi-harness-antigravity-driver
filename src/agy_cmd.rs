//! Command lines for the unmodified Antigravity CLI, and where it runs.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::options::Options;

/// `agy acp`: Antigravity's own server for editors.
const ACP_ARGS: &[&str] = &["acp", "--disable-telemetry"];
/// Environment of every run.
const ENV: &[(&str, &str)] = &[
    // The version the driver checked is the one that keeps running.
    ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
    // The login is a file the harness lends, never a keyring's entry.
    ("AGY_ACP_FORCE_FILE_STORAGE", "1"),
    ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1"),
];
/// Oldest Antigravity CLI the driver starts: the one its rules were read from.
pub const MIN_VERSION: [u64; 3] = [1, 6, 4];
/// Empty directory Antigravity works in, inside the temporary directory.
const EMPTY_DIR: &str = "ruvi-antigravity-empty";
/// What marks the root of a repository.
const REPOSITORY_MARKS: &[&str] = &[".git", ".jj"];

/// Builds the piped `agy acp` command. Antigravity's stderr goes to the
/// driver's, which the daemon writes to the agent log.
#[must_use]
pub fn acp(options: &Options, cwd: &Path) -> Command {
    let mut cmd = base(options, cwd);
    cmd.args(ACP_ARGS).stdin(Stdio::piped());
    cmd
}

/// Builds the `agy --version` command.
#[must_use]
pub fn version(options: &Options, cwd: &Path) -> Command {
    let mut cmd = base(options, cwd);
    cmd.arg("--version").stdin(Stdio::null());
    cmd
}

/// Builds the `agy models` command.
#[must_use]
pub fn models(options: &Options, cwd: &Path) -> Command {
    let mut cmd = base(options, cwd);
    cmd.arg("models").stdin(Stdio::null());
    cmd
}

/// Builds the command `agy login` and its flags go on, run in `cwd`.
#[must_use]
pub fn login(options: &Options, cwd: &Path) -> Command {
    base(options, cwd)
}

fn base(options: &Options, cwd: &Path) -> Command {
    let mut cmd = Command::new(&options.agy);
    cmd.current_dir(cwd)
        .envs(ENV.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    cmd
}

/// Whether the output of `agy --version` names a release from [`MIN_VERSION`]
/// on. Only one plain `x.y.z` counts.
#[must_use]
pub fn is_supported(output: &str) -> bool {
    let mut versions = output.split_whitespace().filter_map(parse_version);
    match (versions.next(), versions.next()) {
        (Some(version), None) => version >= MIN_VERSION,
        _ => false,
    }
}

fn parse_version(word: &str) -> Option<[u64; 3]> {
    let parts: Vec<u64> = word
        .strip_prefix('v')
        .unwrap_or(word)
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The empty directory Antigravity opens.
///
/// It runs commands a repository names in `.agents/`, without asking, so it is
/// never told where the worktree is.
///
/// # Errors
/// The directory can't be used, isn't empty or is inside a repository.
pub fn empty_dir(parent: &Path) -> Result<PathBuf, String> {
    let dir = parent.join(EMPTY_DIR);
    let fail = |reason: &str| Err(format!("{}: {reason}", dir.display()));
    if let Err(err) = fs::create_dir(&dir)
        && err.kind() != io::ErrorKind::AlreadyExists
    {
        return fail(&err.to_string());
    }
    match fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return fail("not a directory"),
        Err(err) => return fail(&err.to_string()),
    }
    let mut entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) => return fail(&err.to_string()),
    };
    if entries.next().is_some() {
        return fail("must be empty");
    }
    let in_repository = dir.ancestors().any(|dir| {
        REPOSITORY_MARKS
            .iter()
            .any(|mark| fs::symlink_metadata(dir.join(mark)).is_ok())
    });
    if in_repository {
        return fail("must be outside any repository");
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_skips_permissions() {
        let cmd = acp(&Options::default(), Path::new("/"));
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["acp", "--disable-telemetry"]);
    }

    #[test]
    fn only_a_known_new_enough_version_is_supported() {
        for ok in ["1.6.4", "agy 1.6.4\n", "v1.7.0", "2.0.0"] {
            assert!(is_supported(ok), "{ok}");
        }
        for bad in [
            "1.6.3",
            "0.9.9",
            "",
            "agy",
            "1.6",
            "1.6.4-beta",
            "1.6.4 1.5.0",
        ] {
            assert!(!is_supported(bad), "{bad}");
        }
    }

    #[test]
    fn the_directory_must_be_empty_and_outside_a_repository() {
        let parent =
            std::env::temp_dir().join(format!("ruvi-antigravity-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&parent);
        fs::create_dir_all(&parent).unwrap();
        let dir = empty_dir(&parent).unwrap();
        assert_eq!(empty_dir(&parent), Ok(dir.clone()));

        fs::create_dir(dir.join(".agents")).unwrap();
        assert!(empty_dir(&parent).unwrap_err().contains("must be empty"));
        fs::remove_dir(dir.join(".agents")).unwrap();

        fs::create_dir(parent.join(".git")).unwrap();
        assert!(empty_dir(&parent).unwrap_err().contains("repository"));
        fs::remove_dir(parent.join(".git")).unwrap();

        fs::remove_dir(&dir).unwrap();
        fs::write(&dir, "").unwrap();
        assert!(empty_dir(&parent).unwrap_err().contains("not a directory"));
        fs::remove_dir_all(parent).unwrap();
    }
}
