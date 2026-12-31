# Ruvi Harness Antigravity Driver Agent Guidelines

Read `README.md` and `ruvi-sidecar.toml` before changing an area. Code cites these rule numbers: never renumber them.

## Rules

1. **Permission first.** Explain and wait for approval before leaving the sandbox, using the network or installing anything. The only exceptions are fetching locked dependencies and pushing your own branch.
2. **No known CVEs.** Run `cargo deny check` after every dependency change.
3. **Dependencies are a last resort.** Get approval first. Only well-known, maintained crates, never from git.
4. **Closed tool surface.** Antigravity uses the harness's MCP tools and nothing else. Every tool of its own is refused in each layer, new ones included, because each layer has a known hole. No option loosens this.
5. **Safe and local.** No `unsafe`, no telemetry, and keep `panic = "abort"` safe (no production `impl Drop` sites requiring unwinding).
6. **Permissive licenses only,** as listed in `deny.toml`.
7. **Clean code,** KISS and YAGNI.
8. **No npm.** Use verified official binaries or `cargo install --locked`. Never call a system package manager.
9. **Small files and functions.** Up to 500 and 100 lines.
10. **Zero trust.** Treat every repository, command and answer of `agy` as hostile, and fail closed:
    - Never read, store or forward the user's login.
    - Never tell `agy` where the worktree is: it runs a repository's `.agents/` hooks.
    - Decide by a tool's exact name, never by its title.
11. **Clippy pedantic, zero warnings.** Never use a bare `allow`.
12. **Never merge, force-push or change repository settings** without explicit approval.

## Workflow

- Security comes first. For any other design decision that is hard to reverse, recommend an option and wait. When it is cheap to reverse, take your recommendation and say so. Ask one question at a time.
- Fix bugs by testing hypotheses, and add a regression test using the fake `agy` in `tests/`. No workarounds: fix the cause where it lives. If only a workaround is possible, say so and ask first.
- Say what a change does to a security rule, looser or stricter, before anybody merges it.
- Everything in the repository is in English.
- Sign every commit. Hand over a PR only when CI is green.

## Checks

`./scripts/check.sh --fast` runs formatting, the file-size limit and Clippy. `./scripts/check.sh` runs what CI runs (`--allow-missing-tools` if Rust 1.89 or `cargo-deny` isn't installed). `.githooks/pre-commit` runs the fast checks; its header says how to install a copy. If you previously enabled `core.hooksPath`, clear it first with `git config --unset core.hooksPath`.
