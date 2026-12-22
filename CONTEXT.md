# CryTerm

A desktop SSH client whose hosts and keys belong to one user and follow them across devices through a server they run themselves.

## Language

**Vault**:
The user's encrypted collection of **Hosts** and SSH keys. There is exactly one per user, and only the **Master Password** opens it.
_Avoid_: Account, keychain, store

**Host**:
A remote machine the user connects to over SSH, together with what is needed to connect to it.
_Avoid_: Server, connection, machine

**Group**:
A name under which the user gathers **Hosts** that belong together. A **Host** is in one Group or in none, and Groups do not contain each other.
_Avoid_: Folder, tag, category

**Session**:
One live SSH connection to a **Host**, shown in one terminal tab. It ends when either side closes it.
_Avoid_: Connection, terminal

**Master Password**:
The secret only the user knows that opens the **Vault**. It never leaves the device.
_Avoid_: Login password, passphrase

**Local Copy**:
The encrypted copy of the **Vault** kept on a device, so that it can be opened without the **Sync Server**.
_Avoid_: Cache, offline mode

**Sync Server**:
The self-hosted service that carries the **Vault** between devices and only ever sees it encrypted. SSH connections never pass through it.
_Avoid_: Server, backend, cloud

**Area**:
One of the parts of the app that the navigation leads to, such as Hosts or Keys. An Area whose feature does not exist yet is shown as upcoming.
_Avoid_: Page, section, module

**Monitor**:
A small live picture of the terminal of a **Session**, shown outside its tab. It can be looked at but not typed into, and exists only as long as the **Session**.
_Avoid_: Preview, thumbnail, miniature

**Command Palette**:
The search field, reachable by keyboard from everywhere in the app, that finds **Hosts**, open **Sessions** and commands and runs what is chosen.
_Avoid_: Search, launcher, quick open
