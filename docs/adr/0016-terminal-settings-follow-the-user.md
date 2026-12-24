# Terminal settings follow the user to every device

The global **Terminal Settings** and the shortcuts are synced and part of a **Backup**, unlike the setting when the **Vault** locks, which stays with each device. A **Host** is synced together with the values of its own, so without this only Hosts that differ would look the same everywhere, and the rest would have to be set up again on each device. If two devices change the same global value, the one that reached the **Sync Server** first applies and the other is dropped, without the **Conflict** that [ADR 0012](0012-devices-merge-and-the-server-only-stores.md) keeps for entries: a wrong font does no harm, and the user sees it at once.

## Considered Options

- **Per device**: needs no merging and suits every screen, but leaves each new device to be set up by hand.
- **Colors, cursor and Backspace synced, font and shortcuts per device**: suits different screens, but the user has to remember what follows them and what does not.

## Consequences

- A font size chosen for one screen applies on all others too.
- Shortcuts are kept separately for macOS and for Windows and Linux, because their keys differ.

_Decided 2026-12-24 · meyden92_
