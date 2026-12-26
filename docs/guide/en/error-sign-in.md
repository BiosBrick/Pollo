# Access denied

The server answers, but it does not accept the user name, the password or the key.

## What to do

1. Right-click the connection, then **Edit…**. Under **Connection** check **User name**: on rented servers it is often `root`, `ubuntu` or `debian`.
2. Under **Sign-in** type the password again. The SSH one can be different from the one of the provider's control panel.
3. If you sign in with a key, check that its public part is on the server, for the same user: see [Sign in with a key](sign-in-key.md).
4. If the server accepts only keys, a password will never be enough. Ask whoever runs it to add yours.

## To find out more

Right-click the connection, then **Connect showing every step**: the terminal says which keys it tried and which methods the server accepts.

> Those lines contain addresses and user names. Remove them before sending them to someone.
