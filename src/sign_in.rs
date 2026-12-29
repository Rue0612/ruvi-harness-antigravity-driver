//! `sign-in`: starts, checks and ends the login of the agents, always through
//! the unmodified Antigravity CLI. The driver never reads the login itself.
//!
//! `ruvi-harnessd` runs it in a sandbox of its own, never in an agent's, with
//! [`DIR_ENV`] at the directory where that login is kept. Each line on stdout
//! is one [`Report`]. An agent sees that directory read-only, and finds the
//! login where [`lend`] links it.

use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::home::DATA_DIR;
use crate::options::Options;
use crate::sign_in_run::{DIR_MODE, Home, Run};

/// Variable that names the directory of the login.
pub const DIR_ENV: &str = "AGY_LOGIN_DIR";
/// The file that signs in, as `agy login` names it.
pub const FILE: &str = "antigravity-oauth-token-unified";
/// The empty file `agy` wants beside [`FILE`] before it reads it.
pub const MARK: &str = "antigravity-oauth-token-unified-session";
/// Where the harness links the login in an agent's home, beside `.gemini`'s
/// other folders, because the agent may write Antigravity's own.
pub const LENT_DIR: &str = ".gemini/agy-login";
/// What the sign-in page starts with. No other address is passed on.
const PAGE_START: &str = "https://accounts.google.com/";
/// How `agy` asks which plan to use, up to how many there are.
const PLAN_QUESTION: &str = "Enter plan number (1-";
/// How `agy` says who is signed in.
const SIGNED_IN: &str = "Signed in as ";
/// What `agy login --status` says after [`SIGNED_IN`] in place of a plan.
const NO_PLAN: &str = "Google OAuth";
/// Longest code the user may paste.
const MAX_CODE_BYTES: u64 = 4096;
/// What `agy login --status` says when nobody is.
const SIGNED_OUT: &str = "not signed in";

/// What `sign-in` is asked to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Say who is signed in.
    Status,
    /// Sign in with the user's browser.
    Start,
    /// Sign in with a code that the page shows, written on the driver's input,
    /// for when the browser's answer can't get here.
    StartCode,
    /// Sign out.
    End,
}

/// One line for the daemon.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Report {
    /// The page where the user signs in.
    Open(String),
    /// Who is signed in, or nobody.
    Account(Option<Account>),
}

/// The account, as Antigravity describes it.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    name: Option<String>,
    plan: Option<String>,
    /// Antigravity doesn't say when the login ends.
    ends_at: Option<String>,
}

/// Does `step` and reports the account it leaves.
pub fn run(
    options: &Options,
    step: Step,
    mut typed: impl BufRead,
    out: &mut impl Write,
) -> Result<(), String> {
    let dir = env::var_os(DIR_ENV)
        .map(PathBuf::from)
        .ok_or_else(|| format!("{DIR_ENV} is not set"))?;
    let account = match step {
        Step::Status => status(options, &dir)?,
        Step::Start => Some(start(options, &dir, None, out)?),
        Step::StartCode => Some(start(options, &dir, Some(&mut typed), out)?),
        Step::End => {
            end(&dir)?;
            None
        }
    };
    say(out, &Report::Account(account))
}

/// Whether the harness lent this agent a login.
#[must_use]
pub fn is_lent(home: &Path) -> bool {
    fs::symlink_metadata(home.join(LENT_DIR).join(FILE)).is_ok()
}

/// Links the lent login, if the harness made one in `home`, to where `agy`
/// looks for it. [`crate::home::clear`] removed what an earlier run left.
pub fn lend(home: &Path) -> Result<(), String> {
    if !is_lent(home) {
        return Ok(());
    }
    // From inside the data directory.
    let lent = Path::new("..")
        .join(Path::new(LENT_DIR).file_name().unwrap_or_default())
        .join(FILE);
    let data = home.join(DATA_DIR);
    symlink(lent, data.join(FILE))
        .and_then(|()| fs::File::create_new(data.join(MARK)).map(drop))
        .map_err(|err| format!("could not link the login: {err}"))
}

fn status(options: &Options, dir: &Path) -> Result<Option<Account>, String> {
    if !dir.join(FILE).is_file() {
        return Ok(None);
    }
    // Links, so that what `agy` writes beside the login is thrown away.
    let home = Home::new()?;
    let data = home.0.join(DATA_DIR);
    private_dir(&data)?;
    symlink(dir.join(FILE), data.join(FILE))
        .and_then(|()| fs::File::create_new(data.join(MARK)).map(drop))
        .map_err(|err| format!("could not link the login: {err}"))?;
    let mut run = Run::start(options, &home.0, &["login", "--status"])?;
    while run.read()? {}
    let status = run.wait()?;
    if status.success() {
        return signed_in(&run.said)
            .map(Some)
            .ok_or_else(|| run.failure("did not say who is signed in"));
    }
    if run.said.contains(SIGNED_OUT) {
        return Ok(None);
    }
    Err(run.failure("could not check the login"))
}

/// Runs Antigravity's own sign-in and reports its page. Antigravity gets the
/// browser's answer by itself, or the code from `typed`, and writes the login
/// straight into `dir`.
fn start(
    options: &Options,
    dir: &Path,
    typed: Option<&mut dyn BufRead>,
    out: &mut impl Write,
) -> Result<Account, String> {
    let signed = sign_in(options, dir, typed, out);
    let keep: &[&str] = if signed.is_ok() { &[FILE, MARK] } else { &[] };
    let cleared = remove_all_but(dir, keep);
    let account = signed?;
    cleared?;
    if !dir.join(FILE).is_file() {
        return Err("Antigravity ended the sign-in without a login".into());
    }
    Ok(account)
}

