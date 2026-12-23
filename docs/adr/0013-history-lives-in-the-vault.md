# The history of an entry lives in the vault, not on the server

Every host, identity and SSH key keeps its last 20 changes inside the vault: what changed, when, on which device, and the value before. The user brings back single values from there. This way the history works offline and without sync, needs no old states on the Sync Server, and disappears together with an entry that is deleted for good. The limit counts changes and not days, because a mistake at a host that is rarely used shows only after months.

## Considered Options

- **Old states of the whole vault on the Sync Server**: need no change to the file format and could reset everything at once, but the history of one entry would mean loading and comparing all of them, and what was deleted for good would live on in them.

## Consequences

- The vault as a whole cannot be reset to an earlier point in time. For that there are backups.
- A replaced password stays in the vault, encrypted like the current one, until 20 newer changes push it out.

_Decided 2026-12-23 · meyden92_
