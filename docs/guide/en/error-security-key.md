# The security key does not sign

The server was ready to let you in, but the device did not answer, or the agent cannot use it.

## What to do

1. Check that the device is plugged in, then connect again.
2. When it blinks, touch it. There is about a minute and a half.
3. If it does not blink, take the key out of the agent and add it again: `ssh-add -d`, then `ssh-add`, with the name of your file.
4. If you chose the key file in the connection, choose Agent under **Sign-in**.

If a PIN is needed the agent asks for it, sometimes in a window behind the others.

How to prepare the device: [Sign in with a security key](security-key.md).
