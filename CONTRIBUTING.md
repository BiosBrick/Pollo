# Contributing

You can write in English or Italian.

1. For a large change, open an [issue](https://github.com/BiosBrick/Shellhen/issues) first.
2. Fork the repository and work on a branch of your fork. You do not need write access here.
3. Run `npm run build`, `npm run testi`, `npm run prove:unita` and, in `src-tauri`, `cargo test`. If you change dependencies, run `npm run licenze` too.
4. Open a pull request to `main` and explain what changes and how you tested it.

New here? Read [docs/architecture.md](docs/architecture.md): how the two parts talk, what happens when a connection opens, where to add a command. To run the app from source, see [Development](README.md#development).

## Interface tests

`npm run prove` builds a test version of the app and uses it like a person would: new connection, fingerprint, terminal, split, tunnel, reconnection, upload, edit, keyboard only, change of language. It works on macOS and Linux and needs the OpenSSH server (`openssh-server`; on Linux also `sudo mkdir -p /run/sshd`).

- A window opens and moves by itself for a few seconds: leave it alone. Without a screen, on Linux, use `xvfb-run -a npm run prove`.
- It uses a temporary `sshd` on `127.0.0.1`, a temporary home folder and a fake keychain. Your connections, keys and passwords are not touched.
- When a test fails, a screenshot is saved in `prove/schermate`. On GitHub it is attached to the run as `Schermate`.
- One test sends random data to the terminal. To repeat a failure, use the number it printed: `PROVE_SEME=123 npm run prove`.
- The tests are in `prove/interfaccia.test.mjs`. Each one continues from where the previous one ends.

The driver that controls the app is behind the `webdriver` Cargo feature. Never enable it in a build to distribute: release builds refuse it, and `scripts/senza-driver.mjs` checks the finished program.

## Translations

Texts are written in Italian in the code. Every other language is one file.

1. Copy `src/en.ts` to `src/lingue/<code>.ts`, for example `fr.ts` or `pt-BR.ts`. The app finds it by itself.
2. Set `NAME` to the name of the language, in that language.
3. Translate the text on the right of each line. Leave the Italian on the left as it is, and keep `{0}`, `{1}`: they are replaced by names and numbers, and you can move them.
4. `PLURALS` holds the forms that depend on a number. Use the ones your language needs: `one`, `two`, `few`, `many`. The text in `UI` is for all the others.
5. You can stop at any point: delete the lines you did not translate, and the app shows them in English.
6. Run `npm run testi`. It lists missing texts and stops on unknown lines, lost `{0}` and wrong plural forms.

A new language needs to be read in the app by someone who speaks it well. Right-to-left languages are not supported yet.

## Help pages

The help is in `docs/guide/it` and `docs/guide/en`, with the same file names. The app shows the same files, without internet.

- One page for one task or one error. Short sentences, no jargon, the names of buttons in **bold** exactly as in the app. Bold is only for those names.
- Use titles, lists, notes (`>`), `code`, links and images. Nothing else is drawn in the app.
- A new page also goes in both `index.md`. An error page also goes in `docs/guide/errori.json`, with the messages that open it.
- `npm run prove:unita` stops on broken links, missing translations, buttons that no longer exist and errors without a page.
- `npm run immagini` makes the images again, in both languages, in Chrome, Edge or Chromium with invented data. Run it when a screen in the guide changes, and look at the result. Add `-- --verifica` to only check the help.

If a change touches passwords, keys or data from outside, update `security.md` in both languages. Write only what the code does, and never describe a vulnerability that has not been published.

## Add a check-up rule

A rule decides whether something is wrong on a server, from data that was already read. No AI is involved, and a rule never talks to the server.

1. Pick the data from a command in `PROBES`, in `src-tauri/src/checkup.rs`. A new command must only read: add it to the list of allowed requests in `src-tauri/src/checkup/tests.rs`, which fails if anything else runs.
2. Add an element to `RULES` in `src/rules.ts`: a title, and a function from the data to findings. Each finding says why it matters, how to look closer and how to fix it. Report what you cannot know with `gap`.
3. Add a test with the data of a healthy server and of one with the problem in `scripts/prove-controllo.mjs`, and run `node --test scripts/prove-controllo.mjs`.

## Explanations of errors

`prove/spiega/errori.json` is a set of common errors, some of them with text that tries to give orders to the model. With the engine built and the model downloaded from the app, `npm run spiega -- <model.gguf>` asks the real model about each one and writes `prove/spiega/risultati.json`, with how many answers name the right cause and suggest a command that only reads. Read the answers before publishing the number. The tests in `scripts/prove-spiega.mjs` use a fake model that obeys the server, and need nothing.

## Accessibility

Everything must work from the keyboard, and every button needs a name a screen reader can say. The interface tests check names, roles, contrast and visible focus on their own (`prove/accesso.mjs`). They do not replace trying VoiceOver, NVDA or Orca: turn on Settings > Terminal > Screen reader mode, and press Shift+F6 to leave the terminal.

## Speed

`npm run velocita` measures the interface in Chrome, Edge or Chromium, without a window and with a fake engine: opening the first terminal, memory with 1, 10 and 50 terminals, printing 100 MB, a folder with 20,000 files and a catalog with 2,000 connections. It takes about ten seconds and builds nothing.

With `-- --app src-tauri/target/release/shellhen`, on macOS and Linux, it also measures the finished app: start, memory and 100 MB printed by a temporary `sshd` on `127.0.0.1`. Close Shellhen first: windows open and close by themselves for about a minute.

The limits are in `prove/velocita/limiti.json`. On a pull request, a result over the limit is a warning, not an error: say why in the pull request, or make it faster. For each release the table goes into its notes.

Lists that can become long draw only what is in view: use `Rows` or `lazily` from `src/rows.ts`.

## Random data and known vulnerabilities

`cargo test` also gives random data to the code that reads input from outside (`src-tauri/src/fuzz.rs`), for a moment on every pull request and for longer every week. If a test fails it prints `FUZZ_SEME`: run it again with `FUZZ_SEME=123 cargo test fuzz::name`. For a longer run, use `FUZZ_SECONDI=60 cargo test fuzz`.

To measure file transfers with a distant server, run `cargo test --test velocita -- --include-ignored --nocapture` in `src-tauri`: it adds 40 ms of round trip and prints the times. `cargo test --test ssh velocita -- --ignored --nocapture` does the same with a real OpenSSH server.

`npm run vulnerabilita` checks every dependency against [OSV.dev](https://osv.dev). A known vulnerability blocks the pull request: update the dependency. If no update exists and Shellhen is not affected, add an exception to `scripts/vulnerabilita-eccezioni.json`, with the reason and an expiry date:

```json
[{ "id": "RUSTSEC-2026-0000", "motivo": "Why Shellhen is not affected", "scade": "2027-03-31" }]
```

## What happens next

- For contributors from outside, the maintainer reads the changes and then starts the automatic checks.
- The checks must pass on Linux, Windows and macOS. ARM and Intel Macs are built and tested after the merge, on `main` and on releases.
- The maintainer must approve, and every open comment must be resolved. New commits need a new approval.
- The pull request is merged as a single commit. Nobody pushes directly to `main`.

## Changes that get extra care

- `.github/`, `scripts/`, `src-tauri/build.rs` and the Tauri configuration: they run code on the build machines.
- New dependencies: explain why they are needed. Only the licenses allowed in `scripts/licenze.mjs` are accepted.
- Anything touching passwords, keys, host verification or downloads.

Read [LEGAL.md](LEGAL.md): no code, icons or text taken from other clients. Contributions are accepted under the [Apache License 2.0](LICENSE).
