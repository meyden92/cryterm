# CryTerm answers forwarded agent requests itself

A host with agent forwarding gets an agent that CryTerm runs for that session, never the agent of the operating system or of 1Password. It offers only the keys chosen for that host and can do nothing but list them and sign. The first signature with a key needs the user's approval, which then holds until the session ends. We ask ourselves because the agents behind us do not reliably do so: 1Password, for example, by default approves a key for the whole app and for hours, which would include every host we forward to. While the vault is locked, every request is refused, approved or not.

## Considered Options

- **Pass the system agent through**, as `ssh -A` does: no work, but every key in it is open to the host, unasked, and keys in the vault could not be used.
- **Ask for every signature**: gives a compromised host the least, but a run across twenty machines asks twenty times and teaches the user to click without reading.
- **Approve for ten minutes**: limits the time a compromised host has, but interrupts long work.

## Consequences

- A host that is compromised after an approval can use that key, unnoticed, until the session ends, except while the vault is locked. It can never take the key itself.
- Long work on a host that needs a key fails when the vault locks meanwhile.

_Decided 2026-12-23 · meyden92_
