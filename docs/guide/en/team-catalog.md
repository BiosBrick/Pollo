# Using the team catalog

One person keeps the list of servers in a shared place, and everyone reads it from there. Everyone signs in with their own access.

## Connecting a catalog

1. Open **Settings**, then **Backups**. Next to **Team catalog** press **Open…**.
2. Type a name and choose **From where** it comes: a file, a file in a Git repository, an https address or the output of a command.
3. Press **Save and check**. You see what is added, changed or removed.
4. Press **Update the catalog**. The connections appear in a folder named after the catalog.
5. Right-click the folder name, then **Folder defaults…**: choose your identity there, once and for all.

## What can be read

- A CSV list with a header row, for example `name,host,port,user,folder`.
- An Ansible inventory in INI format. For other inventories choose **The output of a command** and type `ansible-inventory --list`.
- An `ssh_config` file, a Shellhen file or one from another program.
- A JSON list with `name`, `host`, `port` and `user` for each server. A command from your provider can write it too.

## What stays yours

- Identities, passwords, keys, favorites and tunnels.
- The user, environment, notes and tags you changed yourself.
- A connection removed from the catalog that has something of yours, or that is the jump host of another one or of a folder: it stays, and becomes yours. If the saved password is the only thing of yours it is removed too, and you see it before updating.

## What is never taken

A catalog cannot start programs, use your keys or lower the checks. Commands, variables, tunnels, keys, agent forwarding and graphical windows are left out, and you see it before updating. An S3, WebDAV or FTP connection of the catalog always uses TLS: only you can choose one in the clear. If a server changes address, the saved password and the identity do not follow to the new one.

## Updates

- Nothing changes without your yes. With **Check at every start** you only get a notice.
- A command runs only when you press **Check**.
- If the source does not answer, is empty or has lines that cannot be read, the connections you have stay.
- Git uses the access already set up on this computer. If it asks for a password, the check stops with an error: try the git program first.
