# ruvi-harness-antigravity-driver

[![CI](https://img.shields.io/github/actions/workflow/status/Rue0612/ruvi-harness-antigravity-driver/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/Rue0612/ruvi-harness-antigravity-driver/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square)](./Cargo.toml)
[![GitHub Sponsors](https://img.shields.io/github/sponsors/Rue0612?style=flat-square&logo=githubsponsors&logoColor=white&color=ea4aaa&label=Sponsor)](https://github.com/sponsors/Rue0612)

Runs **Google Antigravity** as an agent in [ruvi-harness](https://github.com/Rue0612/ruvi-harness): the real `agy`, in a sandbox, with every tool of its own refused.

> **Not affiliated with Google.** This is an independent project, not made, endorsed or supported by Google. It runs Google's own `agy`, downloaded from Google.

> **Not usable yet:** it has only been tested with a fake `agy`, and nobody has signed in with a real account through it yet.

## Signing in

The agents have a login of their own, apart from yours. The harness runs `sign-in start`, which runs `agy login`: you sign in on Google's page in your browser, and `agy` gets the answer by itself. Agents see that login read-only. If the answer can't get back to your computer, `sign-in start-code` takes the code the page shows instead. If your account offers more than one plan, the sign-in fails instead of picking one for you.

## Models

The harness lists the models of the signed-in account, as `agy models` gives them. Each name carries the exact version, such as `gemini-3.8-flash-high`. The list appears once an Antigravity agent has started: before that there is no login to ask with.

## Why this driver?

- **The real Antigravity CLI.** It runs `agy`, unmodified, through the protocol it offers to editors (`agy acp`). No npm, no Node.
- **Nothing to install.** `ruvi --sync` downloads the `agy` version this driver was made for and checks its SHA-256. This needs a Ruvi with its decision 0084. To use your own `agy`, 1.6.4 or later, set `download = false` in the agent's table.
- **Your login stays Antigravity's.** The driver never reads, stores or passes on your login.
- **Only the harness's tools.** Antigravity's own commands, file tools, browser and subagents are refused. It reads, edits and runs through the harness, which asks you and runs commands with no network.
- **Locked settings.** ruvi-harness writes the settings in each agent's own home, always the same and read-only. Your own Antigravity settings aren't read or changed. Antigravity writes beside them, so before each run the driver removes all but the conversations. This needs a ruvi-harness with its decision 0093.
- **No single lock.** Its tools are refused by its settings, by a hook and by the driver. If one runs anyway, the driver ends the agent and its whole sandbox.
- **It fails closed.** The driver starts nothing if the settings or the hook are missing or changed. It stops the turn if the hook doesn't run.
- **A repository can't run code through it.** Antigravity runs the hooks in a project's `.agents/`, so it's never told where your project is.
- **No paid credits.** When your plan's quota ends, the turn ends.

## What it can't do

- `agy` is closed source, so nobody can check what it does inside the sandbox. It can reach only the hosts in [`ruvi-sidecar.toml`](./ruvi-sidecar.toml).
- Antigravity reports tokens, but not cost. The harness counts tokens read again from the cache only in the cost, so here no limit counts them.
- Google keeps your conversations as its terms say.

## Options

They go in the agent's `args`.

| Option | Default | What it does |
|---|---|---|
| `--agy <path>` | `agy` | The Antigravity CLI to run, 1.6.4 or later |
| `--provider-id <id>` | `antigravity` | The provider's name when its limit runs out |
| `--print-settings` | | Prints the `.gemini/antigravity-cli/settings.json` the agent's home needs. Only for a driver you build yourself: ruvi-harness writes it for a release |
| `--print-hooks` | | The same, for `.gemini/config/hooks.json` |

## Development

```sh
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
cargo deny --locked check
```

- The tests use a fake `agy`, so they need no login and cost nothing. They leave out one layer at a time and check that the next one holds.
- **Release:** bump `version` in `Cargo.toml`, merge, then push a signed tag like `v0.2.0`.

## Sponsor

Sponsorships pay for the AI and API costs of building Ruvi and its plugins.

[![Sponsor @Rue0612 on GitHub Sponsors](https://img.shields.io/badge/Sponsor-%40Rue0612-ea4aaa?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/Rue0612)

## License

[Apache-2.0](./LICENSE-APACHE) or [MIT](./LICENSE-MIT), at your option.
