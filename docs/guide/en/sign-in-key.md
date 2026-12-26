# Sign in with a key

A key takes the place of the server's password. It is made of two files: the private one stays on your computer, the public one goes on the server.

![The SSH keys page, with a key ready to install](sign-in-key.webp)

## Create the key

1. At the top right press the key symbol, **SSH keys**.
2. Press **New key…** and keep the suggested name.
3. Choose a passphrase: it protects the key if someone copies the file. Then press **Create**.

## Put it on the server

1. Sign in to the server the way you always have, with a terminal.
2. Go back to **SSH keys** and press **Install on a server…**.
3. Choose the server and press **Install**.
4. Close the tab and open the connection again: now Shellhen tries the key before the password.

## If you already have a key

1. Right-click the connection, then **Edit…**.
2. Under **Sign-in** choose **Key file** and pick the file. PuTTY `.ppk` files work too.
3. Press **Save**.

> Never send the private file to anyone. If a provider asks for a key, they want the public one: copy it with **Copy public key**.
