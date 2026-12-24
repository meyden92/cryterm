# CryTerm

A desktop SSH client whose hosts and keys belong to one user and follow them across devices through a server they run themselves.

## Language

**Vault**:
The user's encrypted collection of **Hosts**, **Identities**, SSH keys, **Port Forwards**, **Snippets** and saved **Workspaces**. There is exactly one per user. The **Master Password** opens it or, once it is synced, signing in at the **Sign-in Service**. The **Recovery Code** and **Quick Unlock** open it as well.
_Avoid_: Account, keychain, store

**Host**:
A remote machine the user connects to over SSH, together with what is needed to connect to it.
_Avoid_: Server, connection, machine

**Identity**:
A named set of login details, made up of a user name with a password, an SSH key or both, that several **Hosts** can share. A **Host** uses one Identity or has login details of its own.
_Avoid_: Credential, account, profile

**Agent Forwarding**:
Letting a **Host** ask for signatures with chosen SSH keys of the user during a **Session**, without ever getting the keys. It is off unless the user turns it on for that **Host**.
_Avoid_: Forwarding, key forwarding

**Group**:
A name under which the user gathers **Hosts**, or **Snippets**, that belong together. Each of them is in one Group or in none. Groups do not contain each other, and those of Hosts have nothing to do with those of Snippets.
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

**Port Forward**:
A saved rule that carries connections to a port through a **Host**, over a connection of its own that is not a **Session**. It is Local when the port opens on the user's device, Remote when it opens on the **Host**, and Dynamic when it opens on the user's device and each program names the destination itself.
_Avoid_: Tunnel, forwarding, proxy

**Session**:
One live SSH connection to a **Host**, shown in a terminal of its own. It ends when either side closes it.
_Avoid_: Connection, terminal

**Local Shell**:
A shell on the user's own computer, shown in a terminal like a **Session**. It belongs to no **Host** and needs no login.
_Avoid_: Local session, local terminal, console

**Workspace**:
A tab that shows several **Sessions** and **Local Shells** together. The user can save it under a name in the **Vault** and open it again from there.
_Avoid_: Split view, layout, project, window

**Focus Mode**:
The view of a **Workspace** that shows one of its terminals large and the others as a list beside it, instead of all next to each other.
_Avoid_: Zoom, maximized, full screen

**Broadcast**:
Sending what the user types or pastes to all terminals of a **Workspace** at once, except those the user has taken out.
_Avoid_: Multi-exec, synchronized input, mirroring

**Production Host**:
A **Host** the user has marked because a mistake on it does real damage. CryTerm holds back every **Risky Input** to it.
_Avoid_: Protected host, live host, critical host

**Risky Input**:
Something the user is about to send to a **Production Host** that CryTerm sends only after they confirm it: several pasted lines, a **Snippet**, or a command that matches a pattern of CryTerm or of the user. It catches mistakes and is no protection against an attacker.
_Avoid_: Dangerous command, blocked command

**Terminal Settings**:
How a terminal looks and behaves: its **Theme**, font, font size and cursor, and what Backspace sends. They apply on all devices of the user, to every **Local Shell** and to every **Host** that has no value of its own.
_Avoid_: Profile, preferences, appearance

**Theme**:
A named set of colors for the terminal that comes with CryTerm. The user chooses one, but does not change its colors. The rest of the app always looks the same.
_Avoid_: Color scheme, palette, skin

**Quick Connect**:
Opening a **Session** by typing user and address instead of choosing a **Host** from the **Vault**. The Host is not added to the Vault unless the user saves it.
_Avoid_: Ad-hoc connection, temporary host

**Snippet**:
One or more shell commands that the user keeps in the **Vault** under a name, to use them in a **Session** or on several **Hosts** without typing them again.
_Avoid_: Command, script, macro

**Variable**:
A named gap in a **Snippet** that the user fills in each time they use it. The Snippet can suggest a value for it.
_Avoid_: Placeholder, parameter, argument

**Master Password**:
The secret only the user knows that opens a **Vault** without sync. It never leaves the device.
_Avoid_: Login password, passphrase

**Recovery Code**:
A random code that opens the **Vault** when the **Master Password** is forgotten or, with sync, when neither another device nor signing in can help. Every new Master Password and, with sync, every new key of the Vault comes with a new one, shown only until the user has written it down.
_Avoid_: Recovery key, backup code, emergency kit

**Quick Unlock**:
Opening the **Vault** on one device with the fingerprint or face check of its operating system instead of the **Master Password** or signing in.
_Avoid_: Biometrics, Touch ID, Windows Hello

**Local Copy**:
The encrypted copy of the **Vault** kept on a device, so that it can be opened without the **Sync Server**.
_Avoid_: Cache, offline mode

**Trash**:
The part of the **Vault** that keeps deleted **Hosts**, **Identities**, SSH keys, **Port Forwards**, **Snippets** and saved **Workspaces** for 30 days, so that the user can restore them.
_Avoid_: Bin, archive, deleted items

**Backup**:
An encrypted file with the whole content of the **Vault** that the user saves wherever they like. Only the password chosen when it was made opens it, not the **Master Password**.
_Avoid_: Export, snapshot, archive

**Sync Server**:
The self-hosted service that carries the **Vault** between devices and only ever sees it encrypted. SSH connections never pass through it.
_Avoid_: Server, backend, cloud

**Sign-in Service**:
The service, such as Pocket ID, that tells the **Sync Server** who the user is. Signing in there opens the **Vault** only on a device that went through **Device Approval**.
_Avoid_: Account, login server, identity provider

**Device Approval**:
Letting a newly signed-in device have the **Vault** by confirming, on it and on a device that already has the Vault, that both show the same number. The first device needs none.
_Avoid_: Pairing, linking, verification

**Conflict**:
Two different values for the same detail of an entry in the **Vault**, set on two devices that did not know of each other's change. One applies, and the other is kept until the user chooses.
_Avoid_: Collision, duplicate, merge error

**History**:
The past changes of one entry in the **Vault**: what changed, when and on which device. The user can bring back single values from it.
_Avoid_: Versions, log, audit trail

**Area**:
One of the parts of the app that the navigation leads to, such as Hosts or Keys. An Area whose feature does not exist yet is shown as upcoming.
_Avoid_: Page, section, module

**Monitor**:
A small live picture of the terminal of a **Session**, shown outside its tab. It can be looked at but not typed into, and exists only as long as the **Session**.
_Avoid_: Preview, thumbnail, miniature

**Command Palette**:
The search field, reachable by keyboard from everywhere in the app, that finds **Hosts**, open **Sessions**, **Port Forwards**, saved **Workspaces**, **Snippets** and commands and runs what is chosen.
_Avoid_: Search, launcher, quick open

**File Pane**:
One of the two halves of the **Area** Files. It shows the folders of this device or of one **Host**, whose connection both File Panes and the **Transfers** share and which is not a **Session**.
_Avoid_: Column, side, panel, SFTP session

**Working Copy**:
The unencrypted copy of a file of a **Host** that CryTerm keeps on this device while the user edits the file in another program.
_Avoid_: Local copy, temporary file, download

**Transfer**:
One order to copy files or folders from one place to another, where each is this device or a **Host**. From **Host** to **Host** it always passes through this device. The **Area** Files lists it with its progress until the user clears it or CryTerm quits.
_Avoid_: Copy job, upload, download, sync
