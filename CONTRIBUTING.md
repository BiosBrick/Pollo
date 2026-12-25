# Contributing

You can write in English or Italian.

1. For a large change, open an [issue](https://github.com/BiosBrick/Shellhen/issues) first.
2. Fork the repository and work on a branch of your fork. You do not need write access here.
3. Run `npm run build`, `npm run testi` and, in `src-tauri`, `cargo test`. If you change dependencies, run `npm run licenze` too.
4. Open a pull request to `main` and explain what changes and how you tested it.

## What happens next

- For contributors from outside, the maintainer reads the changes and then starts the automatic checks.
- The checks must pass on Linux, Windows and macOS.
- The maintainer must approve, and every open comment must be resolved. New commits need a new approval.
- The pull request is merged as a single commit. Nobody pushes directly to `main`.

## Changes that get extra care

- `.github/`, `scripts/`, `src-tauri/build.rs` and the Tauri configuration: they run code on the build machines.
- New dependencies: explain why they are needed. Only the licenses allowed in `scripts/licenze.mjs` are accepted.
- Anything touching passwords, keys, host verification or downloads.

Read [LEGALE.md](LEGALE.md) (in Italian): no code, icons or text taken from other clients. Contributions are accepted under the [Apache License 2.0](LICENSE).
