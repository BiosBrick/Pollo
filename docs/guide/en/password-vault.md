# Choose where passwords are kept

Saved passwords normally stay in the system keychain. You can move them to a vault with a master password, or take them from the password manager you already use.

## Use the vault

The vault is an encrypted file on this computer. It is useful where there is no keychain, or if you want an extra lock.

1. Open Settings and look for **Where passwords are kept**.
2. Press **Move to the vault…** and choose a master password of at least 12 characters.
3. Shellhen copies every item, reads it back and only then removes it from the keychain.

> Nobody can recover the master password. If you forget it, the saved passwords have to be typed again, and the file versions and history already saved can no longer be read.

To go back, press **Move back to the keychain…**.

## When it locks

- After 15 minutes without using Shellhen. Change the time in **Lock when I am not using Shellhen**.
- When the computer sleeps: before it on macOS, on waking up on Windows and Linux.
- When you press **Lock now** and when you close the app.

If a connection needs a password, a question to unlock the vault appears. With **Not now** you can type the password by hand. Connections already open carry on, but S3, WebDAV and FTP need the password later too: a copy in progress may stop and wait for you to unlock. Tunnels and automatic reconnections ask nothing and stop. Commands of an AI agent wait for you to unlock: with **Not now** they do not start.

Unlocking with Touch ID or Windows Hello is not there yet.

## Use a password manager

It works with 1Password, gopass, pass, and with Bitwarden through `rbw`. You need their command-line program, already installed and connected to your account.

1. Open **Edit** on a connection, then **Sign-in**. Or open an identity.
2. Under **Password manager** press **Choose…**.
3. Type the **Password item**. For 1Password it is an address such as `op://Server/web/password`.
4. If the server asks for a code, also type the **Two-factor code item**.

Shellhen asks the manager for the password every time it connects, and does not save it. It also asks when an AI agent has to run a command, to cover the password in the output. **Export everything** does not include these choices: on another computer they have to be made again.
