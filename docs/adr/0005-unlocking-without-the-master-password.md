# The vault can be opened without the master password

Typing the master password at every start would push the user towards a short one, and a short one is what makes a stolen vault readable. After it has been entered once on a device, quick unlock opens the vault there, also after a restart, and the master password is asked for again only every 14 days. Whoever trusts their encrypted disk can go further and keep the vault open until they lock it by hand: the operating system's credential store then holds the vault key, never a file of our own. Both are off by default and apply to one device.

## Considered Options

- **Quick unlock only until the app quits**, as KeePassXC does: leaves nothing on disk that opens the vault, but asks for the master password at every start.
- **No way to stay unlocked**: keeps a stolen, running computer harmless, but adds a second password for a user whose disk is already encrypted.

## Consequences

- While the vault is kept open, its protection on that device is no better than that of the operating system account. Malware running there can read the key at any time.
- Any program under the user's account can ask for the finger with the envelope of quick unlock, also while the vault is locked. The user's confirmation is all that protects the vault key then.
- Without a credential store, as on some Linux desktops, the vault cannot be kept open across restarts.

_Decided 2026-12-22 · meyden92_
