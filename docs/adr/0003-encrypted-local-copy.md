# Every device keeps an encrypted local copy of the vault

The starting wish was to store no hosts or keys on the PC at all. We keep an encrypted copy on each device anyway, readable only with the master password, because the sync server runs on the same infrastructure CryTerm is used to repair: without a local copy, an outage there would also take away the keys needed to fix it. Nothing is ever written to disk in plaintext.

## Considered Options

- **Memory only, loaded from the server after login**: leaves nothing on the device, but makes every SSH connection depend on the sync server being up.
- **Selectable per device**: covers borrowed machines too, and can still be added if that need turns up.

_Decided 2026-12-22 · meyden92_
