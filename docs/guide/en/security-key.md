# Sign in with a security key

A security key is a small device you plug in: the secret part of the key never leaves it, and it signs only when you touch it. Shellhen uses it through the SSH agent, the program that keeps the keys.

> Beta: tested with simulated devices and a real SSH server, not yet with devices on sale. If yours does not work, tell us.

## What you need

- OpenSSH 8.2 or later, on this computer and on the server.
- An agent that can use these devices. The one included in macOS usually cannot: use the one of a full OpenSSH.

## Create the key

1. Plug in the device and open a terminal on this computer.
2. Write the command below. If the device refuses, write `ecdsa-sk` in place of `ed25519-sk`.
3. Type the device's PIN if you are asked, and touch it when it blinks.

```sh
ssh-keygen -t ed25519-sk
```

## Put it on the server

1. Copy the content of the file that ends in `.pub`.
2. On the server, add it as a new line in `~/.ssh/authorized_keys`.

## Give it to the agent

1. Write the command below, with the name of your file.
2. In Shellhen press **New** and create the connection, or change one you have with **Edit…**.
3. Under **Sign-in** choose Agent, then the key. With **Automatic** it is tried with the others.

```sh
ssh-add ~/.ssh/id_ed25519_sk
```

When you connect, Shellhen says when to touch the device. If a PIN is needed, the agent asks for it: never type it in Shellhen.

> Create a second key on another device, or keep another way in: if you lose the only one, you are locked out.
