# A new device gets the vault key from an existing one

With sync, signing in takes the place of the master password: the user signs in once on a new device, and a device that already has the vault passes on the key after both show the same number and the user confirms that on both. The new device asks as well, because a malicious server could otherwise hand it a foreign vault and so get at the entries that were already on it. The first device needs no approval, and without any device left the recovery code opens the vault. A sign-in service only says who the user is and hands out nothing to decrypt with, so signing in alone could only be enough if the Sync Server held the key.

## Considered Options

- **The Sync Server holds the key**: signing in is all it takes and nobody can lock themselves out, but whoever gets hold of the server can read every SSH key, and so can the person who runs it.
- **The master password on every device**: needs no second device, but the server would store something the password can be guessed against, and the user would have a password on top of signing in.
- **A one-time code from an existing device**: just as safe and with simpler cryptography, but has to be typed in.

## Consequences

- Whoever loses all devices and the recovery code loses the vault. Neither the sign-in service nor the person who runs the server can help. All that is left then is to sign in, delete it from the server and start with an empty one.
- Whoever controls the sign-in service can pose as the user and ask for approval, but gets nothing before that, not even the encrypted vault. The number and the user's confirmation are what stops them.

_Decided 2026-12-23 · meyden92_
