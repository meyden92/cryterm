# CryTerm

A desktop SSH client whose hosts and keys belong to one user and follow them across devices through a server they run themselves.

## Small and fast

| | |
| :-- | :-- |
| 🚀 **0.17 s** | from the start to the window |
| ⚡ **47 ms** | from connecting to a host to the prompt in its tab |
| 📂 **270 MB/s** | up and 280 MB/s down, when copying a file of 500 MB over SFTP |
| 📦 **59 MB** | for the whole app, 19 MB zipped |
| 🧠 **185 MB** | of memory with ten new sessions open, 500 to 550 MB once each holds its full history of 10,000 lines |
| 🔐 **49 KB** | for an encrypted vault with 100 hosts |

<sub>Optimized build of `a7dad5e` on a MacBook Air with M5, 32 GB and macOS 27.3. The host ran in Docker on the same Mac, so a real network adds its own delay. The start is without a vault and takes about 1 s the very first time. Connecting is the median of 30 logins with an Ed25519 key. Copying was measured without the user interface, memory with terminals of 118 columns.</sub>

## Status

Early development. At the first start the app creates an encrypted vault with a master password and a recovery code, and from then on it opens only with the password, unless you [keep it open](#locking) or use [Quick Unlock](#quick-unlock). It keeps hosts, identities, SSH keys and the host keys you trust, can import them from an SSH config, and a [backup](#backup) brings them back. The app connects to the hosts with these keys or a password, shows each shell in a tab and copies [files](#files) between your computer and the hosts. [Port forwards](#port-forwarding) reach services behind a host without a tab. Deleted hosts, identities, keys and port forwards move to a trash, from which they can be restored for 30 days. With a server of your own, a [sync](#sync) keeps the vault the same on all your devices.

## Download

There is no release yet. Until then, a maintainer can start the [Package workflow](https://github.com/meyden92/cryterm/actions/workflows/package.yml), which keeps the packages for 14 days. To download one, sign in to GitHub, open a run and scroll down to "Artifacts". Every [release](https://github.com/meyden92/cryterm/releases) will have the same files:

| File | System |
| :-- | :-- |
| `cryterm-macos-arm64.zip` | macOS 12 or newer on Apple silicon |
| `cryterm-windows-x64.zip` | Windows |
| `cryterm-linux-x64.tar.gz` | Linux, built on Ubuntu 24.04 |

The app is not signed by a developer known to Apple or Microsoft, so both systems warn before the first start:

- **macOS:** move `CryTerm.app` to the folder Applications and open it. macOS blocks it. Then choose "Open Anyway" under System Settings > Privacy & Security.
- **Windows:** unpack the zip and start `cryterm.exe`. When "Windows protected your PC" appears, choose "More info", then "Run anyway".
- **Linux:** unpack the archive and start `cryterm`. For an entry with an icon in the menu of your desktop, run this in the unpacked folder. `~/.local/bin` has to be in your `PATH`:

  ```sh
  install -D cryterm ~/.local/bin/cryterm
  install -D --mode=644 cryterm.png ~/.local/share/icons/cryterm.png
  install -D --mode=644 cryterm.desktop ~/.local/share/applications/cryterm.desktop
  ```

## Crates

| Crate | Contents |
| :-- | :-- |
| `crates/cryterm-app` | The desktop app: a library with the main window, and the `cryterm` binary |
| `crates/cryterm-quick-unlock` | The fingerprint check of macOS: seals a key so that only the user's finger opens it again. The only crate with `unsafe` code, because it calls the system |
| `crates/cryterm-ssh` | The SSH session: connects, also over jump hosts, checks the host key, logs in with a key and carries the bytes of a shell or of a port forward. Also connects for the files of a host, and shows, reads and changes them over SFTP, and reads and writes the files of OpenSSH |
| `crates/cryterm-terminal` | The terminal: its state, the view that draws it and turns keys into input, and the monitor that shows it small |
| `crates/cryterm-files` | Files of this device and of a host in one way: shows, creates, renames, moves and deletes them, changes their rights and copies them between any two of these. Also the copies of files that another program edits |
| `crates/cryterm-ui` | The look of the app: colors, sizes, fonts, icons, theme and shared components |
| `crates/cryterm-vault` | The vault: the encrypted file, what is in it, and opening and changing it with the master password or the recovery code. Also writes, checks and restores backups |
| `crates/cryterm-sync` | The app's side of the sync server: checks its address, signs in through the browser and keeps the vault the same as on the server |
| `crates/cryterm-sync-server` | The sync server: a library with its HTTP interface, and the `cryterm-sync-server` binary |
| `crates/cryterm-sync-protocol` | What the app and the sync server say to each other: types and limits |
| `crates/cryterm-sync-testing` | Sync servers for tests, each with a database of its own, a sign-in service that asks for no password, and devices that keep a vault in sync |
| `crates/cryterm-files-testing` | Hosts for tests that show a folder over SFTP, can break in any way and be hostile |

## Hosts

The area "Hosts" holds the hosts in the vault:

- **New host** and **Edit** open a form in the side panel. A host needs an address and a way to log in: either a login of its own, which is a user with one of the [SSH keys](#ssh-keys) in the vault, a [password](#passwords), both or neither, or an [identity](#identities). Without a name it is called by its address. Enter saves, except in the note, and Escape gives up.
- **Import** takes over hosts from an [SSH config](#import-from-an-ssh-config).
- **Connect through** in the form takes another host as a [jump host](#jump-hosts).
- **Groups** come from the hosts: type a new group into the form of a host, or choose one there. The menu beside the heading of a group renames or dissolves it. Two groups become one when one gets the name of the other.
- **Tags** belong to the hosts as well: Enter or a comma ends one in the form. A click on a tag shows only the hosts that have it, a second tag narrows that down. Its menu renames the tag or removes it from all hosts, also from those in the trash. Two tags become one when one gets the name of the other, and the case of letters makes no difference.
- **Note** is free text about a host. The side panel shows it, also beside a session.
- **Filter** by typing above the hosts. Every word has to be in the name, address, user, group, tags or notes. "production" finds the [production hosts](#production-hosts). Enter connects to the first match, Escape clears the filter.
- **Delete** moves a host to the [trash](#trash). Its open sessions go on.

Connect with "Connect" in the side panel, a double click, Enter or the command palette. A session that is open already keeps its address, a changed one counts from the next connection on.

Before the first login the app shows the fingerprint of the host key and logs in only after "Trust and connect". It keeps the key in the vault and from then on insists on it for this address, port and [jump host](#jump-hosts), whichever host in the vault uses them. If it cannot save your answer, it does not log in.

If a host shows another key, the app does not log in and offers no way around it: someone may be intercepting the connection. If you know that the host was reinstalled, choose "Forget host key" in the side panel. The app then asks again at the next connection. The side panel also shows the type and fingerprint of the trusted keys, in the area "Hosts" and beside a session that is not connected.

"Host keys" in the area "Keys" lists every trusted key with its address, its port, the hosts that use it and the jump host on the way there. There you can copy a fingerprint, or forget a single key, also one of a host that is no longer in the vault. "Import" takes over a whole `known_hosts` file, suggested is the one in `~/.ssh`, and shows what is new in it before anything changes:

- A key counts for the way on which the hosts in the vault reach its address, and for a direct connection if no host has the address. If they reach it in different ways, the key is left out, because the file does not say which machine it means.
- A key that you trust already is never replaced. If the file has another one of the same type for the same place, the app names the line.
- Hashed lines and patterns count for the hosts in the vault only. Revoked keys, certificate authorities and lines that cannot be read are left out.

The app reads a private key from the vault each time it connects and lets go of it as soon as the login is over.

At most four connections are set up at the same time, because servers turn some away if too many come at once. The others wait for their turn, and those that you start yourself come before automatic ones. A connection that waits for your answer holds nobody up.

### Production hosts

Mark a host on which a mistake is expensive with "Production host" in its form, or all hosts of a group in the menu of the group. "Production" then stands beside its name in the list, in the side panel, on tabs and terminals, on the pictures of live sessions, beside its [port forwards](#port-forwarding) and in the command palette. In ["Files"](#files) it stands above the files of the host, and in every question and dialog before something on the host is deleted, replaced or changed. A host that is not saved cannot be marked.

On such a host, the app holds back what is easily sent by mistake, and a bar above the terminal asks for it. `⌘Enter` on macOS and `Ctrl+Enter` elsewhere send it, Escape discards it, and Enter alone does nothing. A typed command then still stands in its line, so you can change it. The app asks about:

- pasted text with a line break, even if that is the last character
- a command that matches a pattern, such as `rm -rf`, `reboot`, `docker compose down` or `drop`, also if it comes from the history of the shell or was completed with Tab

Settings > Production hosts lists all patterns that come with the app, and there you add your own. The words of a pattern have to be in the command in this order, in upper or lower case. `*` stands for any characters within a word, and alone for any number of words: `git push * --force` matches `git push origin main --force`.

A [snippet](#snippets) needs the same confirmation there, whether you insert it or run it and whatever it does. The dialog also shows the line in the terminal that it goes into, because a command you have begun there runs together with it. On several hosts, you confirm it once for all of them. If a host is marked only while it is still connecting, the snippet does not run there, and its terminal says so.

This catches mistakes and is no security boundary. The app only sees what stands in the terminal, so it does not notice:

- what an alias, a script or a shortcut of the shell such as `!!` does
- a command over several lines, of which it only checks the one with the cursor
- a command from the history of the shell or completed with Tab, if you press Enter before the host has shown it
- what you type or paste into a full screen program such as `vim`, which includes everything inside `tmux` and `screen`
- an `ssh` to a production host from a [local shell](#local-shells) or from another host

### Quick connect

To connect without a saved host, type where to into the command palette, also in the one behind "+", and press Enter on "Connect to …":

| Spelling | Example |
| :-- | :-- |
| User and address | `root@example.com`, `root@example.com:2222`, `root@[2001:db8::1]:2222` |
| `ssh` command | `ssh root@example.com`, `ssh -p 2222 -l root example.com`, `ssh atlas` |

- Without a user, the one who is logged in to this computer counts. Of the options of `ssh` only `-p` and `-l` work, and no command can follow the address. If something is wrong, the entry says what.
- If exactly one saved host has this address, port and user, the app connects to that one, with its login and its [jump host](#jump-hosts). After `ssh`, the name of a saved host works as well.
- Otherwise the app asks which [SSH key](#ssh-keys) to log in with and suggests the one last used, unless there is only one. The host sees no other key. "No key" asks for a [password](#passwords), which is not saved.
- No host is added to the vault, only the host key you trust. "Save as host" in the side panel adds it, and its session goes on.

### Jump hosts

A host that this computer cannot reach itself, for example in a private network, can be reached through another host of the vault. Choose that one under "Connect through" in the form. It can lead through a jump host itself, so a way can have any number of them. The form does not offer hosts that would make the way a circle.

- Every host on the way is confirmed and logged in to like any other, with its own user, key and password. Dialogs and messages name the host they are about. The jump hosts see only encrypted data.
- The address of a host counts as its jump host knows it. The same address behind two jump hosts is two machines, so each has a host key of its own.
- Each session has its own connection to the jump hosts, and closing one leaves the others alone.
- Before you delete a jump host, the app names the hosts behind it and the [port forwards](#port-forwarding) that need it. Restoring it brings their way back.
- If a jump host is missing, in the [trash](#trash) or cannot be logged in to, or if the way is a circle, you cannot connect. The side panel says why. The app never tries a direct connection instead.
- A changed way counts from the next connection on.

### Lost connections

When a connected session loses its connection, such as after another network or the sleep of the computer, it connects again by itself, below what was in the terminal. It waits about a second before the first attempt and longer before each further one, up to a minute. The terminal shows when the next one comes, with "Connect now" and "Stop". After `exit`, "Disconnect" or an answer that no further attempt can change, such as a wrong password or another host key, the session stays ended.

- **Nothing is asked by itself.** If the host wants a password that is not saved or a one-time code, the attempts end, and the terminal and its tab show that it waits for you. "Connect" brings the dialog.
- **While the vault is locked,** there are no attempts. The next one comes right after unlocking.
- **It is a new session** for the host: programs that ran there have ended, unless something like `tmux` keeps them. [Approvals for forwarded keys](#agent-forwarding) begin anew.

### Import from an SSH config

"Import" reads `~/.ssh/config`, or another file you choose, and shows the hosts it names with their address, user, port and key file. Includes and defaults from patterns such as `Host *` count, the patterns themselves do not become hosts. Nothing is taken over before you choose "Import … hosts":

- Hosts that are in the vault already, with the same address, port and user, are marked and not chosen, and neither is a host without a user. "Group" puts all chosen hosts into one group.
- The first key file that exists comes along. Hosts that share a file share the key, and the app asks for its passphrase once, or not at all if the key is in the vault already. If you skip it, or the key cannot be read, the host comes without a key.
- Host keys from the `known_hosts` beside the config count as trusted, so the first connection does not ask about them. Revoked keys and certificate authorities are left out. Keys that you have confirmed before stay: if the file has another one of the same type for an address, that one is left out, and the app says so.
- `ProxyJump` becomes the [jump host](#jump-hosts), also a list of them. A jump host that the vault has already is used as it is. The others come along: they cannot be left out as long as a chosen host needs them. A host has one way in the vault, whichever host is behind it. If the config has another one for it, the preview says so.
- `ProxyCommand`, `HostKeyAlias`, `UserKnownHostsFile` and `Match` are not supported. The preview and the summary say so for the hosts they concern, and the host key of a host behind a `ProxyCommand`, with a `HostKeyAlias` or with a `UserKnownHostsFile` is not taken over.
- `LocalForward`, `RemoteForward` and `DynamicForward` are left out. The preview and the summary say so for the hosts they concern. Make them yourself in the area ["Forwarding"](#port-forwarding).

Everything is written to the vault at once. If the vault locks before that, nothing is imported. The app only reads the files and never changes them.

## Identities

An identity is a login with a name, made of a user, an SSH key and a password, that several hosts can share. If one of them changes, you change it in one place. The area "Keys" shows the identities above the keys:

- **New identity** and **Edit** open a form in the side panel, which works like the one for a host. A change counts for all hosts of the identity from their next connection on, and open sessions go on as they are.
- To use one, choose "Identity" instead of "Own login" in the form of a host. The side panel shows the identity of the host, "Show identity" leads to it, and there you see all hosts that use it.
- **Delete** names these hosts and moves the identity to the [trash](#trash). You cannot connect to them until you restore it or give them another login.

## Passwords

A password can be saved in the vault, in the form of a host or of an identity. The form never shows it again, only that it is saved: "Replace" and "Remove" change it, and "Copy" copies it once you confirm it. The clipboard is cleared as after copying a [private key](#ssh-keys).

- The app tries the key first, then the saved password. If the host still wants one, the tab asks and says why. "Save password" saves what you type once the host has accepted it, in the host or in its identity, unless that login has changed meanwhile.
- If the host asks something itself, such as a one-time code, the tab shows its text in a frame. Answers to such questions are never saved.
- A tab in the background only gets a mark until you go there. Switching tabs answers nothing, but discards what you have typed.

The app sends nothing of this before you have confirmed the host key.

## SSH keys

The area "Keys" also holds the SSH keys in the vault:

- **Import files** and **Paste key** take private keys in OpenSSH format: Ed25519, ECDSA or RSA. If a key has a passphrase, the app asks for it once and does not keep it. "Skip" leaves out only this key. macOS hides `~/.ssh` in its file dialog until you press `⇧⌘.`.
- **New key** makes an Ed25519 key. "Copy public key" copies what belongs into `~/.ssh/authorized_keys` on a host.
- **Copy private key** copies the private key as text once you confirm it. The app clears the clipboard after 30 seconds, when it locks and when it quits, unless something else has been copied since.
- **Save as file…** writes the private key in OpenSSH format, protected with a passphrase if you enter one. Without one the file is not encrypted. On macOS and Linux only your user can read the file, on Windows the rights of the folder apply.
- **Delete** moves a key to the [trash](#trash) and names the hosts and identities that use it before. Importing the same key again brings it back.

Importing changes no files. Once a pasted key is saved, the app takes it out of the clipboard, unless something else has been copied since.

## Agent forwarding

Programs on a host, such as `git` or `ssh`, can use keys from the vault without having them. This is off for every host until you turn it on in its form and choose the keys. Do that only for hosts you trust: whoever controls the host can use a key as soon as you have allowed it. A change counts from the next connection on.

- The host sees the public part of the chosen keys, never their names, and gets signatures but no private key. CryTerm answers it itself and leaves the agent of your system alone, see [ADR 0007](docs/adr/0007-cryterm-answers-forwarded-agent-requests.md).
- The first time a host wants to use a key, a bar above the terminal asks, and says what for. "Allow" applies until the session ends, "Deny" to this request and those that already wait for the same key. The bar never takes the keyboard. To answer without the mouse, choose "Answer key request" in the command palette; Escape goes back to the terminal.
- While the vault is locked, the host gets no signature, not even with a key you have allowed, so long work that needs one fails then. After unlocking, what you have allowed applies again.

If the host does not allow agent forwarding, the tab says so.

## Port forwarding

A port forward carries the connections of other programs through a host, without a tab. The area "Forwarding" holds them. There are three kinds:

| Kind | Listens on | Leads to |
| :-- | :-- | :-- |
| Local | This device | One destination that the host can reach, such as a database in its network |
| Remote | The host | One destination that this device can reach, such as a web server you are working on |
| Dynamic | This device | Whatever the program asks for, as a SOCKS5 proxy without a password. The host looks up the names |

- **New port forward**, **Edit** and **Duplicate** open a form in the side panel. Without a name, it is called by its ports. The address of a destination counts as the side that connects to it knows it, so `127.0.0.1` in a local port forward is the host itself.
- A port listens on `127.0.0.1` unless you choose another address, so only programs on the same computer can use it. The form warns about any other address: a port has no password.
- **Start** and **Stop** are in the list and in the side panel. A double click, Enter and the [command palette](#keyboard-shortcuts) do the same. Any number can run at once, each with a connection of its own.
- If the host asks something, a dialog does so as [for a session](#passwords), and says which port forward it is for. If it cannot start, the list says why.
- A change counts from the next start on. The side panel says so while the port forward goes on with the former values.
- **Delete** stops it and moves it to the [trash](#trash). If another device deletes it, it stops here as well. It goes on if only its host is deleted, but cannot start again without it.
- **Locking** leaves running port forwards alone: every program and every user of this computer can still use their ports. Those that are still connecting stop.

With "Reconnect automatically", a port forward that was running connects again when the connection is lost: after 1 second at first, and later about once a minute. Until then, programs are refused at once. This has limits:

- Nobody is asked anything meanwhile. If the host wants a password that is not saved or a one-time code, the port forward ends, and "Start" asks. It ends as well if the host rejects the login or [shows another host key](#hosts) than the one you trust.
- While the vault is locked, it waits, and tries at once after unlocking.
- A port forward that has ended by itself is marked at "Forwarding" in the sidebar until you start it again or choose "Dismiss" in the side panel.

A running port forward only says that the host is there. Whether the destination answers shows when a program uses it: the side panel tells how many connections are open, how much has gone through since the start, and what went wrong last. The list shows a warning until another connection gets through. None of this is saved.

If more than 4 MB wait for a program that reads nothing for 10 seconds, it loses its connection, because it holds up the others of the same port forward. It may stay if it is the only one, except in a remote port forward, where CryTerm cannot see whether others are waiting.

## Trash

"Undo" right after deleting takes the deletion back. Later, the area "Trash" does, which holds deleted hosts, identities, keys, workspaces, port forwards and snippets for 30 days:

- **Restore** brings an entry back as it was, a host also into its group. If the key or the identity it uses is in the trash as well, or the host of a port forward, the app asks whether that comes back too. With a workspace, it asks the same about its hosts. The app does not connect to a host whose key or identity is in the trash.
- **Delete for good** and **Empty trash** ask first. After that, only a backup can bring it back. Hosts that used a deleted key are left without one, and those that used a deleted identity keep only its user. Hosts behind a deleted [jump host](#jump-hosts) cannot connect until you choose another way for them, and [port forwards](#port-forwarding) cannot start without theirs. The host keys you trusted stay, because they belong to an address and not to a host: use "Forget host key" before you delete the last host with that address. Only those that counted behind a deleted jump host go with it. A host deleted for good disappears from the workspaces, and a workspace without any terminal left goes with it. A port forward stays, but needs another host. The question names all of these hosts, workspaces and port forwards.

What has been in the trash for more than 30 days is deleted for good when the vault is unlocked, and once a day while it stays open. If the clock of the computer was set back after deleting, the app waits until the 30 days are really over.

## Where the vault is stored

The vault is a single encrypted file, `vault.cryterm`, in the data folder of the user:

| System | Folder |
| :-- | :-- |
| macOS | `~/Library/Application Support/CryTerm` |
| Windows | `%APPDATA%\CryTerm` |
| Linux | `$XDG_DATA_HOME/CryTerm`, by default `~/.local/share/CryTerm` |

On macOS and Linux only the user can read the file. `vault.cryterm.lock` beside it is empty and keeps a second CryTerm from opening the same vault. `vault.cryterm.tabs` and the files `vault.cryterm.terminal-…` hold what comes back [after a restart](#after-a-restart), encrypted like the vault. If one of them is damaged, only what it holds is missing.

Development builds use the folder in the environment variable `CRYTERM_DATA_DIR` instead, if it is set. `just dev` sets it to `.dev/data`, which Git ignores, so that your own vault stays untouched. `just run` does not. Release builds ignore the variable.

The master password or the recovery code opens the file. If both are lost, nobody can read it any more.

- **Change the master password** under Settings > Master password. This needs the current one.
- **Forgot your password?** on the lock screen sets a new master password with the recovery code.
- **Restore a backup** in the setup and on the lock screen makes a new vault from a [backup](#backup).
- **Start over** on the lock screen deletes the vault for good and begins with the setup. It also works if the file is damaged. Of a synced vault, only this copy goes, with what has not been synced yet.

With every new master password there is a new recovery code, and the old one stops working. The app shows it until you have typed a part of it back. If the vault locks before that, it comes back after the next unlocking.

"Copy" puts the recovery code in the clipboard and asks clipboard histories to leave it out. The app takes it away again after 30 seconds, when the vault locks and when the app quits, unless something else has been copied since.

The [threat model](docs/threat-model.md) says what this protects against and where the protection ends.

## Backup

A backup is one encrypted file with everything in the vault: hosts, groups, identities, keys, workspaces, port forwards, snippets, trusted host keys, the [terminal settings](#terminal-settings), your [keyboard shortcuts](#keyboard-shortcuts) and the trash. What applies to one device alone is not in it: when the vault locks, [Quick Unlock](#quick-unlock) and the programs that open files. Only the password you choose for it opens it, neither the master password nor the recovery code does. If you forget that password, nobody can read the backup any more.

- **Create backup…** under Settings > Backup asks for this password and for the place, and suggests a name with the date of today, such as `cryterm-2026-12-23.cryterm-backup`. The app opens the finished backup again and compares it with the vault, writes it, and reads the file back before it says that the backup is saved. There is one backup at a time, and you can go on working meanwhile. If anything goes wrong, a bar at the top of the window says so; make the backup again then.
- **Restore backup…** under Settings > Backup replaces everything in the open vault. Before that it shows when the backup was made and how many hosts and keys it has, and asks. Nothing is merged. A form for a host, an identity or a port forward that is still open closes, and the question says if something in it is not saved. The master password, the recovery code and the settings of this device stay, and sessions go on. So do port forwards that are the same in the backup; all others stop. The terminal settings and the keyboard shortcuts stay as well if the backup comes from a version of the app that did not back them up yet.
- **Restore a backup** in the setup makes a vault from the backup on a new device, with a new master password and a new recovery code.
- **Restore a backup** on the lock screen does the same and takes the place of the vault that is there, also if that one is damaged. It ends all sessions and port forwards. The old file stays beside the new one as `vault.cryterm.<number>.old` until you have unlocked the new vault for the first time.

In the setup and on the lock screen, the app lets go of a backup that you have opened when you lock, when the computer goes to sleep and after 10 minutes without input. Begin again then.

Keep a backup on another device or drive, because beside the vault it is lost together with it. A drive that is pulled out while the app writes may keep a file `cryterm-backup.<letters>.tmp`. It is encrypted as well and can be deleted.

A newer version of CryTerm restores old backups. An older one refuses a backup of a newer version and asks for an update.

## Sync

With a [sync server](docs/sync-server.md), all devices of a user have the same vault. The server stores it encrypted and cannot read it. The app connects to no server unless you turn this on.

- **Turn on sync…** under Settings > Sync asks for the address of the server and opens the browser to sign in there. Then the app shows a new recovery code. Until you have typed the group of it that the app asks for, nothing has changed, and **Cancel** leaves everything as it was.
- **Sync with a server** in the setup does the same for a new vault, which never gets a master password.

If your vault is on the server already, the new device needs an approval from one that has the vault:

1. On the new device, sign in as above and choose **Approve on another device**.
2. On a device that has the vault, open CryTerm and unlock it. A bar at the top of the window tells about the new device. **Compare…** opens the approval.
3. Both devices show the same number of six digits. Confirm it on both, in any order. If the numbers differ, say so: somebody may be between your devices and the server.

The server cannot read the vault, nor let a device in by itself. An approval ends after 10 minutes, when you cancel it, and when the vault locks on one of the devices. It never begins again by itself. A vault that the new device has already becomes one with that of the others: hosts that look the same become one, and nothing gets lost.

If you have no other device any more, the new one offers two other ways:

- **Use the recovery code** gets the vault without another device. The code never leaves the device and stays valid. After ten wrong ones you have to wait up to an hour.
- **I have neither** deletes the vault on the server for good, once you have typed `delete`. A vault on this device takes its place, otherwise you begin with an empty one, with a new recovery code. If you signed in more than ten minutes ago, you have to sign in again first. Your other devices keep what they have and tell why they need access again.

If the server does not know a device any more, such as after an old backup, **Sign in again** under Settings > Sync brings it back like a new one. It keeps its vault and what it has not sent yet. If there is no vault on the server any more either, **Upload this vault** puts it there again.

Settings > Devices lists the devices that have the vault, with the time of their last contact, and renames them. The server does not get to know the names. **Remove…** ends the sync of a device: the server gives it nothing any more, and its vault locks as soon as it is unlocked and connected. From then on, only the recovery code that the device knew last opens the vault there, also after a restart, and the sync settings offer to turn off the sync and keep the vault, or to delete it. A device locks its vault for this only if another device of yours proves the removal. If only the server says so, the sync stops there and you decide. Nothing deletes the vault there by itself, because somebody with a stolen device could remove your others. Before you give a device away, choose **Start over** on its lock screen as well.

**Report as lost…** is for a device that somebody else may have, also after it was removed. The vault gets a new key, which the other devices take over by themselves, and a new recovery code. Whoever has the lost device can read nothing that changes from then on. They may know what was in the vault before, so the app lists every SSH key and every saved password with the hosts that use them, for you to replace there. **What to replace** in the menu of the device shows the list again.

A lost device can block the sync before you report it, with a vault on the server that no other device can read. Report it all the same: it loses its access even then, unless it has already taken that of this device. If the sync does not go on afterwards, delete the vault from the server as described below, and upload yours again. If the app asks for an approval instead, choose **I have neither**.

**New recovery code…** under Settings > Recovery code changes the key as well, such as when somebody has seen the old code. It takes effect once the server has it, and until then the old code works. If the app ends before you have confirmed the new code, it comes back after the next unlocking. After every new key, [Quick Unlock](#quick-unlock) has to be switched on again on all devices.

From then on, signing in takes the place of the master password, and the old recovery code stops working. A synced vault opens in three ways:

- **Sign in to unlock** on the lock screen opens the browser. You always have to sign in anew there, also if the browser still remembers you, and only as the user the vault belongs to.
- **Use the recovery code** works without the sync server. The code stays valid, and the vault gets no new password.
- **[Quick Unlock](#quick-unlock)** works without the sync server as well.

A change is sent half a second after the last one and appears on the other devices within two seconds. Without a connection the app works as usual, saves on the device and tries again after 1 second at first and later about once a minute. The sidebar shows how it is going, and a click there leads to Settings > Sync with the reason and what you can do. If two devices change the same detail differently, one value applies, and the app marks the entry until you have chosen one. Before it connects to a host or starts a port forward, it asks if that concerns where and how.

**Turn off sync…** under Settings > Sync ends the sync on this device alone. It sends the last changes and keeps the vault. Your other devices list it as no longer syncing. You choose a master password for it and get a new recovery code. Signing in and the former code do not open it any more. Without a connection it works too, but then the last changes stay on this device, and your other devices list it as before until you remove it there. If you have just reported a device as lost, do that again on another one.

**Delete vault from server…** deletes the vault there for good, once you have typed `delete`. Every device keeps its own, which still opens as before, and offers to upload it again or to turn off the sync. If two devices upload theirs, the second one has to join the first.

Terminal settings and keyboard shortcuts are synced as well, and if two devices change the same one, the one that reaches the server first applies. When the vault locks, [Quick Unlock](#quick-unlock) and the programs that open files stay on each device. Restoring a backup into a synced vault replaces it on all devices.

## Terminal settings

Settings > Terminal chooses how terminals look: the theme, the font, its size and the cursor, and what Backspace sends. A preview shows it, and all open terminals change at once, without a new connection. The settings are in the vault, so they apply on all your devices.

- **Theme** is one of eleven, dark and light ones. It only colors terminals, not the rest of the app.
- **Font** offers those with a fixed width that are installed on this device, and JetBrains Mono, which is part of the app. On a device without the chosen font, JetBrains Mono takes its place there, and the choice stays.
- **Backspace** sends `^?` by default. Choose `^H` for hosts that expect it. The host gets to know the character when the shell starts, so its line editing follows only with the next connection.
- **A host can differ** in each of these values: "Change…" beside "Terminal" in its form. What it does not set itself follows the settings. A program in the terminal can still change the cursor and the colors itself.

## Workspaces

A tab can hold several terminals side by side. "Split right" and "Split below" ask what comes into the new half: a host, a [local shell](#local-shells), or a target like in [Quick connect](#quick-connect). You can also drag a tab onto a terminal of the shown tab: a mark shows the half it will take. Or drag it onto the middle of another tab in the bar, which puts both together. At the edge of a tab, it only changes the order. Up to 32 terminals fit into a tab, as long as each has some room.

- Drag the line between two terminals to change their sizes.
- A click or a shortcut goes to another terminal. What you type goes into that one only, and the side panel is about it.
- The menu "…" in the head of a terminal splits it, moves it to a new tab or closes it. With its last terminal, the tab closes.
- Closing a tab with several running terminals asks first.
- "Toggle focus mode" shows the active terminal large and the others as a list beside it, with their states. Click one, use the arrow keys in the list, or go up and down with the shortcuts. All terminals already have the size of the large one, so no text breaks anew when you change. The same command brings the splits back as they were.

### Saving a workspace

"Save workspace" keeps the terminals of the shown tab under a name: which hosts and local shells they are, how the tab is divided, and whether it is in focus mode. From then on, the tab has that name.

- Open a workspace in the area "Hosts" or with the command palette. All its terminals connect at once. If it is open already, the app goes to its tab.
- A workspace is in the vault and so on all your devices. In a smaller window, the terminals share the space in the same proportions.
- A dot in the tab says that it is no longer as it was saved. Nothing is saved by itself: "Save workspace" does it, and nobody else sees what you only try out. If another device changes the workspace, your open tab stays as it is and gets the dot.
- Targets of [Quick connect](#quick-connect) can only be part of it as hosts of the vault. The app names them and saves them along with the workspace, or neither.
- If a host is in the trash or misses something, the other terminals connect all the same, and its own says why. "Reconnect" connects it once that is settled. If your devices [disagree](#sync) on the way to a host, the app asks first, for that host only.
- To rename or delete it, use its menu "…" in the area "Hosts". A deleted one goes to the [trash](#trash).

### Broadcast

"Toggle broadcast" sends what you type and paste to all connected terminals of the tab at once, also to local shells. Each gets it the way its program wants it. A line above the terminals tells how many take part, with "Stop". Those have a frame, and the sign in their head, or in the list of the focus mode, takes one out or back in.

- What you type in a terminal that does not take part goes only there.
- New terminals, those you drag into the tab, and those that lose their connection are out until you take them in. After connecting again, the shell is in another folder.
- With [production hosts](#production-hosts) among them, it asks before it begins. A risky command asks once and names all production hosts it would reach. Until you answer, none of the terminals gets it.
- The mouse wheel stays with its terminal.
- It ends when fewer than two terminals take part, and when the vault locks.

### After a restart

When you have unlocked the vault after a start of the app, all tabs are back as they were, with what was written in their terminals. This also works after an update or a crash.

- Whatever was connected connects again, at most four at once. Nothing asks you by itself: if a host wants a password or a code, its terminal says so, with "Connect".
- What had ended stays so until you choose "Reconnect". Local shells start anew in your home folder.
- A host in the [trash](#trash) shows what was written, but connects only once it is restored. A terminal whose host was deleted for good is gone. Targets of Quick connect come back.
- Programs do not come back, unless they run on the host in something like `tmux`. A broadcast ends as well.
- After a crash, the last 30 seconds of what was written may be missing, and all that has come while the vault was locked. When you quit the app, only the latter is.

This is kept only on this device, in encrypted files [beside the vault](#where-the-vault-is-stored), up to 4 MiB for each terminal. Closing a terminal deletes what was written in it.

## Local shells

"New local shell", or "Local shell" behind "+", opens a shell on this computer in a tab. It starts in your home folder with the shell that you have chosen in the system, on Windows with PowerShell.

When the shell ends, the terminal stays with the reason and "Start again". Closing the terminal ends the shell and the program in it, after a second by force. While the vault is locked, the shell goes on unseen and takes no input.

## Files

The area "Files" shows two folders side by side, on the left of this computer at first, on the right of a host. Each half can show either, also two hosts. "Browse files" in the side panel of a host or a session and in the command palette leads there as well.

The files of a host come over SFTP, which the host has to offer. CryTerm runs no commands there and has the rights of the user it logs in with. It uses a connection of its own, also over [jump hosts](#jump-hosts), which confirms the host key and logs in like a session. All files of a host share it, and it closes when nobody needs it any more. It never connects by itself: after a break, "Connect again" does.

- **Going through folders:** double click or Enter opens a folder, Backspace goes up, and Tab changes to the other half. The path above the files takes you to every folder in it, and the button beside it lets you type one, also with `~`. Letters jump to a name. Hidden files appear with "Show hidden files" in the menu "…".
- **Changing:** the menu of a file renames, deletes and copies its path, the menu "…" creates a folder or an empty file. Dragging onto a folder within the same half moves files, and nothing is ever overwritten that way. Dragging to the other half always copies. Deleted files of this computer go to its trash. **On a host they are gone at once**, so CryTerm asks before and names what goes with them.
- **Permissions…** sets who can read, write and execute, with boxes or as a number such as 644, also for several files. Where they differ, a box shows a dash and stays unchanged until you click it. "Apply to everything in this folder" makes no file executable that was not, and leaves folders open to everybody who can read them.

### Copying

Drag files to the other half, onto a folder, or into the window from another program, or press F5. This is a transfer. It keeps permissions and the time of the last change, and between two hosts the data goes through this computer, because the hosts do not know each other.

- Three transfers copy at the same time, the others wait. They go on in every tab and while the vault is locked. The title bar shows how many there are and whether one needs you, and a click on it leads to the list below the files. Port forwards that have stopped by themselves show there as well.
- If a file exists already, CryTerm asks, with the size and the date of both: "Skip", "Keep both" or "Replace", for this one or for all files of the transfer. The old file stays until the new one is complete.
- What could not be copied is listed with the reason at the end, and "Retry" tries only that again. For a link, what it leads to is copied. Links within a folder stay links.
- If a connection breaks, the transfer stops. "Resume" goes on in the middle of a file, unless that has changed meanwhile. "Cancel" and "Clear" remove what is half done.
- A file that is not complete is called `.cryterm-….part`. If CryTerm could not remove one, for example after a crash, you can delete it.

### Editing files of a host

A double click on a file of a host opens a copy of it on this computer, in the default program for its type. Each time you save it there, CryTerm offers above the window to upload it. "Not now" waits until you save it again. Nothing changes on the host without "Upload".

- If somebody has changed the file on the host since you opened it, CryTerm asks: "Replace" or "Keep both". If it is gone, "Upload anyway" creates it again.
- If the host does not take the file, your changes stay, and "Save as…" puts them anywhere on this computer.
- "Open files" below the halves lists all of these files. "Done" ends one and deletes its copy, and asks before if something of it was not uploaded.
- **Open with…** in the menu of a file lets you choose a program, which then opens all files of this type. The settings list these programs. They belong to this computer and are not synced.
- CryTerm never opens a file that the system would run, such as a script or an installer. It asks for a program to show it with instead.

**These copies are not encrypted.** They are in the cache folder of your user, which other users cannot read, and every program of yours can read them, also while the vault is locked. CryTerm deletes them when it quits and asks before if that loses changes. What a program saves after your answer stays. After a crash they stay as well, because they may hold the only version of a change. The next time you unlock the vault, CryTerm says so, and you can look at them or delete them.

## Snippets

A snippet is a saved command with a name. The area "Snippets" holds them, "New snippet" and "Edit" open the form in the side panel. **Groups** come from the snippets, as they do for [hosts](#hosts). **Filter** by typing above the list: every word has to be in the name, command or group.

**Variables** stand in double square brackets, such as `tail -n [[lines]] /var/log/[[file]]`. The app asks for their values each time and shows what comes out. A default value in the form is filled in already. Values go into the command exactly as you type them, without quoting. **They are no place for passwords, and neither is the command:** the app shows both openly, and the host may keep them in its shell history.

Beside a session or a local shell, the side panel switches between the terminal and "Snippets":

- **Insert**, or Enter in the filter, writes the command into the line and leaves the rest to you. It never runs anything. If a command has several lines and the shell would run them right away, only "Run" is possible.
- **Run** also presses Enter.

The [command palette](#keyboard-shortcuts) finds snippets by name, command and group, and inserts them into the active terminal. If the shell would run the lines right away, it asks first. Without a terminal that takes input, it shows the snippet instead.

"Run on hosts" in the area runs a snippet on several hosts at once, each in a new tab of its own. Up to 4 sessions are set up at a time, the others wait. Filter the hosts in the dialog, for example by a tag for those that you often need together, and tick them one by one or all that are shown in a group. The command runs once, after the first login: a later reconnect does not repeat it. **CryTerm does not know whether it has worked.** Look at the output in the tabs. If a session ends before the command was sent, the tab says so.

## Keyboard shortcuts

They work everywhere in the app, also in the terminal. While the vault is locked, only quitting does, and locking ends the restoring of a backup and deletes a key that [keeps the vault open](#locking).

Settings > Keyboard shortcuts changes or removes every one, also for the commands that have none by default:

| Command | macOS | Windows, Linux |
| :-- | :-- | :-- |
| Open or close the command palette | `⌘K` | `Ctrl+Shift+K` |
| Open a local shell | `⌘T` | `Ctrl+Shift+T` |
| Split right, split below | `⌘D`, `⇧⌘D` | `Ctrl+Shift+D`, `Ctrl+Shift+E` |
| Go to the terminal on that side | `⌥⌘` with an arrow key | `Ctrl+Shift` with an arrow key |
| Show one terminal large, or all of them again | `⇧⌘M` | `Ctrl+Shift+M` |
| Type into all terminals of the tab, or only into one again | `⇧⌘I` | `Ctrl+Shift+I` |
| Save the tab as a workspace | `⌘S` | `Ctrl+Shift+S` |
| Close the terminal, and with the last one its tab | `⌘W` | `Ctrl+Shift+W` |
| Show or hide the side panel | `⌘B` | `Ctrl+Shift+B` |
| Lock the vault | `⌘L` | `Ctrl+Shift+L` |
| Quit | `⌘Q` | `Ctrl+Shift+Q` |
| Copy in the terminal | `⌘C` | `Ctrl+Shift+C` |
| Paste in the terminal | `⌘V` | `Ctrl+Shift+V` |

A shortcut is a function key or a key together with `Cmd` or `Ctrl`, on Windows and Linux also with `Alt`. If the keys belong to another command, the app asks before it takes them away from there. Your shortcuts are in the vault and apply on all your devices, but those for macOS are separate from those for Windows and Linux. While the vault is locked, the default ones apply.

The command palette finds hosts, workspaces, [snippets](#snippets), open sessions, port forwards, areas and commands. It starts or stops a port forward, and [connects](#quick-connect) to a host that is not saved. By default, `Ctrl` without `Shift` belongs to the program in the terminal. On macOS the menu bar shows the commands as well.

Quitting and closing the window ask first if sessions are connected, local shells run, port forwards are running or connecting again, a [transfer](#copying) is not finished, changes to an [open file](#editing-files-of-a-host) were not uploaded, a recovery code is not confirmed yet, the form of a host, an identity, a snippet or a port forward has unsaved changes, or an import is not finished. If a backup is being saved, they wait up to 5 seconds for it and then ask. If it fails meanwhile, the window stays open and says why. "Quit" in the Dock and logging out of the system do not ask. On macOS and Windows they still close the sessions properly. Before the app ends, it waits up to 5 seconds until all changes of the vault are written, uploads of open files are done, half copied files are removed and the local shells have ended.

## Locking

Locking hides everything behind the lock screen and closes the command palette, forms and dialogs. Connected sessions and running [port forwards](#port-forwarding) go on, those still connecting end. Settings > Lock the vault chooses when the vault locks by itself:

- **After inactivity**, the default: after 10 minutes without a key press or a movement of the mouse in CryTerm, or another time from 1 to 60 minutes, and when the computer goes to sleep. What a host writes does not count.
- **When CryTerm quits**: it stays open until then, also while the computer sleeps.
- **Only when I lock it**: it stays open, also after a restart of CryTerm or the computer, until you lock it yourself.

With the first two, the vault is locked after every start. For the last one, CryTerm puts the key of the vault into the credential store of the system: the login keychain on macOS, the Credential Manager on Windows, or the Secret Service on Linux, such as GNOME Keyring or KDE Wallet. **The vault is then only as safe as your user account and the disk encryption of the device.** Without a credential store, this choice is not available. CryTerm never puts the key into a file instead.

If you lock the vault yourself, the key is deleted, and the vault stays locked, also after a restart. After the next unlocking, it is kept open again. Another choice, "Start over" and restoring a backup on the lock screen delete the key as well, and a new master password replaces it. If the credential store does not delete it, the vault still locks, and CryTerm warns that a restart may open it. Delete the entry of CryTerm in the credential store then. Do the same after "Start over" or restoring a backup if the vault file was already damaged when CryTerm started, because it cannot find the key of such a vault.

If the system refuses the key, or does not hand it out within 30 seconds, the vault stays locked. You can type the master password or sign in at any time, also while the system asks. After an update of CryTerm, macOS asks whether the new version may use the key in the keychain. "Always Allow" lets it in until the next update.

## Quick Unlock

On a Mac with Touch ID, Quick Unlock opens the vault with your fingerprint instead of the master password, also after a restart. It is off at first. Settings > Quick Unlock switches it on with your master password, or by signing in if the vault is synced, and off again. If the Mac has no sensor or no fingerprint is set up, the settings say so. On Windows and Linux there is no Quick Unlock yet.

- **The lock screen asks by itself**, once each time it appears and only while CryTerm is the active window. Later, "Use Quick Unlock" asks again. If you have locked the vault yourself, it waits until you come back from another app. After the Mac has slept, it asks once more. You can type the master password or sign in at any time, also while the dialog of macOS is open, which closes as soon as the vault is open. If the fingerprint is faster than you while you type the master password or the recovery code, the terminal waits for a click, so that the rest reaches no host. It does so if you have pressed a key in the last three seconds or there is still text in the field.
- **After 14 days** without the master password, CryTerm asks for it once more, unless the vault is synced and has none. It also does if the clock of the computer was set back to before you last entered it.
- **A new master password switches it off**, and CryTerm offers to switch it on again. "Start over" and restoring a backup on the lock screen switch it off as well.
- **If the fingerprints on the Mac change**, Quick Unlock switches itself off and says so on the lock screen.
- **Together with [Only when I lock it](#locking)**, the key in the keychain comes first and opens the vault without a question. Quick Unlock is for the time after you have locked it yourself.

The key of the vault is in the file `quick-unlock` beside the vault, encrypted for a key that never leaves the Secure Enclave of this Mac. On another device the file opens nothing.

Any program of your user account can ask for your fingerprint with this file. **Cancel every request that you have not caused yourself.** The [threat model](docs/threat-model.md) says more about it.

## Prerequisites

On every system:

- [rustup](https://rustup.rs); it installs the toolchain pinned in `rust-toolchain.toml`
- [just](https://just.systems)
- [cargo-nextest](https://nexte.st)
- [cargo-deny](https://embarkstudios.github.io/cargo-deny/)
- `ssh-keygen` from OpenSSH, which creates the keys for the tests. macOS and Windows ship it; on Debian and Ubuntu it is in `openssh-client`.

`just services`, `just dev` and `just test-e2e` also need [Docker](https://docs.docker.com/get-started/get-docker/) with Compose. They run on macOS and Linux.

In addition:

- **macOS** (arm64): the Xcode Command Line Tools (`xcode-select --install`). They bring `swiftc`, which compiles the part of [Quick Unlock](#quick-unlock) that calls macOS. The full Xcode is not needed.
- **Windows** (x64): the Visual Studio Build Tools with the "Desktop development with C++" workload, and [Git for Windows](https://gitforwindows.org), which brings the `sh` that `just` runs its commands with.
- **Linux** (x64, Wayland or X11): on Debian and Ubuntu, `just linux-packages` installs the packages needed to build.

  Running the app also needs a Vulkan or OpenGL driver and, on Wayland, `libwayland-client0`, which Wayland desktops already ship.

## Commands

| Command | Effect |
| :-- | :-- |
| `just run` | Starts the app with your own vault |
| `just echo` | Opens the terminal view beside its monitor, without a connection, and shows the bytes each key sends. F12 switches to the next theme |
| `just gallery` | Shows the colors, sizes, icons and components of the user interface |
| `just services` | Starts Postgres on `127.0.0.1:55432`, an SSH server to test with on `127.0.0.1:52222` and a second one that only the first can reach, as `hidden-host`, in Docker, and waits until they are ready |
| `just dev` | Starts the services, the sync server on `127.0.0.1:58080`, a sign-in service on `127.0.0.1:58081` that lets you choose one of two users, and the app with [example hosts](#example-hosts). Closing the app stops both servers. |
| `just check` | Checks formatting, lints, and the licenses, sources and known vulnerabilities of all dependencies |
| `just test` | Runs the tests that need no Docker |
| `just test-e2e` | Starts the services and runs the tests that need them |

`docker compose stop` stops the services. The first start creates the key pair for the test host in `.dev/`, which Git ignores. Its user `dev` logs in with that key, there and on `hidden-host`, and the user `guest` only with the password `development-only` and without agent forwarding.

The CI runs `just check`, `just test` and `just test-e2e` on Linux, for every pull request and on `main`, unless only documents have changed. On Windows and macOS, `just test` runs only at night, in the Nightly workflow, if `main` has changed since it last passed. No pull request is tested there, so do that yourself before you open one, or start the workflow by hand for your branch.

The app and the sync server log to stderr. On Windows, a release build has none unless you redirect it, as in `cryterm.exe 2> log.txt`. `RUST_LOG` sets the level, `info` by default. The app leaves out what its dependencies log below `info`, because that contains what the host sends.

### Release a version

1. Set `version` in `Cargo.toml` and run `cargo check`, which updates `Cargo.lock`. The app package and `/info` of the sync server name this version.
2. Start the [Package workflow](https://github.com/meyden92/cryterm/actions/workflows/package.yml) by hand. Only it builds the app in release mode and the image for arm64. It publishes nothing then and keeps the packages for 14 days.
3. Push the tag `vX.Y.Z` of that version. The same workflow then publishes the packages as a GitHub release and the [image of the sync server](docs/sync-server.md). A tag such as `v1.2.0-rc.1` makes a pre-release.

### Example hosts

Development builds can fill a new vault with invented hosts. The environment variable `CRYTERM_EXAMPLE_HOSTS` turns this on and names the key file they log in with, which goes into the vault as well; `just dev` sets it to the key of the test host. `atlas`, `harbor` and `quarry` are the test host and really connect. So do `cellar` and `attic`, which are `hidden-host`: `cellar` leads through `atlas`, and `attic` through both. The others do not exist. `harbor` has a theme and a font size of its own. If the key cannot be used, the app prints the reason and ends with exit code 2.

A vault that exists already stays as it is, and in a new one the examples are hosts like all others. To get them back, delete `.dev/data` and set up the vault again.

Release builds do not contain the hosts and ignore the variable.

## Run the sync server

The sync server runs in Docker, with Postgres and a sign-in service such as Pocket ID. [`docs/sync-server.md`](docs/sync-server.md) explains how to set it up, back it up and update it.

## Documentation

- [`CONTEXT.md`](CONTEXT.md) defines the project's terms.
- [`docs/threat-model.md`](docs/threat-model.md) says what the vault protects, and against whom.
- [`docs/adr/`](docs/adr/) records the architecture decisions.

## License

[GPL-3.0-only](LICENSE)

The app embeds two fonts under the SIL Open Font License 1.1: [Hanken Grotesk](crates/cryterm-ui/fonts/hanken-grotesk/OFL.txt) and [JetBrains Mono](crates/cryterm-ui/fonts/jetbrains-mono/OFL.txt). Its terminal themes take their colors from these projects, all under the MIT License:

- [Dracula for Alacritty](https://github.com/dracula/alacritty) ([license](crates/cryterm-ui/themes/LICENSE-Dracula))
- [Nord for Alacritty](https://github.com/nordtheme/alacritty) ([license](crates/cryterm-ui/themes/LICENSE-Nord))
- [Tokyo Night](https://github.com/enkia/tokyo-night-vscode-theme) ([license](crates/cryterm-ui/themes/LICENSE-Tokyo-Night))
- [One Dark](https://github.com/atom/one-dark-syntax) ([license](crates/cryterm-ui/themes/LICENSE-One-Dark))
- [Gruvbox](https://github.com/morhetz/gruvbox) ([license](crates/cryterm-ui/themes/LICENSE-Gruvbox))
- [Solarized](https://github.com/altercation/solarized) ([license](crates/cryterm-ui/themes/LICENSE-Solarized))
- [Catppuccin](https://github.com/catppuccin/palette) ([license](crates/cryterm-ui/themes/LICENSE-Catppuccin))

Every package contains all of these license texts.
