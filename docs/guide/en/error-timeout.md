# The computer is not answering

The request went out and nothing came back. The computer is off, it is on another network, or a firewall drops the requests without saying so.

## What to do

1. Check that the computer is on and connected to the network.
2. An address that starts with `192.168.` or `10.` works only inside its own network. If you are elsewhere you need a VPN.
3. Check **Address** and **Port** in the connection: right-click, then **Edit…**.
4. If it is a rented server, look in the provider's control panel to see whether it is on and whether the firewall lets the SSH port through.
5. Try from another network, for example with your phone: some public networks block SSH.

On the **Your connections** page, the **Check which respond** button tries them all at once.
