# Files on a host are edited in other programs, through a plaintext copy

To edit a file on a **Host**, CryTerm puts a **Working Copy** on the disk, opens it in a program of the user's choice and offers to upload it after each save. That gives up a part of [ADR 0003](0003-encrypted-local-copy.md), by which CryTerm writes nothing to disk in plaintext on its own. We accept it because the user already has editors that they know, and because CryTerm is to replace Termius, which works the same way.

A **Working Copy** stays until the user is done with it or CryTerm quits, because CryTerm cannot tell when another program closes a file. Before it deletes changes that are not uploaded, it asks.

## Considered Options

- **An editor in CryTerm**: keeps the file in memory only, but handles nothing but text and replaces no editor the user is used to.
- **Both**: covers everything, but means two ways to edit, and the plaintext on the disk remains.
- **Delete it when the Vault locks**: leaves no plaintext behind a locked **Vault**, but takes the file away while the user still types in the other program.

## Consequences

- A file with secrets, such as a `.env`, is readable for every program of the user's account while it is edited, also while the **Vault** is locked.
- After a crash, a **Working Copy** stays behind until the user decides at the next start, because it may hold changes that were never uploaded.

_Decided 2026-12-24 · meyden92_
