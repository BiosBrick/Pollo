# The keychain does not save

Shellhen keeps passwords in the system keychain, unless you chose otherwise. If the keychain does not respond, the password is not saved anywhere: you will be asked again.

## What to do

1. On macOS, unlock the keychain and allow Shellhen when the system asks.
2. On Linux you need a service such as GNOME Keyring or KWallet, running and unlocked.
3. On Windows, passwords are in Credential Manager: check that a company policy does not prevent it.
4. Try the connection again and tick **Remember in the keychain** once more.

The connection still works: the only difference is that you type the password every time.

If this computer has no keychain, you can [use the vault](password-vault.md).

## If the key has changed

The keychain also holds the key that encrypts the versions of files, the command history and the data of the **Server check-up**. If it was lost, that data can no longer be read: this happens for example when copying Shellhen's files to another computer.

- For the history, in Settings press **Delete everything…**: the new one starts empty.
- For the check-up of a server, press **Delete the pictures…** in its result.

Nothing changes on the servers.
