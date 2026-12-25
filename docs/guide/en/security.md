# What is protected, and what is not

This page says what Shellhen tries to protect you from, where the borders are and what is left out. Every statement describes the code of this version.

> Shellhen is beta software. Nobody outside the project has reviewed its security yet.

## What is protected

- Passwords, passphrases and private keys.
- What you type and receive from servers.
- The files of this computer and those of the servers.
- The list of your servers.

## From whom

- From someone who controls the network and pretends to be your server.
- From someone who reads Shellhen's files, for example in a backup.
- From a server that sends data made to trick the program.
- From someone who sends you a file to import or a link.

## Secrets

- Passwords and passphrases are saved when you type them in a connection or choose to remember them: in the system keychain or, if you choose it, in the vault.
- The vault is an encrypted and authenticated file (AES-256-GCM), with a key derived from your master password (Argon2id). The master password is not kept. While it is unlocked, memory holds the key, the passwords of open S3, WebDAV and FTP connections, which use them all the time, and those of connections turned on for an AI agent, to cover them in the output. When it locks they are erased; a request that has already started finishes with what it has.
- The vault locks after a time you choose and when the computer sleeps: on Windows and Linux only on waking up, so during sleep the key stays in memory.
- If you use a password manager, Shellhen asks it for the secret while connecting and does not save it. It also asks for a connection turned on for an AI agent, and keeps it in memory until that is turned off or the vault locks. Which item to use is written in a readable file, which is neither exported nor imported.
- The vault and the managers are new: no expert has reviewed them yet.
- The part of the program that draws the windows has no command to read SSH, RDP, S3, WebDAV and FTP secrets back. The one exception is the VNC password, which it needs to connect.
- Connections, identities, recipes and settings are readable files, without passwords. On macOS and Linux only your user can read them.
- Previous versions of server files, the command history and the data used to compare servers are encrypted, with the key kept with the saved passwords.
- The administrator password reaches the server only when it asks, never inside a command, and is kept in memory at most.
- When you leave administrator mode, that password is forgotten in every open connection to the same saved server, including the check-up and guides.
- A password you type to repeat a guide is not saved, but on the server it is part of the command, as when you recorded it.
- Existing keys are never overwritten. A key created without a passphrase is not encrypted.

## The border with servers

- The fingerprint of every server is checked against `known_hosts`, the same file OpenSSH uses. If it has changed the connection stops before sign-in, and an automatic reconnection cannot accept it.
- With S3, WebDAV and FTP the certificate is checked against the authorities this computer trusts. If an FTP server does not offer TLS the password is not sent, unless you chose the connection in the clear. Your yes to a connection in the clear is for that server reached that way: with another jump host or proxy Shellhen asks again.
- A Remote Desktop is recognized by its certificate: the first time you confirm it, then it is remembered in a list kept by Shellhen. If it changes, the connection stops before sending the password.
- In a Remote Desktop tab the clipboard passes only when you press a button, one text at a time. Folders, printers and microphone of this computer are never shared.
- Old encryption methods are off. You turn them on, one connection at a time.
- With a security key the secret part stays in the device. The server gets a signature only after your touch, if the key asks for it, and the PIN never goes through Shellhen.
- The server cannot use your keys through ssh-agent or open graphical windows here, unless you turn these features on.
- Tunnels you open here answer only to this computer, but to all of its programs.
- A program on the server can write to your clipboard only if you turn the feature on and allow that server. It can never read it.
- The terminal opens only web addresses, when you click them.

## The commands Shellhen starts

- The server check-up always uses the same commands, which only read and which you can see first. The fixes are written in the terminal: pressing Enter is up to you.
- A command taken from the history is also only written.
- A guide is repeated only on the servers you choose. On the first one every step waits for your click; on the others you are asked for the steps recognized as risky, for those that ended differently and for every step in production.
- The safe change first shows what changes, then applies it as administrator. The return is scheduled on the server: it happens even if the app closes, but it is lost if the server restarts before the confirmation.
- During a safe change the previous copy is on the server, where only root can read it. It is deleted at the end; it stays only if putting things back fails, and Shellhen says where.

## The border between windows and engine

- The window does not load pages or programs from the internet. Only the engine uses networks, files, the keychain and the vault.
- The window can ask the engine only for the commands in a closed list. An automatic check fails if the list holds a command or a permission that is not needed.
- Those commands are enough to do what you do: open terminals, run commands on servers, read folders, copy files. Whoever took control of the window would have the same powers.

## Imported files and links

