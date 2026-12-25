# Let an AI agent work

An AI agent asks for a command, you read it and decide. Passwords, keys and the address stay in Shellhen. For now it works on macOS and Linux.

## Connect the agent

1. On the connections page press **AI agents**.
2. Turn on the connection you need and choose the **Name for the agent**: it is the only thing it will see of that server. In production there is one more confirmation.
3. Open **Connect an agent** and copy the text into the MCP server configuration of the program you use.
4. Restart that program, if it asks. When the agent uses Shellhen, its name appears on the page.

## Answer

1. Read the whole command, with the warnings below it.
2. Press **Refuse** or **Run once**.
3. For the commands that only read you can press **Yes, and allow reads**: for one hour, on that connection, that list starts without asking. In production you are always asked.
4. If the vault is locked, a question to unlock it appears: with **Not now** the command does not start.
5. In the list below, open a command to read **What the agent received**.

**Stop everything** interrupts the commands, disconnects the agents and turns the connections off. Closing the tab does the same. The commands stay in a recording, which you can turn into a guide.

> A server can hold sentences written to trick the agent. Approve only commands you understand and expect.

## What the agent can read

- The output of every approved command, up to 32 KB. If it uses a service on the internet, it can send it there.
- The address, user and passwords of the connection, IP addresses and recognized secrets are covered. Something may slip through: do not approve reading files with passwords.
