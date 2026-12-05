# Contributing

Thanks for helping build GuiHub. The project is developed in milestone-sized changes; keep each change testable and avoid expanding platform support beyond Linux x86_64/aarch64.

## Development

- Use stable Rust, edition 2021.
- Use system `git` through the single `GitRunner` abstraction. Do not add `git2` or another Git backend.
- Keep the core crate independent of TUI dependencies.
- Add focused unit tests for core logic and integration tests with temporary repositories when a feature touches Git behavior.
- Keep secrets out of logs, panic text, config and Git remote URLs.
- Place every user-visible string in `lang/en.json` and update the other shipped catalogs in the same change.

Run checks locally:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p guihub -- --check
```

## Translation workflow

1. Copy `lang/en.json` to `lang/<code>.json` and update `_meta.code`, `_meta.name`, and `_meta.native_name`.
2. Keep the same dot-notated key set as English and preserve every `{placeholder}` exactly.
3. Translate values naturally; do not translate product names, command names, or keybinding tokens.
4. Mark new or unreviewed translations with `"machine_translated": true`. Set it to `false` only after a fluent speaker has reviewed the catalog.
5. Add plural forms using the categories required by the language. M7 will include `cargo xtask i18n-check` for key, placeholder, category and empty-string validation.
6. Include your name or handle in `_meta.translators` when appropriate.

User overrides in `~/.config/guihub/lang/` take precedence over embedded catalogs. Do not add user-specific or generated files to the repository.

## Pull requests

Describe the behavior changed, list tests run, mention any migration or safety implications, and include screenshots or terminal recordings for visible UI changes where useful.
