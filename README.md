# GuiHub

**GuiHub** is an open-source, keyboard-first terminal workspace for GitHub projects and local Git repositories. Its interface is designed around the fast, colorful, multi-panel feel of `btop`.

> **Milestone status:** The current build includes first-run GitHub Device Flow/PAT sign-in, arrow-driven settings, diagnostics, and local Git views for branch/upstream divergence, working-tree counts, local branches, changed paths, recent commits, and a 14-day local commit sparkline. The Dashboard omits the local repository name, path, and branch. The Repositories view lists all repositories visible to the signed-in GitHub account, fetching paginated results from the GitHub API; use `↑`/`↓` to scroll and `r` to refresh. The header also queries GitHub's live `/rate_limit` endpoint. Remote contribution activity, tracking actions, and mutating Git workflows are still in progress; local commit history is not represented as GitHub contribution activity.

## Requirements

- Linux on x86_64 or aarch64
- Git 2.30 or newer (`git` is the sole Git backend; no libgit2)
- A UTF-8 terminal is recommended. Truecolor is used when `COLORTERM` advertises it; otherwise GuiHub uses a 256-color palette.
- GNOME Keyring or KWallet (Secret Service) is recommended for secure token storage. If unavailable, GuiHub stores tokens in `~/.local/share/guihub/tokens.toml` with mode `0600` and displays a warning.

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

GuiHub reads XDG paths through `directories`: configuration at `~/.config/guihub/`, data/logs at `~/.local/share/guihub/`, and cache at the corresponding XDG cache location. Settings are persisted to `config.toml`; logs are written to `guihub.log`, not to the TUI. Launch GuiHub from inside a Git worktree to populate the dashboard with local branch, status, and commit activity; press `r` to refresh.

## Keybindings

| Key | Action |
| --- | --- |
| `1`–`7` | Dashboard, Repositories, Branches, Changes, Commit log, Tracking, Settings |
| `Tab` | Next mode |
| `r` | Refresh local Git, GitHub repositories, and connectivity status |
| Repositories: `↑` / `↓` | Scroll through the signed-in account's repository list |
| `?` | Open/close help |
| `q` / `Esc` | Back or quit |
| `Ctrl+C` | Quit and restore the terminal |
| Settings: `↑` / `↓` | Move through the settings list |
| Settings: `←` / `→` | Change the selected setting |
| Settings: `Enter` | Edit a text setting or save when Save is selected |
| Settings: `Esc` | Return to the dashboard |
| Login: `↑` / `↓`, `Enter` | Choose Device Flow, personal token, or local-only mode |
| Personal token: type, `Enter` | Submit masked token; `Esc` cancels |
| Device Flow: GitHub's authorization page opens automatically; enter the displayed code; `Esc` cancels |
| `Ctrl+P` | Command palette (planned) |

The `›` marker only identifies the currently selected item; it is not itself a key or navigation control.

## Safety and security

- All Git invocations go through `guihub-core::GitRunner`, which sets `LC_ALL=C` and `GIT_TERMINAL_PROMPT=0`, adds `--no-pager`, captures output and exit status, and supports timeouts, cancellation, and streaming stderr progress. Commands are logged in sanitized form; token-like command arguments and credential-bearing HTTPS URLs are redacted.
- GuiHub never places tokens in Git URLs, `.git/config`, config files, or logs. OAuth tokens are stored in Secret Service when available; the fallback token file is mode `0600` and a warning is shown.
- `--dry-run` is reserved for Git operations; the M1 shell has no mutating Git actions.
- Git is checked on startup. Missing or pre-2.30 Git produces an install hint; `--check` exits nonzero when the requirement is not met.
- GuiHub targets Linux only. It uses the user's system Git and existing SSH/credential configuration.

## GitHub OAuth setup

GuiHub uses GitHub's OAuth Device Flow. It never asks for your GitHub password or 2FA code, and it does not need a client secret. On the first Device Flow attempt, GuiHub opens [GitHub's New OAuth App page](https://github.com/settings/applications/new) and prompts for the public Client ID. The ID is saved in GuiHub's `config.toml`; you only need to do this once. To use a different app, set `GUIHUB_CLIENT_ID` in the environment to override the saved ID.

1. On the page that opens, create an OAuth App named **GuiHub**.
2. Set the homepage URL to `https://github.com/alc-alc-alc/GuiHub`.
3. Set the callback URL to `http://localhost` (Device Flow does not use the callback).
4. Create the app. In its **Optional features** settings, enable **Device Flow**.
5. Copy the app's **Client ID** (not a Client Secret) into GuiHub.
6. GuiHub opens GitHub's device authorization page. Sign in on GitHub, complete any 2FA there, and enter the one-time code shown in the TUI.

If the browser confirms the device but GuiHub reports an error, verify that the saved value is the OAuth App's **Client ID** and that **Device Flow** is enabled under **Optional features**. GuiHub must reach both `github.com` (to exchange the device code) and `api.github.com` (to validate the account). If your browser uses a proxy that is not configured system-wide, export the proxy before launching GuiHub:

```sh
export HTTPS_PROXY=http://proxy-host:proxy-port
export HTTP_PROXY="$HTTPS_PROXY"
cargo run -p guihub --
```

Use your actual proxy address; do not put proxy credentials in screenshots or logs. The OAuth Client Secret is not used.

The Device Flow asks for `repo` and `read:org`. GuiHub also accepts a personal access token in the masked login field; it is validated with the GitHub `/user` endpoint before it is saved. The `delete_repo` scope is not requested during sign-in.

## Languages and contributions

English (`lang/en.json`) is the source language. Russian (`lang/ru.json`) is included in M1. Translation loading uses embedded JSON with a user override directory at `~/.config/guihub/lang/`; missing translation keys fall back to English and then display the key. Translation validation and the full 12-language catalog are part of M7.

To contribute, keep JSON valid, preserve key paths and `{placeholders}`, and mark unreviewed translations as machine-translated in `_meta`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the planned translation review workflow.

## Workspace

- `core/` — Git runner, config, XDG paths, themes, i18n
- `tui/` — Ratatui/crossterm interface and event loop
- `app/` — `guihub` CLI and startup wiring
- `lang/` — embedded translations
