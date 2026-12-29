//! The process of one `agy login`, and the home it runs in.

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, ChildStdin, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;

use crate::agy_cmd;
use crate::options::Options;

/// With a display, `agy` waits for the browser's answer on this computer.
/// Without one it asks for a code. Nothing is ever shown on it.
const DISPLAY: (&str, &str) = ("DISPLAY", ":0");
/// Most bytes of what `agy` says that the driver keeps.
const MAX_SAID: usize = 64 * 1024;
/// Most characters of it shown in an error.
const MAX_SHOWN: usize = 300;
/// Read size of its pipes.
const CHUNK: usize = 4096;
pub const DIR_MODE: u32 = 0o700;

/// A home of one step, in the temporary directory, removed with it.
pub struct Home(pub PathBuf);

impl Home {
    pub fn new() -> Result<Self, String> {
        let dir = env::temp_dir().join(format!("ruvi-antigravity-sign-in-{}", process::id()));
        fs::DirBuilder::new()
            .mode(DIR_MODE)
            .create(&dir)
            .map_err(|err| format!("{}: {err}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // Links in it are removed, never followed.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One `agy login`, and all it wrote so far on either pipe: its questions end
/// without a new line.
pub struct Run {
    child: Child,
    stdin: ChildStdin,
    pipes: Receiver<Vec<u8>>,
    pub said: String,
    /// The user's code was given to it, so what it says may hold it.
    pasted: bool,
}

impl Run {
    pub fn start(options: &Options, home: &Path, args: &[&str]) -> Result<Self, String> {
        let mut child = agy_cmd::login(options, home)
            .args(args)
            .env("HOME", home)
            .env(DISPLAY.0, DISPLAY.1)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("could not start Antigravity: {err}"))?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err("Antigravity started without pipes".into());
        };
        let (tx, pipes) = mpsc::sync_channel(1);
        forward(stdout, tx.clone());
        forward(stderr, tx);
        Ok(Self {
            child,
            stdin,
            pipes,
            said: String::new(),
            pasted: false,
        })
    }

    /// Waits for more of what it says. `false` once it closed both pipes.
    pub fn read(&mut self) -> Result<bool, String> {
        let Ok(more) = self.pipes.recv() else {
            return Ok(false);
        };
        self.said.push_str(&String::from_utf8_lossy(&more));
        if self.said.len() > MAX_SAID {
            return Err("Antigravity wrote more than a sign-in should".into());
        }
        Ok(true)
    }

    pub fn answer(&mut self, line: &str) -> Result<(), String> {
        writeln!(self.stdin, "{line}")
            .and_then(|()| self.stdin.flush())
            .map_err(|err| format!("could not answer Antigravity: {err}"))
    }

    /// Answers with the code the user pasted. Nothing it says is quoted
    /// after this: the errors go to the harness's log.
    pub fn paste(&mut self, code: &str) -> Result<(), String> {
        self.pasted = true;
        self.answer(code)
    }

    pub fn wait(&mut self) -> Result<ExitStatus, String> {
        self.child.wait().map_err(|err| err.to_string())
    }

    pub fn failure(&self, what: &str) -> String {
        if self.pasted {
            return format!("Antigravity {what} with the pasted code");
        }
        let last = self.said.trim().lines().next_back().unwrap_or_default();
        let last: String = last.chars().take(MAX_SHOWN).collect();
        format!("Antigravity {what}: {last}")
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn forward(mut from: impl Read + Send + 'static, to: SyncSender<Vec<u8>>) {
    thread::spawn(move || {
        let mut chunk = [0; CHUNK];
        while let Ok(read) = from.read(&mut chunk) {
            if read == 0 || to.send(chunk[..read].to_vec()).is_err() {
                return;
            }
        }
    });
}
