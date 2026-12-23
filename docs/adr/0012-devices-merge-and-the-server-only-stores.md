# Devices merge changes, and the Sync Server only stores the latest vault

The Sync Server cannot read the vault, so it keeps only its latest state, as one encrypted whole, and accepts a new one only if it builds on that. A device that is behind fetches the latest state and merges its own changes into it, field by field, against the last state both had in common. If two devices changed the same field, the value that reached the server first applies, and the other stays in the vault as a conflict until the user decides, on whatever device. The order at the server counts, not the time of a change, because the clocks of devices can be wrong.

## Considered Options

- **Encrypted records, synced one by one**: transfers less and makes merging easier, but shows the server how many entries there are and which of them change. See [ADR 0006](0006-vault-as-a-single-encrypted-file.md).
- **Ask at once and stop syncing until answered**: leaves no wrong value in effect, but asks just when the user urgently needs a host.
- **Keep both as two entries**: is simple, but leaves the user to compare and clean up.

## Consequences

- Until the user decides, the wrong value can be in effect. CryTerm therefore shows a conflict before connecting as well.

_Decided 2026-12-23 · meyden92_
