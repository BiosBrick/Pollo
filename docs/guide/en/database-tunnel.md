# Open a database on the server

A database usually answers only from inside the server. A tunnel brings it to your computer through the SSH connection, without opening it to the internet.

![The window that creates a tunnel, with PostgreSQL already chosen](database-tunnel.webp)

## Open the tunnel

1. First save an SSH connection to the server.
2. In the bar on the left choose **Tunnels**, then **All tunnels**.
3. Press **New tunnel…**. If you have more than one server, choose it and press **Continue**.
4. Leave **To the server** and press the name of the database, for example PostgreSQL. If the port is different, type it.
5. Leave **Listening port** empty: a free one is chosen.
6. Press **Start**.

## Connect your program

1. Next to the tunnel press **Copy address**: it looks like `127.0.0.1:54321`.
2. In your database program use `127.0.0.1` as the server and the other number as the port.
3. Use the user name and password of the database, not those of the server.

The tunnel stays open while Shellhen is running. With **With the app** it opens again at every start.

> While the tunnel is open, any program on this computer can use it. When you are done press **Stop**.
