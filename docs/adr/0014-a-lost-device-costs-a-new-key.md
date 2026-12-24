# Removing a device and reporting it lost are two things

A removed device is shut out by the Sync Server and locks its vault as soon as it gets in touch while unlocked. From then on, only the recovery code opens the vault there. It does so only on a notice that another device it knows has authenticated with its own key, so that a malicious server cannot lock devices out. It does not delete the vault, because whoever has a stolen, unlocked device can remove the others before it is reported. That is enough for a computer the user sells, if they delete the vault there themselves. If a device is reported lost, the vault also gets a new key and a new recovery code, and CryTerm lists the SSH keys to replace on the hosts. Whoever has the device may have taken the old key from an open vault, and could read newer states with it if they ever got at the server or one of its backups. The other devices receive the new key without another approval. The exception is a device that was offline so long that it does not know the one the key comes from: it asks for approval again and keeps its vault meanwhile.

## Considered Options

- **A new key for every removal**: one rule for all cases, but makes the recovery code the user wrote down useless each time, even without any danger.
- **A removed device deletes its vault**: leaves nothing on a computer the user sells, but a thief could make all other devices delete theirs.
- **A removed device asks before it deletes its vault**: loses nothing even if the thief has made a new recovery code before, but leaves the vault open on a stolen device that was removed.
- **Never a new key**: much less to build, and enough unless someone captures both the device and the server.

## Consequences

- Shutting out and a new key protect only what is written afterwards. What was on the device counts as known, so the SSH keys have to be replaced either way.
- A removed device keeps its vault, encrypted. One that never gets in touch again does not lock it for that either.
- If a thief makes a new recovery code before removing the other devices, the user cannot open the vault there any more unless they have written that code down. That leaves a backup.
- Whoever opens the vault of a removed device with the recovery code can go on using it there, without sync.

_Decided 2026-12-23, locking instead of deleting 2026-12-24 · meyden92_
