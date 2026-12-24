# Every device keeps an encrypted local copy of the vault

The starting wish was to store no hosts or keys on the PC at all. We keep an encrypted copy on each device anyway, readable only with the master password (with sync, by signing in instead), the recovery code or quick unlock, because the sync server runs on the same infrastructure CryTerm is used to repair: without a local copy, an outage there would also take away the keys needed to fix it. CryTerm writes nothing to disk in plaintext on its own. There are two exceptions: a private key that the user exports as an OpenSSH file and chooses not to protect with a passphrase, and a file of a **Host** while the user edits it, see [ADR 0015](0015-files-are-edited-in-other-programs.md).

## Considered Options

- **No way to take a private key out in plaintext**: keeps every key inside the vault, but the user could not simply use it elsewhere, such as in a web form. Keys can therefore be copied after a confirmation, and the passphrase of an exported file is optional.
- **Memory only, loaded from the server after login**: leaves nothing on the device, but makes every SSH connection depend on the sync server being up.
- **Selectable per device**: covers borrowed machines too, and can still be added if that need turns up.

_Decided 2026-12-22, second exception added 2026-12-24 · meyden92_
