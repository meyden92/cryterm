# The vault is a single encrypted file

The vault is stored as one versioned, encrypted file that is replaced as a whole on every change, not as a database with encrypted records. It holds a few hundred small entries, so rewriting it is cheap, and from the outside it shows only roughly how much is in it, not how many entries there are or which of them changed. Changing the master password can encrypt everything again with a new key, so that an old password does not open a newer file.

## Considered Options

- **SQLite with encrypted records**: would suit a later sync record by record, but shows ids, counts and times in plaintext. Entries carry stable ids inside the file, so the sync can still work record by record.

_Decided 2026-12-22 · meyden92_
