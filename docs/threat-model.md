# Threat model

What the **Vault** protects, against whom, and where the protection ends. Terms are defined in [`CONTEXT.md`](../CONTEXT.md).

## What is worth protecting

- The private SSH keys: whoever has one can log in to its **Hosts**.
- The saved passwords of **Hosts** and **Identities**: they log in just like a key, and are often valid in other places too.
- The **Master Password** and the **Recovery Code**: each of them alone opens everything else.
- The list of **Hosts** with addresses and user names: it shows an attacker where to go.
- The trusted host keys: whoever can change them can pose as a **Host**.

## Attackers

| Attacker | Protection |
| :-- | :-- |
| Has the device, its disk or a copy of it | Full: cannot read anything without the **Master Password** or the **Recovery Code**. As strong as the password, because guessing can go on offline; the code is too long to guess. The exception is a **Vault** that is kept open across restarts, see below. |
| Has a **Backup** | Full, as strong as the password chosen for it |
| Controls the **Sync Server** or the network to it | Full for the content: cannot read it, and changed data is rejected. |
| Uses the unattended, unlocked computer | Full once the **Vault** has locked itself, none before. The user can switch this lock off, or keep the **Vault** open across restarts, and then has no protection here. |
| Reads the clipboard, logs, crash reports or swapped-out memory | Reduced: secrets stay there as briefly and as rarely as possible. |
| Runs malware under the user's account | Reduced: nothing while the **Vault** is locked, but malware that is present while it is open or being opened can take everything. |
| Controls a **Host** the user connects to | Full for private keys, which never leave the device. None for a password or one-time code the user sends to it. With **Agent Forwarding** it sees the public part of the keys chosen for it and, once the user has approved a key, can sign with it until the **Session** ends, but not while the **Vault** is locked. |
| Has administrator rights on the device, or forces the user to unlock | None |

## Consequences

- If a device was infected while the **Vault** was open, every key in it counts as stolen and has to be replaced on the **Hosts**. Changing the **Master Password** does not help.
- The **Vault** protects a private key only while it is inside. Once the user has copied it or exported it without a passphrase, whoever can read the clipboard or the file has it.
- A **Vault** that is kept open across restarts is only as safe as the operating system account. If the device is stolen, only its disk encryption and login protect the keys. See [ADR 0005](adr/0005-unlocking-without-the-master-password.md).
- An **Agent Key** is protected by its agent, not by the **Vault**: whoever may use the agent may use the key, also while the **Vault** is locked.
- **Agent Forwarding** is only as safe as the **Host** it is turned on for. See [ADR 0007](adr/0007-cryterm-answers-forwarded-agent-requests.md).
- Keys bound to one device's hardware (Secure Enclave, TPM, FIDO2) would limit what malware can take. They are left out, because the keys are meant to follow the user to every device.

_Decided 2026-12-22 · meyden92_
