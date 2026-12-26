//! The two files that turn Antigravity's own tools off.
//!
//! The harness puts them in the agent's read-only home. The driver starts
//! nothing until it has read them there and found exactly what it expects.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use crate::hook;
use crate::tools::HARNESS_SERVER;

/// Antigravity's settings, from the home.
pub const SETTINGS_PATH: &str = ".gemini/antigravity-cli/settings.json";
/// Directory with hooks, plugins, agents and MCP servers, from the home.
const CONFIG_DIR: &str = ".gemini/config";
/// The only entry [`CONFIG_DIR`] may have.
const HOOKS_FILE: &str = "hooks.json";
/// Largest settings file the driver reads.
const MAX_FILE_BYTES: u64 = 64 * 1024;
/// What Antigravity may not do without a hook's help. Tools with no action of
/// their own, such as subagents, are left to the hook.
const DENIED: &[&str] = &[
    "command(*)",
    "read_file(*)",
    "write_file(*)",
    "read_url(*)",
    "execute_url(*)",
    "download_url(*)",
];

/// The content of [`SETTINGS_PATH`].
#[must_use]
pub fn settings() -> Value {
    json!({
        // `auto` would let Antigravity approve calls by itself.
        "agentMode": "default",
        "toolPermission": "request-review",
        "allowNonWorkspaceAccess": false,
        // Zone A is the sandbox; a second one can't start inside it.
        "enableTerminalSandbox": false,
        // Never spend paid credits when the plan's quota ends.
        "useG1Credits": false,
        "sharedServer": "off",
        "trustedWorkspaces": [],
        "permissions": {
            "allow": [format!("mcp({HARNESS_SERVER}/*)")],
            "ask": [],
            "deny": DENIED,
        },
    })
}

/// The content of the hooks file, for the driver at `driver`.
#[must_use]
pub fn hooks(driver: &Path) -> Value {
    let handler = json!({
        "type": "command",
        "command": format!("{} {}", quote(&driver.to_string_lossy()), hook::COMMAND),
        "timeout": hook::TIMEOUT_SECS,
    });
    json!({
        "ruvi-harness": {
            hook::BEFORE_TOOL: [{ "matcher": "*", "hooks": [handler] }],
            hook::BEFORE_MODEL: [handler],
        }
    })
}

/// `text` as one word of a POSIX shell.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Checks the files in `home`.
///
/// # Errors
/// What is missing or different. The agent must not start.
pub fn check(home: &Path, driver: &Path) -> Result<(), String> {
    expect(&home.join(SETTINGS_PATH), &settings())?;
    let config = home.join(CONFIG_DIR);
    expect(&config.join(HOOKS_FILE), &hooks(driver))?;
    let entries = fs::read_dir(&config).map_err(|err| format!("{}: {err}", config.display()))?;
    for entry in entries {
        let name = entry
            .map_err(|err| format!("{}: {err}", config.display()))?
            .file_name();
        if name != HOOKS_FILE {
            return Err(format!(
                "{} is not expected in the agent's home",
                config.join(name).display()
            ));
        }
    }
    Ok(())
}

fn expect(path: &Path, wanted: &Value) -> Result<(), String> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES).read_to_string(&mut text))
        .map_err(|err| format!("{}: {err}", path.display()))?;
    match serde_json::from_str::<Value>(&text) {
        Ok(found) if found == *wanted => Ok(()),
        _ => Err(format!(
            "{} is not the one this driver needs",
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRIVER: &str = "/opt/it's here/driver";

    fn home(name: &str) -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!(
            "ruvi-antigravity-home-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&home);
        for (path, content) in [
            (SETTINGS_PATH, settings()),
            (".gemini/config/hooks.json", hooks(Path::new(DRIVER))),
        ] {
            let path = home.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content.to_string()).unwrap();
        }
        home
    }

    #[test]
    fn accepts_only_its_own_files() {
        let home = home("ok");
        assert_eq!(check(&home, Path::new(DRIVER)), Ok(()));
        // Another driver's hook would not be the one running.
        assert!(check(&home, Path::new("/opt/other")).is_err());

        let settings_path = home.join(SETTINGS_PATH);
        let mut looser = settings();
        looser["permissions"]["deny"] = json!([]);
        fs::write(&settings_path, looser.to_string()).unwrap();
        assert!(check(&home, Path::new(DRIVER)).is_err());
        fs::remove_file(&settings_path).unwrap();
        assert!(check(&home, Path::new(DRIVER)).is_err());
        fs::remove_dir_all(home).unwrap();
    }

    /// An MCP server, a plugin or an agent there would bring its own tools.
    #[test]
    fn refuses_anything_beside_the_hooks() {
        let home = home("extra");
        fs::write(home.join(CONFIG_DIR).join("mcp_config.json"), "{}").unwrap();
        let err = check(&home, Path::new(DRIVER)).unwrap_err();
        assert!(err.contains("mcp_config.json"), "{err}");
        fs::remove_dir_all(home).unwrap();
    }

    /// The harness writes the files from the text in `ruvi-sidecar.toml`, with
    /// the driver's path for `{driver}` (harness decision 0028).
    #[test]
    fn the_harness_writes_exactly_these_files() {
        let manifest = include_str!("../ruvi-sidecar.toml");
        let between = |text: &'static str, start: &str, end: &str| {
            let (_, rest) = text.split_once(start).unwrap();
            rest.split_once(end).unwrap().0
        };
        let files: Vec<(&str, Value)> = manifest
            .split("[[driver.home_fixed]]")
            .skip(1)
            .map(|table| {
                let text = between(table, "text = '''", "'''");
                (
                    between(table, "target = \"", "\""),
                    serde_json::from_str(text).unwrap(),
                )
            })
            .collect();
        assert_eq!(
            files,
            [
                (SETTINGS_PATH, settings()),
                (".gemini/config/hooks.json", hooks(Path::new("{driver}"))),
            ]
        );
    }

    #[test]
    fn the_hook_command_is_one_quoted_path() {
        let hooks = hooks(Path::new(DRIVER));
        let command = &hooks["ruvi-harness"]["PreToolUse"][0]["hooks"][0]["command"];
        assert_eq!(command, r"'/opt/it'\''s here/driver' hook");
    }
}
