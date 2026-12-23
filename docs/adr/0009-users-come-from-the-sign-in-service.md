# Signing in to the Sync Server always goes through a sign-in service

To sync, the user enters the address of their Sync Server, and CryTerm opens the sign-in service configured there, such as Pocket ID, in the browser. Any OpenID Connect provider will do, and whoever it lets in may use the server, each with a vault of their own. The Sync Server has no accounts and no passwords of its own, so it does not start without a provider. Syncing is optional, signing in to sync is not. On a new device, signing in alone does not open the vault, see [ADR 0010](0010-a-new-device-gets-the-vault-key-from-an-existing-one.md).

## Considered Options

- **A password in the server's configuration as the alternative**: lets a server for one person run without a provider, but is one more secret for the user and a second way in to protect.
- **User accounts of our own with invitations**: needs no provider, but adds passwords, resets and an administration that a sign-in service already has.

_Decided 2026-12-23 · meyden92_
