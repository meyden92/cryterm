# CryTerm

A desktop SSH client whose hosts and keys belong to one user and follow them across devices through a server they run themselves.

## Language

**Vault**:
The user's encrypted collection of **Hosts**, **Identities** and SSH keys. There is exactly one per user. The **Master Password** opens it, and so do the **Recovery Code** and **Quick Unlock**.
_Avoid_: Account, keychain, store

**Host**:
A remote machine the user connects to over SSH, together with what is needed to connect to it.
_Avoid_: Server, connection, machine

**Identity**:
A named set of login details, made up of a user name with a password, an SSH key or both, that several **Hosts** can share. A **Host** uses one Identity or has login details of its own.
_Avoid_: Credential, account, profile

**Agent Key**:
An SSH key whose private part stays in an SSH agent outside CryTerm, such as the one of the operating system or of 1Password. The **Vault** knows only its public part.
_Avoid_: External key, system key, 1Password key

**Agent Forwarding**:
Letting a **Host** ask for signatures with chosen SSH keys of the user during a **Session**, without ever getting the keys. It is off unless the user turns it on for that **Host**.
_Avoid_: Forwarding, key forwarding

**Group**:
A name under which the user gathers **Hosts** that belong together. A **Host** is in one Group or in none, and Groups do not contain each other.
_Avoid_: Folder, tag, category

**Tag**:
A word the user attaches to **Hosts** to find them again across **Groups**. A **Host** can carry any number of Tags.
_Avoid_: Label, category, group

**Jump Host**:
A **Host** through which another **Host** is reached. It is an ordinary Host and can itself be reached through a Jump Host.
_Avoid_: Bastion, proxy, gateway

**Host Key**:
The key a **Host** proves its identity with. The user confirms it once, and CryTerm then insists on it for that address and the way there.
_Avoid_: Fingerprint, known host, server key

**Session**:
One live SSH connection to a **Host**, shown in one terminal tab. It ends when either side closes it.
_Avoid_: Connection, terminal

**Quick Connect**:
Opening a **Session** by typing user and address instead of choosing a **Host** from the **Vault**. The Host is not added to the Vault unless the user saves it.
_Avoid_: Ad-hoc connection, temporary host

**Master Password**:
The secret only the user knows that opens the **Vault**. It never leaves the device.
_Avoid_: Login password, passphrase

**Recovery Code**:
A random code, shown once when the **Vault** is set up, that opens it when the **Master Password** is forgotten.
_Avoid_: Recovery key, backup code, emergency kit

**Quick Unlock**:
Opening the **Vault** on one device with the fingerprint or face check of its operating system instead of the **Master Password**.
_Avoid_: Biometrics, Touch ID, Windows Hello

**Local Copy**:
The encrypted copy of the **Vault** kept on a device, so that it can be opened without the **Sync Server**.
_Avoid_: Cache, offline mode

**Trash**:
The part of the **Vault** that keeps deleted **Hosts**, **Identities** and SSH keys for 30 days, so that the user can restore them.
_Avoid_: Bin, archive, deleted items

**Backup**:
An encrypted file with the whole content of the **Vault** that the user saves wherever they like. Only the password chosen when it was made opens it, not the **Master Password**.
_Avoid_: Export, snapshot, archive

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
