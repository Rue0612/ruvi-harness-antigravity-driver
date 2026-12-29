//! `sign-in`: the agents' own login, made and checked by the Antigravity CLI.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

const FILE: &str = "antigravity-oauth-token-unified";

/// A scratch directory with the login's directory in it, as the harness gives
/// it to the driver.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("ruvi-agy-signin-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for part in ["login", "tmp", "home"] {
            fs::create_dir_all(dir.join(part)).unwrap();
        }
        Self(dir)
    }

    fn step(&self, step: &str) -> Output {
        self.typed(step, "")
    }

    /// `step`, with `typed` on the driver's input.
    fn typed(&self, step: &str, typed: &str) -> Output {
        let fake = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake-agy-login.sh"
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_ruvi-harness-antigravity-driver"))
            .args(["--agy", fake, "sign-in", step])
            .env("AGY_LOGIN_DIR", self.0.join("login"))
            .env("TMPDIR", self.0.join("tmp"))
            .env("HOME", self.0.join("home"))
            .env_remove("DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A step that reads nothing may be gone by now.
        let _ = child.stdin.take().unwrap().write_all(typed.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn kept(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.0.join("login"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lines(output: &Output) -> Vec<Value> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn account(plan: Option<&str>) -> Value {
    json!({ "account": { "name": "fake@example.com", "plan": plan, "endsAt": null } })
}

#[test]
fn signing_in_gives_the_page_and_keeps_only_the_login() {
    let place = Place::new("start");
    let out = place.step("start");
    assert!(out.status.success(), "{out:?}");
    let lines = lines(&out);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let page = lines[0]["open"].as_str().unwrap();
    assert!(page.starts_with("https://accounts.google.com/"), "{page}");
    assert!(page.ends_with("&state=s"), "{page}");
    assert_eq!(lines[1], account(Some("g1-pro-tier")));
    assert_eq!(place.kept(), [FILE.to_owned(), format!("{FILE}-session")]);
}

#[test]
fn the_driver_picks_no_plan_for_the_user() {
    let place = Place::new("plans");
    fs::write(place.0.join("plans"), "2").unwrap();
    let out = place.step("start");
    assert!(!out.status.success(), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("2 plans"), "{err}");
    assert!(lines(&out).iter().all(|line| line.get("account").is_none()));
    assert!(place.kept().is_empty(), "{:?}", place.kept());
}

#[test]
fn status_and_end_follow_the_login() {
    let place = Place::new("status");
    let nobody = [json!({ "account": null })];
    assert_eq!(lines(&place.step("status")), nobody);

    assert!(place.step("start").status.success());
    assert_eq!(lines(&place.step("status")), [account(None)]);
    // Looking at the login leaves nothing behind in its directory.
    assert_eq!(place.kept(), [FILE.to_owned(), format!("{FILE}-session")]);

    assert_eq!(lines(&place.step("end")), nobody);
    assert_eq!(place.kept(), Vec::<String>::new());
}

#[test]
fn a_pasted_code_signs_in_without_the_browser_answering() {
    let place = Place::new("code");
    let out = place.typed("start-code", "good-code\n");
    assert!(out.status.success(), "{out:?}");
    let lines = lines(&out);
    let page = lines[0]["open"].as_str().unwrap();
    assert!(page.contains("antigravity.google"), "{page}");
    assert_eq!(lines[1], account(Some("g1-pro-tier")));
    assert_eq!(place.kept(), [FILE.to_owned(), format!("{FILE}-session")]);
}

#[test]
fn a_code_that_is_missing_or_wrong_signs_nobody_in() {
    for typed in ["", "\n", "bad-code\n", "two words\n"] {
        let place = Place::new("bad-code");
        let out = place.typed("start-code", typed);
        assert!(!out.status.success(), "{typed:?}: {out:?}");
        assert!(lines(&out).iter().all(|line| line.get("account").is_none()));
        assert_eq!(place.kept(), Vec::<String>::new());
    }
}

/// It goes to the harness's log, and `agy` may repeat the code.
#[test]
fn a_pasted_code_is_never_printed() {
    let place = Place::new("hidden");
    let out = place.typed("start-code", "SECRET-code\n");
    assert!(!out.status.success(), "{out:?}");
    let printed = format!("{out:?}");
    assert!(printed.contains("with the pasted code"), "{printed}");
    assert!(!printed.contains("SECRET"), "{printed}");
}

#[test]
fn a_step_needs_the_directory_of_the_login() {
    let out = Command::new(env!("CARGO_BIN_EXE_ruvi-harness-antigravity-driver"))
        .args(["sign-in", "status"])
        .env_remove("AGY_LOGIN_DIR")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("AGY_LOGIN_DIR"));
}
