# The terminal history survives a restart, encrypted on the device

When CryTerm starts again, the open tabs come back with what was written in their terminals, above the new shell. Until now, nothing a **Host** wrote ever reached the disk. It is now kept in encrypted files of its own beside the vault and only on that device, because it is far larger than the vault, which is replaced as a whole on every change (see [ADR 0006](0006-vault-as-a-single-encrypted-file.md)). What belongs to a tab is deleted when the user closes it.

## Considered Options

- **Restore the tabs and connections, but start with empty terminals**: writes nothing new to the disk, but the user loses sight of what they were doing.
- **Keep the history in the vault**: would follow the user to other devices, but every change of a host would write and send megabytes.

## Consequences

- Secrets that a program has printed, such as the content of a `.env`, are on the disk. They are as safe there as the SSH keys in the vault.
- While the vault is locked, its key is not there to encrypt with. What a **Host** writes in that time is missing if CryTerm ends before the vault is unlocked again.
- Programs do not survive. Only one that runs on the **Host** in something like `tmux` goes on.

_Decided 2026-12-24 · meyden92_
