# GuiHub

**GuiHub** is an open-source, keyboard-first terminal workspace for GitHub projects and local Git repositories. Its interface is designed around the fast, colorful, multi-panel feel of `btop`.

> **Milestone status:** M1 is the current deliverable: workspace, a first-run sign-in landing screen, responsive Ratatui shell, arrow-driven settings, embedded English and Russian strings, environment check, and the centralized system-Git runner. The sign-in choices are currently placeholders—OAuth/PAT authentication, repository workflows, tracking selection, branch operations and live GitHub graphs are staged for later milestones and are not claimed as implemented yet.

## Interface sketch

```text
┌ GuiHub │ Not signed in │ Git 2.46 │ Network: offline ───────────── API quota: — ┐
│ Dashboard │                    Dashboard                         │ Details       │
├───────────┤  Welcome to GuiHub                                   │ Commits       │
│ › 1 Home  │  Your terminal workspace for GitHub and Git.         │       —       │
│   2 Repos │                                                      │ API quota     │
│   3 Branch│  Activity                                            │       —       │
│   4 Change│    ⡀⣄⣆⡇⣇⣧⣇⣇⣧⣷⣧⣇⣆⣀⡇⣧⣷                      │              │
│   5 Log   │    ▂▄▆▃▇▅▂▆▇▃▅▄▇▂▆                                   │              │
│   6 Track │  Repository and contribution graphs appear here.     │              │
│   7 Config│                                                      │              │
├───────────┴──────────────────────────────────────────────────────┴──────────────┤
│ 1 Dashboard  2 Repositories  3 Branches  4 Changes  5 Log  6 Tracking  ? Help q │
└────────────────────────────────────────────────────────────────────────────────┘
```

## Requirements

- Linux on x86_64 or aarch64
- Git 2.30 or newer (`git` is the sole Git backend; no libgit2)
- A UTF-8 terminal is recommended. Truecolor is used when `COLORTERM` advertises it; otherwise GuiHub uses a 256-color palette.
- A Secret Service implementation (GNOME Keyring or KWallet) will be optional for token storage in the authentication milestone.

## Build and run

```sh
cargo build --release
cargo run -p guihub --
# Print environment diagnostics without opening the TUI:
cargo run -p guihub -- --check
# Force ASCII graph rendering or choose a language:
cargo run -p guihub -- --ascii --lang en
```

Once published, install from source with:

```sh
cargo install guihub
```

Release binaries and the AUR package will be published when release packaging lands. An initial `PKGBUILD` is planned in the packaging milestone.

GuiHub reads XDG paths through `directories`: configuration at `~/.config/guihub/`, data/logs at `~/.local/share/guihub/`, and cache at the corresponding XDG cache location. Settings are persisted to `config.toml`; logs are written to `guihub.log`, not to the TUI.

## Keybindings

| Key | Action |
| --- | --- |
| `1`–`7` | Dashboard, Repositories, Branches, Changes, Commit log, Tracking, Settings |
| `Tab` | Next mode |
| `?` | Open/close help |
| `q` / `Esc` | Back or quit |
| `Ctrl+C` | Quit and restore the terminal |
| Settings: `↑` / `↓` | Move through the settings list |
| Settings: `←` / `→` | Change the selected setting |
| Settings: `Enter` | Edit a text setting or save when Save is selected |
| Settings: `Esc` | Return to the dashboard |
| Login landing: `↑` / `↓`, `Enter` | Choose an option; GitHub sign-in is not wired up in M1 |
| `Ctrl+P` | Command palette (planned) |

The `›` marker only identifies the currently selected item; it is not itself a key or navigation control.

## Safety and security

- All Git invocations go through `guihub-core::GitRunner`, which sets `LC_ALL=C` and `GIT_TERMINAL_PROMPT=0`, adds `--no-pager`, captures output and exit status, and supports timeouts, cancellation, and streaming stderr progress. Commands are logged in sanitized form; token-like command arguments and credential-bearing HTTPS URLs are redacted.
- GuiHub never places tokens in Git URLs, `.git/config`, config files, or logs. OAuth and keyring storage are planned for M2.
- `--dry-run` is reserved for Git operations; the M1 shell has no mutating Git actions.
- Git is checked on startup. Missing or pre-2.30 Git produces an install hint; `--check` exits nonzero when the requirement is not met.
- GuiHub targets Linux only. It uses the user's system Git and existing SSH/credential configuration.

## GitHub OAuth setup (planned for M2)

GuiHub will use GitHub's OAuth Device Flow and will not require a client secret. Register a public OAuth App in GitHub Developer settings, enable **Device flow**, and provide its client ID through `GUIHUB_CLIENT_ID` (or the build-time default when configured by a distributor). The app will initially request `repo` and `read:org`; `delete_repo` will only be requested when a user first chooses a delete action and is shown the scope explanation.

## Languages and contributions

English (`lang/en.json`) is the source language. Russian (`lang/ru.json`) is included in M1. Translation loading uses embedded JSON with a user override directory at `~/.config/guihub/lang/`; missing translation keys fall back to English and then display the key. Translation validation and the full 12-language catalog are part of M7.

To contribute, keep JSON valid, preserve key paths and `{placeholders}`, and mark unreviewed translations as machine-translated in `_meta`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the planned translation review workflow.

## Workspace

- `core/` — Git runner, config, XDG paths, themes, i18n
- `tui/` — Ratatui/crossterm interface and event loop
- `app/` — `guihub` CLI and startup wiring
- `lang/` — embedded translations