- Passwords in the files of other programs are not read.
- A connection that comes from a file does not take the identities of this computer. If you import everything, it keeps them only where you already used them for the same server. If the file points one of your connections to another server, or makes it go through another jump host or proxy, its saved password is removed.
- An imported file does not turn on old methods, a shared clipboard or an external program for Remote Desktops. Agent forwarding and X11 windows are shown in the list before you import a connection; **Import everything** does not turn them on and does not take one of your connections out of production.
- A saved password is for the server, and the way to reach it, it was saved with. If `~/.ssh/config` points a linked connection elsewhere, or you go back to an earlier version with another address, it is removed. A tab opened before the change does not receive the new one.
- An imported S3, WebDAV or FTP connection always uses TLS: only you can choose the one in the clear.
- An imported file does not turn on the command history or the automatic logs, does not turn off file versions, and does not change how long they are kept. This also holds for what you chose for a single connection. It does not let a server write to the clipboard and does not remove the question before pasting.
- An imported tunnel does not start on its own with the app: it opens when you use its connection.
- A proxy command, which runs on this computer, starts only after you have read it in full and approved it.
- An imported recipe runs only after you have read it.
- The file with the same data for several computers is encrypted with your passphrase, which stays with the saved passwords. Passwords and secret keys go into it only if you choose so, and which item to use from a password manager never does. Whatever comes from another computer and can run commands, move a server, change the way to reach it, connect in the clear, share the clipboard or lower a check waits for your yes.
- From the team catalog only where the servers are is taken. Commands, keys, tunnels, agent forwarding, old methods, shared clipboards and connections in the clear are ignored, and every update is shown first.
- If you choose a command as the source of the catalog, it runs on this computer only after you confirm it and when you check.
- `ssh://` and `sftp://` links are off. If you turn them on they can carry only an address, and Shellhen always asks before connecting.

## The AI model

- It is optional, runs on this computer, opens no network ports and stops when the app closes, even suddenly.
- It is downloaded when you ask, from a fixed address, and the file is compared with a fingerprint written in the program.
- It reads commands and the servers' answers, so an answer can influence the explanations. The commands in the guide are always the recorded ones.
- When it explains an error it gets the text with recognized secrets already covered, and it can suggest commands. Fixed rules discard some of them and warn about those that can change something. None runs on its own: they are written in the terminal if you ask, and pressing Enter is up to you.

## AI agents

- It is off until you turn on a connection, one at a time, and goes off again when you close the tab or the app. Production has one more confirmation.
- It opens no network ports: the agent's program talks to Shellhen through a channel of this computer, reserved for your user.
- The agent sees the name you choose, never passwords or keys, and the errors it receives are fixed sentences.
- Every command is shown in full and waits for your approval. For one hour you can allow a fixed list of commands that only read, compared character by character; in production you are always asked.
- If the vault is locked, no command of an agent starts until you unlock it. One that has already started finishes.
- In the output, the address, user and passwords of the connection, IP addresses and recognized secrets are covered. Other things may slip through, such as the name of the machine or a domain.
- An output can hold orders written for the agent. It arrives marked as untrusted text, but that is no guarantee: this is why the decision stays with you.
- What the agent reads can leave this computer, if it uses a service on the internet.

## News about new versions

- Shellhen asks once if you want them. Without your yes, no request leaves.
- With your yes, at most once a day it asks GitHub which version is the latest. The request says only "Shellhen": not your version, your system, or anything about you or your servers. Like any website, GitHub sees your network address and the time.
- It shows what is new and the address of the page. It downloads and installs nothing.
- An imported file cannot turn this on.

## What stays on this computer

- Recordings and automatic logs are readable text. Recognized secrets are covered, but some may slip through.
- The Fleet results you save are readable text, with the servers' answers exactly as they came.
- The command history is off until you turn it on. Recognized secrets are covered before saving, but some may slip through: a command typed with a space in front is not kept. The server's files, such as the shell history, are not read.
- The check-up of a server keeps users, ports, services, packages, scheduled jobs and fingerprints of the configuration files, not their content.
- A file opened with your editor, or dragged out of Shellhen, leaves a readable copy in a temporary folder for a while.
- The error log holds no addresses, users, passwords or commands, and is never sent on its own.

## What is left out

- A computer that is already compromised: a program running as your user can do what you do.
- A compromised server: it sees everything you do there, including the passwords you type there.
- FTP, WebDAV and S3 when you choose to use them without TLS: Shellhen warns and asks, then everything travels readable. With S3 the secret key is not sent.
- An invalid certificate that you accept: Shellhen remembers that one, and asks again if it changes.
- Telnet, which is not encrypted. VNC also relies on its own methods, unless it goes through an SSH server.
- External programs: the system Remote Desktop client, the X server, the SSH agent, your editor.
- The commands you run, those you approve for an agent, the recipes you approve and the guides you repeat. Warnings about risky commands follow a list: a command without a warning can still do damage.
- The packages are not signed with an Apple or Microsoft certificate.

## How it is checked

- On every change: automatic tests, random data for the code that reads files and answers, a search for known vulnerabilities in the dependencies.
- Every week the same checks on random data and dependencies, for longer.
- A review by people outside the project is planned before version 1.0. It has not been done yet: once there are results, they will be published here.

Did you find a problem? Do not write it in a public issue: use the [Security tab](https://github.com/BiosBrick/Shellhen/security/advisories/new).
