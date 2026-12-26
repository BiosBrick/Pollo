# Architecture

How Shellhen is put together, for people who want to change it. It takes five minutes.

## Two parts

- **The interface**, in `src/`: TypeScript without a framework, drawn by the system's web view. It shows things and asks questions. `index.html` loads `src/boot.ts`, which reads the settings and then loads `src/main.ts`.
- **The engine**, in `src-tauri/src/`: Rust. It opens connections, reads and writes files, and keeps the secrets.

[Tauri](https://tauri.app) joins them in one program. Comments in the code are in Italian; the name and the first line of each file say what it is for.

## How they talk

| Way | From | Used for |
| --- | --- | --- |
| `invoke("name", { … })` | Interface to engine | A question with one answer. The commands are the functions marked `#[tauri::command]` in `src-tauri/src/lib.rs` |
| `Channel` | Engine to interface | An answer in many pieces: terminal output, progress of a transfer |
| `emit` and `listen` | Engine to interface | Something that happens on its own: a question to the user (`prompt`), a dropped connection (`closed`) |

An error is a text in Italian. The interface shows it with `explain` or `engine`, which translate it, and `src/trouble.ts` finds the help page that explains it.

Terminal output has a limit: the interface confirms what it has drawn (`term_ack`), and the engine stops reading from the server when too much is waiting.

What the interface may ask of Tauri itself (window, dialogs, clipboard) is listed one by one in `src-tauri/capabilities/default.json`.

## What happens when a connection opens

1. A click on a connection creates a `Tab` in `src/terminal.ts`, which calls `connect`.
2. In `lib.rs`, `connect` works out the servers to cross: jump hosts, identities, folder defaults. Their secrets are read later, only if a server asks for them.
3. `ssh::connect` in `ssh.rs` goes through them in order. For each one it checks the host key (`known.rs`), then signs in.
4. If a question is needed, such as a fingerprint or a password, the engine emits `prompt` and waits. `main.ts` shows the window and answers with `prompt_reply`.
5. The connection goes into a list in the engine, under the `connId` chosen by the interface. Every later command uses that name.
6. `shell_open` opens the terminal, and its output arrives on a `Channel`. The file manager calls `sftp_list` instead.
7. `line.rs` watches the line. If it drops, the engine emits `closed` and the tab decides whether to try again.

`ssh.rs` does not depend on Tauri: questions go through a function it receives. This is why the tests in `src-tauri/tests` can use it without a window.

## Where secrets are

Passwords, passphrases and the key that encrypts versions and history go through one module, `secrets.rs`. Behind it there is either the system keychain or the encrypted vault (`vault.rs`), which can be locked. `managers.rs` reads a password from the person's own password manager. `unlock.rs` asks the person to unlock the vault and waits. Never use the keychain directly. The design, in Italian, is in [segreti.md](segreti.md).

## Places that are not SFTP

The file manager, the queue, sync and previous versions only know SFTP. `place.rs` answers those SFTP requests in memory, and passes each one to a `Place`: `shell.rs`, `s3.rs`, `dav.rs` or `ftp.rs`. A new kind of place implements that trait and nothing else changes.

- `Can` says what a place is able to do: permissions, dates, renaming folders, resuming. `place_info` hands it to the interface, which turns off the rest and says why.
- `Link` in `ssh.rs` is the line of a connection, with or without an SSH session behind it.
- `wire.rs` opens the line: proxy or jump host, TLS, certificate check. A certificate accepted by the user is written in `places.json`, one entry for each server, and so is a line in the clear, one entry for each server and the way to reach it; `rdp.rs` keeps the certificates of Remote Desktops there too. `web.rs` adds HTTP for S3 and WebDAV.
- S3 and WebDAV save a file only when it has arrived in full (`seal`), so there is no draft to rename. A copy that stops halfway leaves the file that was there.

## AI agents

An agent's program starts `shellhen mcp` (`mcp.rs`), which speaks MCP on stdin and stdout and knows nothing about your connections. It reaches the app through a local channel (`gate.rs`). `guests.rs` holds the rules: which connections are on, what waits for a yes, limits and covering. It does not depend on Tauri; `agents.rs` joins it to the app and `src/agents.ts` is the page. The threat model is in [agenti-ai.md](agenti-ai.md), in Italian: read it before changing any of these.

## Adding a command

1. Write the work in the module it belongs to, for example `files.rs`, with a test.
2. In `lib.rs` add a short function marked `#[tauri::command]` that calls it, and put its name in `generate_handler!`.
3. Call it from the interface with `invoke("name", { … })`. Tauri turns `connId` into `conn_id`.
4. Write texts for people in Italian inside `tr("…")`, or directly in the error if they come from the engine. Add the English to `src/en.ts`.
5. Run `npm run testi` and `npm run prove:unita`. They stop on a missing translation and on a command that nobody uses.

If the command touches passwords, keys or data that comes from outside, update the page [What is protected, and what is not](guide/en/security.md) and its Italian version.

Treat everything the interface sends as text to check: names that end up in a server command go through `quote` or a check of their own.

## Data shared between people and computers

`devices.rs` merges this computer's data with an encrypted file, and `team.rs` reads a catalog written by others; `src/devices.ts` and `src/team.ts` ask the questions. The design, in Italian, is in [Dati condivisi](dati-condivisi.md). Both decide what may never arrive on its own: a new session field that starts something or lowers a check must be added to `warnings` in `devices.rs` and to `off` in `backup.rs`, which is for imported files, while `plain` in `team.rs` already leaves out whatever it does not list.

## Tests

| Where | What |
| --- | --- |
| `src-tauri/src/*.rs`, `src-tauri/tests/` | The engine, also against a real temporary `sshd` |
| `scripts/prove-*.mjs` | The logic of the interface and the documents, without a window |
| `prove/interfaccia.test.mjs` | The whole app, used like a person would |
| `npm run immagini -- --verifica` | The help, in a browser with a fake engine |