fn sign_in(
    options: &Options,
    dir: &Path,
    mut typed: Option<&mut dyn BufRead>,
    out: &mut impl Write,
) -> Result<Account, String> {
    let home = Home::new()?;
    let data = home.0.join(DATA_DIR);
    private_dir(data.parent().unwrap_or(&home.0))?;
    symlink(dir, &data).map_err(|err| format!("could not link the login: {err}"))?;
    let args: &[&str] = if typed.is_some() {
        &["login", "--no-browser"]
    } else {
        &["login"]
    };
    let mut run = Run::start(options, &home.0, args)?;
    let (mut told, mut answered) = (false, false);
    while run.read()? {
        if !told && let Some(page) = page(&run.said) {
            say(out, &Report::Open(page))?;
            told = true;
            if let Some(typed) = typed.take() {
                run.answer(&code(typed)?)?;
            }
        }
        if !answered && let Some(plans) = plans(&run.said) {
            // Which plan pays is the user's choice, and nothing asks them yet.
            if plans != "1" {
                return Err(format!(
                    "Antigravity offers {plans} plans for this account, and this sign-in \
                     can't ask which one to use"
                ));
            }
            run.answer("1")?;
            answered = true;
        }
    }
    if run.wait()?.success() {
        return signed_in(&run.said).ok_or_else(|| run.failure("did not say who signed in"));
    }
    Err(run.failure("could not sign in"))
}

/// The code the user pasted: one word on one line.
fn code(typed: &mut dyn BufRead) -> Result<String, String> {
    let mut line = String::new();
    Read::take(typed, MAX_CODE_BYTES)
        .read_line(&mut line)
        .map_err(|err| format!("could not read the code: {err}"))?;
    let code = line.trim();
    if code.is_empty() || !code.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("that is not a code".into());
    }
    Ok(code.to_owned())
}

fn end(dir: &Path) -> Result<(), String> {
    // What `agy logout` does here: it tells Google nothing.
    for name in [FILE, MARK] {
        match fs::remove_file(dir.join(name)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                return Err(format!("could not remove the login: {err}"));
            }
            _ => {}
        }
    }
    Ok(())
}

fn remove_all_but(dir: &Path, keep: &[&str]) -> Result<(), String> {
    let failed = |err: io::Error| format!("{}: {err}", dir.display());
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        if keep.iter().any(|name| entry.file_name() == *name) {
            continue;
        }
        if entry.file_type().map_err(failed)?.is_dir() {
            fs::remove_dir_all(entry.path())
        } else {
            fs::remove_file(entry.path())
        }
        .map_err(failed)?;
    }
    Ok(())
}

/// The address of the sign-in page, once all of it has arrived.
fn page(said: &str) -> Option<String> {
    let rest = &said[said.find(PAGE_START)?..];
    let end = rest.find(char::is_whitespace)?;
    Some(rest[..end].to_owned())
}

/// How many plans `agy` asks the user to pick from, as it wrote it.
fn plans(said: &str) -> Option<&str> {
    let (_, rest) = said.split_once(PLAN_QUESTION)?;
    rest.split_once(',').map(|(count, _)| count)
}

/// The account in `Signed in as <name> (<plan>).`
fn signed_in(said: &str) -> Option<Account> {
    let (_, rest) = said.rsplit_once(SIGNED_IN)?;
    let (name, rest) = rest.split_once(" (")?;
    let (plan, _) = rest.split_once(").")?;
    Some(Account {
        name: Some(name.to_owned()),
        plan: Some(plan.to_owned()).filter(|plan| plan != NO_PLAN),
        ends_at: None,
    })
}

fn say(out: &mut impl Write, report: &Report) -> Result<(), String> {
    let line = serde_json::to_string(report).map_err(|err| err.to_string())?;
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|err| err.to_string())
}

fn private_dir(dir: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(DIR_MODE)
        .create(dir)
        .map_err(|err| format!("{}: {err}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = include_str!("../ruvi-sidecar.toml");

    /// The harness makes the login's directory and link from these.
    #[test]
    fn the_harness_lends_the_login_where_the_driver_looks() {
        for line in [
            format!("\ndir_env = \"{DIR_ENV}\"\n"),
            format!("\nfile = \"{FILE}\"\n"),
            format!("\ntarget = \"{LENT_DIR}/{FILE}\"\n"),
        ] {
            assert!(MANIFEST.contains(&line), "{line}");
        }
    }

    #[test]
    fn a_lent_login_is_linked_beside_antigravitys_other_files() {
        let home = Home::new().unwrap();
        private_dir(&home.0.join(DATA_DIR)).unwrap();
        lend(&home.0).unwrap();
        assert_eq!(fs::read_dir(home.0.join(DATA_DIR)).unwrap().count(), 0);

        private_dir(&home.0.join(LENT_DIR)).unwrap();
        fs::write(home.0.join(LENT_DIR).join(FILE), "lent").unwrap();
        lend(&home.0).unwrap();
        let data = home.0.join(DATA_DIR);
        assert_eq!(fs::read_to_string(data.join(FILE)).unwrap(), "lent");
        assert_eq!(fs::read_to_string(data.join(MARK)).unwrap(), "");
    }

    #[test]
    fn a_page_is_passed_on_only_once_all_of_it_arrived() {
        let said = "visit:\n\n  https://accounts.google.com/o?a=1";
        assert_eq!(page(said), None);
        let said = format!("{said}&b=2\n");
        assert_eq!(
            page(&said).unwrap(),
            "https://accounts.google.com/o?a=1&b=2"
        );
        assert_eq!(page("https://accounts.example.com/ \n"), None);
    }
}
