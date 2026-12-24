# Threat model

What the **Vault** protects, against whom, and where the protection ends. Terms are defined in [`CONTEXT.md`](../CONTEXT.md).

## What is worth protecting

- The private SSH keys: whoever has one can log in to its **Hosts**.
- The saved passwords of **Hosts** and **Identities**: they log in just like a key, and are often valid in other places too.
- The **Master Password** and the **Recovery Code**: each of them alone opens everything else.
- The list of **Hosts** with addresses and user names: it shows an attacker where to go.
- The trusted host keys: whoever can change them can pose as a **Host**.
- What was written in the open terminals: it can hold secrets that a program has printed. It is kept on this device for the next start, as safe as the keys in the **Vault**, and in no **Backup** and on no **Sync Server**.

## Attackers

| Attacker | Protection |
| :-- | :-- |
| Has the device, its disk or a copy of it | Full: cannot read anything without the **Master Password** or the **Recovery Code**. As strong as the password, because guessing can go on offline; the code is too long to guess. A synced **Vault** has no password to guess: it takes signing in, which the **Sync Server** refuses to a device that was removed. The exception is a **Vault** that is kept open across restarts, see below. |
| Has a **Backup** | Full, as strong as the password chosen for it |
| Controls the **Sync Server** or the network to it | Full for the content: cannot read it, and changed data is rejected. Sees which devices there are, when they sync and roughly how large the **Vault** is. Can hold back changes or delete the **Vault** there, but every device keeps its **Local Copy** and notices when it is shown an older state than before. |
| Controls the **Sign-in Service** | Full for the content, as long as the user approves no device they did not sign in themselves: can sign in as the user and ask for **Device Approval**, but gets nothing before it, not even the encrypted **Vault**. Can delete the **Vault** on the **Sync Server**, but every device keeps its **Local Copy**. Together with a stolen device that was not removed, they can open it. |
| Uses the unattended, unlocked computer | Full once the **Vault** has locked itself, none before. The user can switch this lock off, or keep the **Vault** open across restarts, and then has no protection here. |
| Reads the clipboard, logs, crash reports or swapped-out memory | Reduced: secrets stay there as briefly and as rarely as possible. |
| Runs malware under the user's account | Reduced: nothing of the **Vault** while it is locked, but every **Working Copy**. And malware that is present while it is open or being opened can take everything. With **Quick Unlock** it can also ask for the user's finger itself while the **Vault** is locked, and takes everything if the user confirms. |
| Controls a **Host** the user connects to | Full for private keys, which never leave the device. None for a password or one-time code the user sends to it. With **Agent Forwarding** it sees the public part of the keys chosen for it and, once the user has approved a key, can sign with it until the **Session** ends, but not while the **Vault** is locked. A remote **Port Forward** lets it reach the one destination that is entered there, and nothing else. In "Files" it can send any names, links and contents, but nothing outside the folder that the user copies to, and nothing that runs by itself. |
| Uses another account or program on the same computer | None for a local or dynamic **Port Forward**: whoever can reach its port can use it, also while the **Vault** is locked. If it listens on more than this device, that is everybody in the network. |
| Has administrator rights on the device, or forces the user to unlock | None |

## Consequences

- If a device was infected while the **Vault** was open, every key in it counts as stolen and has to be replaced on the **Hosts**. Changing the **Master Password** does not help.
- The **Vault** protects a private key only while it is inside. Once the user has copied it or exported it without a passphrase, whoever can read the clipboard or the file has it.
- A **Vault** that is kept open across restarts is only as safe as the operating system account. If the device is stolen, only its disk encryption and login protect the keys. See [ADR 0005](adr/0005-unlocking-without-the-master-password.md).
- A request for **Quick Unlock** that the user has not caused has to be cancelled, because the system does not tell reliably which program asks.
- If a device is lost, every SSH key counts as stolen if the **Vault** was open there. Reporting it lost keeps newer changes from whoever has it, but does not replace the keys on the **Hosts**. See [ADR 0014](adr/0014-a-lost-device-costs-a-new-key.md).
- A **Local Shell** can do everything the user can do on the computer. Locking the **Vault** hides it and keeps it from input, but the programs in it go on.
- The question before a risky input on a **Production Host** catches mistakes and is no security boundary. It knows pasted lines and commands that match a pattern, but not what an alias or a script does, a command over several lines, what goes into a full screen program such as `tmux`, or an `ssh` from a **Local Shell** or another **Host**.
- A **Snippet** is no place for a password. The app shows its command openly, also in the History and in a **Conflict**, and what it sends can end up in the shell history of the **Host**.
- **Agent Forwarding** is only as safe as the **Host** it is turned on for. See [ADR 0007](adr/0007-cryterm-answers-forwarded-agent-requests.md).
- A **Host** is not trusted with what it says about its files. CryTerm leaves out names that lead somewhere else, such as `../x`, never writes to where a link leads that the **Host** has sent, shows names as a single line without control characters, and takes over only the rights to read, write and execute. What is in a file the user has copied is up to the **Host**, so the program that opens it needs the same care as with a download.
- A **Working Copy** is not encrypted. It is in a folder only the user can read, but every program of the user can read it, also while the **Vault** is locked. CryTerm never lets the system run one, though its list of such types cannot be complete. It is deleted when the user is done and when CryTerm quits, but stays after a crash until the user decides, because it may hold the only version of a change. A device whose disk is not encrypted gives it away when it is stolen. See [ADR 0015](adr/0015-files-are-edited-in-other-programs.md).
- Neither names nor paths of files are in the log.
- Keys bound to one device's hardware (Secure Enclave, TPM, FIDO2) would limit what malware can take. They are left out, because the keys are meant to follow the user to every device.

_Decided 2026-12-22, sync added 2026-12-23, files added 2026-12-24 · meyden92_
