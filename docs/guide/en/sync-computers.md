# The same data on several computers

Connections, identities, recipes and folder defaults live in an encrypted file, in a place of yours: a synced folder, a USB stick or your own server. The Shellhen project receives nothing.

## The first computer

1. Open **Settings**, then **Backups**. Next to **The same data on several computers** press **Open…**.
2. Choose **Where to keep the file** and press **Continue**.
3. Type a passphrase of at least 12 characters twice. Four or five random words are fine.
4. Look at what goes into the file, then press **Merge**.

> If you lose the passphrase the file can no longer be opened, and nobody can recover it. The data stays on the computers that already have it.

## The other computers

1. Follow the same steps and choose the same folder, or the same file on the server.
2. Type the same passphrase.
3. Check what is coming, then press **Merge**.

## Afterwards

- With a folder the file updates by itself while the app is open. With a server press **Sync now** when you want.
- You can work offline on several computers: when they are back, the changes are merged item by item.
- If the same item changed on two sides, you choose which one to keep. The same goes for an item deleted on one side and changed on the other.
- Deletions, commands that start on their own, address changes, connections in the clear and other delicate changes always wait for your yes.
- Recipes that come from another computer are read again before you use them.

- If you use the vault and it is locked, the automatic update waits until you unlock it. **Sync now** asks you to unlock it.

## What stays out

- Passwords and S3 secret keys, unless you turn on **Passwords too**. Whoever has the file and the passphrase would have them all. A password changed on its own leaves with the next change, or with **Sync now**.
- Which item to use from a password manager: you choose it on each computer, and a password coming from the file does not take its place.
- Private key files: the file only says where they are.
- This computer's preferences, the recordings and the history.
- Connections that follow `~/.ssh/config` and those of the team catalog.

## If something goes wrong

- The folder cannot be found: connect the USB stick or the network disk. The data on this computer stays where it is.
- The file is damaged or the passphrase is wrong: Shellhen stops and does not touch it.
- A new file with another passphrase: press **Disconnect…** on every computer, move the old file away and start again.

## Reading the file without Shellhen

The file `shellhen.age` uses the open age format, with a passphrase. With the `age` program you read it like this:

```
age -d shellhen.age > data.json
```

Inside is the JSON of **Export everything**, so it also works with **Import everything**. These are its parts:

- `sessions`, `identities` and `recipes`: the lists, one object per item, each with its `id`.
- `settings.folders`: the folder defaults, named after the folder path.
- `passwords`: only if you turned them on. The name is the `id` of the connection, or `identity:` and the `id` of the identity.
- `sync`: used for merging. `seen` says up to which change of each computer the file is current; `marks` says which computer wrote each group of fields, and when.

The file `data.json` is not encrypted: delete it as soon as you are done.
