# Signing in unlocks a synced vault

A vault without sync keeps its master password. Turning sync on replaces it: a synced vault has no password. When it is locked, quick unlock opens it, or signing in again at the sign-in service. For that, the device keeps the vault key encrypted, and the Sync Server hands out the counterpart only after signing in. The server never gets the encrypted key and the device does not keep the counterpart, so neither can open the vault alone. Unlocking always asks for a fresh sign-in, because the browser is often still signed in, and anyone at the unattended computer could use that.

## Considered Options

- **A password of its own on every device**: always works offline, but brings back the local password that signing in is meant to replace.
- **No master password anywhere, or no vault without sync**: leaves only one way to unlock to build and maintain, but CryTerm would hardly lock on Linux without sync, or not run without a server at all.
- **No lock at all**: relies on the login to the computer, and leaves an unattended one open.

## Consequences

- While the Sync Server or the sign-in service is down, a locked vault opens only with quick unlock or the recovery code. On Linux, which has no quick unlock, that leaves the recovery code, unless the user has set the vault to lock only by hand.
- Quick unlock on a synced vault does not expire after 14 days, because an outage would then lock the user out.

_Decided 2026-12-23 · meyden92_
