//! Importing Hosts, keys and known host keys from an SSH config.

mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime},
};

use cryterm_app::SessionState;
use cryterm_ssh::parse_private_key;
use cryterm_vault::{
    Contents, Host, HostId, HostLogin, KeyId, KnownHost, Login, Password, SshKey, Vault,
};
use gpui_kit::{
    Role, ScrollDelta, TestAppContext,
    component::WindowExt,
    point, px,
    test::{ElementSnapshot, TestWindowExt},
};
use support::{
    generate_key, key_file, public_key_of,
    session::{PASSWORD, Window, confirm_recovery_code, data_dir_with_vault},
    test_host::TestHost,
    vault_host::{VaultHost, VaultKey},
};

const PASSPHRASE: &str = "an invented passphrase";
const STOPPED: &str = "The import has stopped. Nothing has been imported.";

/// Writes the config that the window suggests.
fn write_config(window: &Window, content: &str) {
    fs::write(window.ssh_dir.path().join("config"), content).unwrap();
}

fn rows(window: &mut Window) -> Vec<ElementSnapshot> {
    let mut rows = window.elements(Role::ListBoxOption);
    rows.retain(|row| row.path().contains(&"found-hosts".into()));
    rows
}

/// The cells of every row in the preview, after an `x` if it is chosen.
fn preview(window: &mut Window) -> Vec<String> {
    let labels = window.elements(Role::Label);
    let rows = rows(window).into_iter().map(|row| {
        let cells = labels.iter().filter(|cell| {
            cell.path().starts_with(row.path()) && cell.path().last() != Some(&"title".into())
        });
        let cells = cells.map(|cell| cell.label().unwrap());
        let chosen = if row.selected() == Some(true) {
            "x"
        } else {
            "-"
        };
        [chosen]
            .into_iter()
            .chain(cells)
            .collect::<Vec<_>>()
            .join(" | ")
    });
    rows.collect()
}

fn contents<R>(window: &mut Window, read: impl FnOnce(&Contents) -> R) -> R {
    window.vault(|vault, _| read(vault.contents().expect("the vault is open")))
}

fn chosen(window: &mut Window) -> Vec<bool> {
    let rows = rows(window).into_iter();
    rows.map(|row| row.selected() == Some(true)).collect()
}

/// The keyboard leads to the button and presses it.
fn open_import(window: &mut Window) {
    let button = match window.is_there("import-first-hosts") {
        true => "import-first-hosts",
        false => "import-hosts",
    };
    window.focus(button);
    window.press("enter");
}

fn start(window: &mut Window) {
    window.focus("start-import");
    window.press("enter");
}

fn login(host: &Host) -> &Login {
    match &host.login {
        HostLogin::Own(login) => login,
        HostLogin::Identity(_) => panic!("has no login of its own"),
    }
}

fn host_names(window: &mut Window) -> Vec<String> {
    contents(window, |contents| {
        let hosts = contents.hosts.iter();
        hosts.map(|host| host.name.clone()).collect()
    })
}

/// The public key of a new pair, for the one test that uses this name.
fn host_key(name: &str) -> String {
    let key = public_key_of(&generate_key(name, ""), "").unwrap();
    key.strip_suffix(" test").unwrap().to_owned()
}

/// Every file in the folder with its content and the time of its last change.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    let files = fs::read_dir(dir).unwrap().map(|entry| {
        let path = entry.unwrap().path();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        (path.clone(), fs::read(&path).unwrap(), modified)
    });
    let mut files: Vec<_> = files.collect();
    files.sort();
    files
}

#[gpui_kit::test]
async fn takes_over_only_what_is_chosen(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let more = window.ssh_dir.path().join("more");
    fs::write(more, "Host harbor\n  Port 2222\n").unwrap();
    write_config(
        &window,
        "Include more\n\
         Host atlas\n  HostName 192.0.2.7\n\
         Host quarry\n  HostName quarry.example.com\n  User root\n\
         Host web-*\n  User www\n\
         Host *\n  User alice\n",
    );
    open_import(&mut window);
    let shown = [
        "x | harbor | alice@harbor:2222 |  |  | ",
        "x | atlas | alice@192.0.2.7 |  |  | ",
        "x | quarry | root@quarry.example.com |  |  | ",
    ];
    assert_eq!(preview(&mut window), shown);

    for chosen_now in [false, true] {
        window.draw();
        window.update(|window, cx| window.click(("found-host", 2_usize), cx));
        assert_eq!(chosen(&mut window), [true, true, chosen_now]);
    }
    // From here on by keyboard alone.
    window.press("up");
    window.press("space");
    assert_eq!(chosen(&mut window), [true, false, true]);
    assert_eq!(window.label("start-import").unwrap(), "Import 2 hosts");
    assert_eq!(host_names(&mut window), [""; 0]);
    window.focus("import-group");
    window.input(" Homelab ");
    window.press("enter");

    let summary = "Imported: 2\n\
                   Without a key: 2\n\
                   harbor: the config names no key file\n\
                   quarry: the config names no key file\n\
                   Skipped: 1 (atlas)";
    assert_eq!(window.label("import-summary").as_deref(), Some(summary));
    let hosts = contents(&mut window, |contents| contents.hosts.clone());
    let hosts: Vec<_> = hosts
        .iter()
        .map(|host| {
            let user = login(host).user.as_str();
            let group = host.group.as_deref();
            (
                host.name.as_str(),
                host.address.as_str(),
                host.port,
                user,
                group,
            )
        })
        .collect();
    let group = Some("Homelab");
    let expected = [
        ("harbor", "harbor", 2222, "alice", group),
        ("quarry", "quarry.example.com", 22, "root", group),
    ];
    assert_eq!(hosts, expected);
    window.press("tab");
    window.press("enter");
    assert!(!window.is_there("import-heading") && window.is_there("all-hosts"));
}

#[gpui_kit::test]
async fn reads_every_key_once_and_goes_on_without_those_it_cannot_open(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let dir = window.ssh_dir.path().to_owned();
    let work = key_file(&window.ssh_dir, "work", "ed25519", PASSPHRASE);
    key_file(&window.ssh_dir, "skipped", "ed25519", PASSPHRASE);
    key_file(&window.ssh_dir, "plain", "ecdsa", "");
    fs::copy(dir.join("plain"), dir.join("copy")).unwrap();
    fs::write(dir.join("notes"), "not a key").unwrap();
    let dir = dir.display();
    write_config(
        &window,
        &format!(
            "Host one\n  IdentityFile {dir}/missing\n  IdentityFile {dir}/work\n  \
             IdentityFile {dir}/plain\n\
             Host two\n  IdentityFile {dir}/../{}/work\n\
             Host three\n  IdentityFile {dir}/skipped\n\
             Host four\n  IdentityFile {dir}/skipped\n\
             Host five\n  IdentityFile {dir}/plain\n\
             Host six\n  IdentityFile {dir}/copy\n\
             Host seven\n  IdentityFile {dir}/missing\n\
             Host eight\n  IdentityFile {dir}/notes\n\
             Host nine\n  IdentityFile {dir}/not-chosen\n",
            window.ssh_dir.path().file_name().unwrap().display(),
        ),
    );
    let known_hosts = format!("one {}\n", host_key("import-unchanged"));
    fs::write(window.ssh_dir.path().join("known_hosts"), known_hosts).unwrap();
    let before = files(window.ssh_dir.path());
    open_import(&mut window);
    let shown = preview(&mut window);
    assert!(shown[0].contains(&format!("| {dir}/work |")), "{shown:?}");
    assert!(shown[6].contains(&format!("| Missing: {dir}/missing |")));
    for _ in 0..8 {
        window.press("down");
    }
    window.press("space");
    start(&mut window);

    let title = |name| Some(format!("Passphrase for “{name}”"));
    assert_eq!(window.form_dialog(), title("work"));
    // While it asks, nothing is there yet.
    assert_eq!(host_names(&mut window), [""; 0]);
    window.input("wrong");
    window.press("enter");
    window.input(PASSPHRASE);
    window.press("enter");
    assert_eq!(window.form_dialog(), title("skipped"));
    window.press("escape");
    assert_eq!(window.form_dialog(), None);

    let summary = format!(
        "Imported: 8\n\
         Without a key: 4\n\
         three: {dir}/skipped: its passphrase was skipped\n\
         four: {dir}/skipped: its passphrase was skipped\n\
         seven: {dir}/missing does not exist\n\
         eight: {dir}/notes: this is not an Ed25519, ECDSA or RSA private key in OpenSSH format\n\
         Skipped: 1 (nine)"
    );
    assert_eq!(window.label("import-summary"), Some(summary));
    let (keys, hosts) = contents(&mut window, |contents| {
        let hosts = contents.hosts.iter();
        let hosts: Vec<_> = hosts.map(|host| login(host).key).collect();
        (contents.keys.clone(), hosts)
    });
    let [first, second] = &keys[..] else {
        panic!("{} keys", keys.len());
    };
    assert_eq!([&*first.name, &*second.name], ["work", "plain"]);
    let public = fs::read_to_string(work.with_extension("pub")).unwrap();
    assert_eq!(first.public_key, public.trim());
    let (first, second) = (Some(first.id), Some(second.id));
    let expected = [first, first, None, None, second, second, None, None];
    assert_eq!(hosts, expected);
    let has_known_host = contents(&mut window, |contents| !contents.known_hosts.is_empty());
    assert!(has_known_host);
    assert_eq!(files(window.ssh_dir.path()), before);
}

#[gpui_kit::test]
async fn uses_the_keys_that_are_in_the_vault(cx: &mut TestAppContext) {
    for passphrase in ["", PASSPHRASE] {
        uses_known_keys(passphrase, cx).await;
        cx.update(|cx| cx.clear_key_bindings());
    }
}

/// Without asking for the passphrase of their files.
async fn uses_known_keys(passphrase: &str, cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let dir = window.ssh_dir.path().to_owned();
    for name in ["known", "deleted"] {
        let file = key_file(&window.ssh_dir, name, "ed25519", passphrase);
        let text = fs::read_to_string(file).unwrap();
        let key = VaultKey::new(parse_private_key(&text, Some(passphrase)).unwrap());
        let id = window.vault(|vault, cx| vault.add_key(format!("my {name}"), key.key, cx));
        let id = id.await.unwrap();
        let delete = move |contents: &mut Contents| {
            let is_deleted = |key: &&mut SshKey| key.id == id && key.name == "my deleted";
            for key in contents.keys.iter_mut().filter(is_deleted) {
                key.deleted_at = Some(SystemTime::now());
            }
        };
        let deleted = window.vault(|vault, cx| vault.change(delete, cx));
        deleted.await.unwrap();
    }
    let dir = dir.display();
    write_config(
        &window,
        &format!("Host one\n  IdentityFile {dir}/known\nHost two\n  IdentityFile {dir}/deleted\n"),
    );
    open_import(&mut window);
    start(&mut window);
    assert_eq!(
        window.label("import-summary").as_deref(),
        Some("Imported: 2")
    );
    contents(&mut window, |contents| {
        let keys: Vec<_> = contents.keys.iter().map(|key| Some(key.id)).collect();
        let used: Vec<Option<KeyId>> = contents.hosts.iter().map(|host| login(host).key).collect();
        assert_eq!((keys.len(), &keys), (2, &used));
        assert!(contents.keys.iter().all(|key| key.deleted_at.is_none()));
    });
    window.close();
}

/// It goes for good while the import asks for the passphrase of another one.
#[gpui_kit::test]
async fn tells_that_a_known_key_is_gone_by_then(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let known = key_file(&window.ssh_dir, "known", "ed25519", PASSPHRASE);
    let other = key_file(&window.ssh_dir, "other", "ed25519", PASSPHRASE);
    let text = fs::read_to_string(&known).unwrap();
    let key = parse_private_key(&text, Some(PASSPHRASE)).unwrap();
    let id = window.vault(|vault, cx| vault.add_key("my known".to_owned(), key, cx));
    let id = id.await.unwrap();
    write_config(
        &window,
        &format!(
            "Host one\n  IdentityFile {}\nHost two\n  IdentityFile {}\n",
            known.display(),
            other.display()
        ),
    );
    open_import(&mut window);
    start(&mut window);
    let asked = window.form_dialog();
    assert_eq!(asked.as_deref(), Some("Passphrase for “other”"));
    let purge = move |contents: &mut Contents| contents.purge_key(id);
    let purged = window.vault(|vault, cx| vault.change(purge, cx));
    purged.await.unwrap();
    window.input(PASSPHRASE);
    window.press("enter");
    let summary = "Imported: 2\nWith notes: 1\none: its key is not in the vault any more";
    assert_eq!(window.label("import-summary").as_deref(), Some(summary));
    contents(&mut window, |contents| {
        let keys: Vec<_> = contents.hosts.iter().map(|host| login(host).key).collect();
        assert_eq!(keys, [None, Some(contents.keys[0].id)]);
    });
}

const OTHER_HOST_KEY: &str = "ssh-ed25519 host key left out: it differs from the confirmed one";
const UNREADABLE_HOST_KEY: &str = "host keys left out: the confirmed one cannot be read";

#[gpui_kit::test]
async fn adds_the_host_keys_that_known_hosts_trusts(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let key = |name: &str| host_key(&format!("import-{name}"));
    let [first, second, confirmed, revoked] = ["first", "second", "confirmed", "revoked"].map(key);
    let ecdsa = key_file(&window.ssh_dir, "host-ecdsa", "ecdsa", "");
    let ecdsa = public_key_of(&ecdsa, "").unwrap();
    let ecdsa = ecdsa.strip_suffix(" host-ecdsa").unwrap();
    let known = |address: &str, port, jump_host, keys: &[&str]| KnownHost {
        address: address.to_owned(),
        port,
        jump_host,
        keys: keys.iter().map(|&key| key.to_owned()).collect(),
    };
    let jump_host = Some(HostId::random());
    let stored = [
        known("Atlas.Example.com", 22, None, &[&confirmed]),
        known("harbor.example.com", 2222, jump_host, &[&confirmed]),
        known("quarry.example.com", 22, None, &["unreadable"]),
    ];
    let before = stored.to_vec();
    let store = window.vault(|vault, cx| {
        vault.change(|contents: &mut Contents| contents.known_hosts = before, cx)
    });
    store.await.unwrap();

    let known_hosts = window.ssh_dir.path().join("known_hosts");
    fs::write(
        &known_hosts,
        format!(
            "atlas.example.com {first}\n\
             atlas.example.com {confirmed}\n\
             atlas.example.com {ecdsa}\n\
             [harbor.example.com]:2222 {first}\n\
             [harbor.example.com]:2222 {second}\n"
        ),
    )
    .unwrap();
    let hashed = Command::new("ssh-keygen")
        .arg("-Hf")
        .arg(&known_hosts)
        .output();
    assert!(hashed.unwrap().status.success());
    let lines = fs::read_to_string(&known_hosts).unwrap();
    assert!(!lines.contains("example.com"), "{lines}");
    let lines = format!(
        "{lines}\
         quarry.example.com {first}\n\
         inner.example.com {first}\n\
         proxied.example.com {first}\n\
         aliased.example.com {first}\n\
         apart.example.com {first}\n\
         other-name {first}\n\
         git {first}\n\
         @revoked lost.example.com {revoked}\n\
         lost.example.com {revoked}\n\
         @cert-authority *.example.com {second}\n"
    );
    fs::write(&known_hosts, lines).unwrap();
    write_config(
        &window,
        "Host atlas\n  HostName atlas.example.com\n\
         Host atlas-root\n  HostName ATLAS.example.com\n  User root\n\
         Host harbor\n  HostName harbor.example.com\n  Port 2222\n\
         Host quarry\n  HostName quarry.example.com\n\
         Host inner\n  HostName inner.example.com\n  ProxyJump atlas\n\
         Host proxied\n  HostName proxied.example.com\n  ProxyCommand nc %h %p\n\
         Host aliased\n  HostName aliased.example.com\n  HostKeyAlias other-name\n\
         Host apart\n  HostName apart.example.com\n  UserKnownHostsFile /dev/null\n\
         Host git\n  HostName git.example.com\n\
         Host lost\n  HostName lost.example.com\n\
         Match host git.example.com exec \"false\"\n  Port 2200\n\
         Host *\n  User alice\n",
    );
    open_import(&mut window);
    let shown = preview(&mut window);
    let known_and_notes = shown.iter().map(|row| {
        let mut cells = row.rsplit(" | ");
        let notes = cells.next().unwrap();
        (cells.next().unwrap(), notes)
    });
    let known_and_notes: Vec<_> = known_and_notes.collect();
    let expected = [
        ("Left out", OTHER_HOST_KEY),
        ("Left out", OTHER_HOST_KEY),
        ("Known", ""),
        ("Left out", UNREADABLE_HOST_KEY),
        ("Known", ""),
        ("", "ProxyCommand is not supported"),
        ("", "HostKeyAlias is not supported"),
        ("", "UserKnownHostsFile is not supported"),
        ("", "Match blocks may be left out"),
        ("", ""),
    ];
    assert_eq!(known_and_notes, expected);
    start(&mut window);

    // The summary names it once more.
    let summary = window.label("import-summary").unwrap();
    let (_, notes) = summary.split_once("With notes: 7\n").unwrap();
    let expected = format!(
        "atlas: {OTHER_HOST_KEY}\n\
         atlas-root: {OTHER_HOST_KEY}\n\
         quarry: {UNREADABLE_HOST_KEY}\n\
         proxied: ProxyCommand is not supported\n\
         aliased: HostKeyAlias is not supported\n\
         apart: UserKnownHostsFile is not supported\n\
         git: Match blocks may be left out"
    );
    assert_eq!(notes, expected);

    assert_eq!(host_names(&mut window).len(), 10);
    let atlas = contents(&mut window, |contents| contents.hosts[0].id);
    let expected = [
        known("Atlas.Example.com", 22, None, &[&confirmed, ecdsa]),
        stored[1].clone(),
        stored[2].clone(),
        known("harbor.example.com", 2222, None, &[&first, &second]),
        known("inner.example.com", 22, Some(atlas), &[&first]),
    ];
    contents(&mut window, |contents| {
        assert!(
            contents.known_hosts == expected,
            "{}",
            contents.known_hosts.len()
        );
    });
}

#[gpui_kit::test]
async fn tells_that_port_forwards_are_left_out(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let known_hosts = window.ssh_dir.path().join("known_hosts");
    let key = host_key("port-forwards-host");
    let line = format!("[atlas.example.com]:2222 {key}\n");
    fs::write(known_hosts, line).unwrap();
    write_config(
        &window,
        "Host atlas\n  HostName atlas.example.com\n  Port 2222\n  \
         LocalForward 5432 db.internal:5432\n  DynamicForward 1080\n\
         Host harbor\n  HostName harbor.example.com\n\
         Host *\n  User alice\n",
    );
    open_import(&mut window);
    let shown = preview(&mut window);
    let notes: Vec<_> = shown.iter().map(|row| row.rsplit(" | ").next()).collect();
    assert_eq!(notes, [Some("Port forwards are left out"), Some("")]);
    start(&mut window);

    let summary = window.label("import-summary").unwrap();
    let notes = summary.split_once("With notes: 1\n").unwrap().1;
    assert_eq!(notes, "atlas: Port forwards are left out");
    contents(&mut window, |contents| {
        let atlas = &contents.hosts[0];
        assert_eq!((&*atlas.name, atlas.port), ("atlas", 2222));
        assert_eq!(contents.known_hosts.len(), 1);
        assert!(contents.port_forwards.is_empty());
    });
}

#[gpui_kit::test]
async fn marks_the_hosts_that_are_in_the_vault(cx: &mut TestAppContext) {
    let key = VaultKey::generate("import-present");
    let host = |address: &str, port| VaultHost::new(address, port, "alice", key.clone());
    let mut deleted = host("deleted.example.com", 22);
    deleted.deleted_at = Some(SystemTime::now());
    let hosts = vec![host("Atlas.example.com", 22), host("harbor", 2222), deleted];
    let mut window = Window::open_with(hosts, cx).await;
    write_config(
        &window,
        "Host same\n  HostName atlas.example.com\n\
         Host user\n  HostName atlas.example.com\n  User root\n\
         Host harbor\n\
         Host deleted.example.com\n\
         Host *\n  User alice\n",
    );
    open_import(&mut window);
    let shown = preview(&mut window);
    assert_eq!(chosen(&mut window), [false, true, true, true]);
    let marked = shown.iter().map(|row| row.contains("Already in the vault"));
    assert_eq!(marked.collect::<Vec<_>>(), [true, false, false, false]);

    // Without a choice there is nothing to import.
    for _ in 0..3 {
        window.press("down");
        window.press("space");
    }
    assert_eq!(chosen(&mut window), [false; 4]);
    window.focus("import-group");
    window.press("enter");
    assert!(window.is_there("import-heading"));
    assert_eq!(host_names(&mut window).len(), 3);
}

/// The vault changes while the preview is open.
#[gpui_kit::test]
async fn follows_the_vault_with_its_marks(cx: &mut TestAppContext) {
    let mut deleted = VaultHost::new("atlas", 22, "alice", VaultKey::generate("import-follows"));
    deleted.deleted_at = Some(SystemTime::now());
    let mut window = Window::open_with(vec![deleted], cx).await;
    write_config(&window, "Host atlas\nHost harbor\nHost *\n  User alice\n");
    open_import(&mut window);
    assert_eq!(chosen(&mut window), [true, true]);
    window.press("down");
    window.press("space");
    let set_deleted = |window: &mut Window, deleted_at| {
        let change = move |contents: &mut Contents| contents.hosts[0].deleted_at = deleted_at;
        window.vault(|vault, cx| vault.change(change, cx))
    };
    set_deleted(&mut window, None).await.unwrap();
    let marked = "- | atlas | alice@atlas |  |  | Already in the vault";
    // What the user has chosen stays.
    let harbor = "- | harbor | alice@harbor |  |  | ";
    assert_eq!(preview(&mut window), [marked, harbor]);
    set_deleted(&mut window, Some(SystemTime::now()))
        .await
        .unwrap();
    let atlas = "x | atlas | alice@atlas |  |  | ";
    assert_eq!(preview(&mut window), [atlas, harbor]);
}

#[gpui_kit::test]
async fn does_not_choose_a_host_without_a_user(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config(
        &window,
        "Host atlas\n  User \"\"\nHost harbor\n  User alice\n",
    );
    open_import(&mut window);
    let shown = [
        "- | atlas | @atlas |  |  | No user",
        "x | harbor | alice@harbor |  |  | ",
    ];
    assert_eq!(preview(&mut window), shown);
    // Nothing has been changed yet.
    window.press_quit();
    assert!(!window.is_open());
}

#[gpui_kit::test]
async fn tells_what_it_cannot_read_and_offers_the_rest(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let dir = window.ssh_dir.path().canonicalize().unwrap();
    open_import(&mut window);
    assert_eq!(
        window.label("no-config").as_deref(),
        Some("No hosts to import")
    );

    let other = window.ssh_dir.path().join("other");
    fs::create_dir(&other).unwrap();
    let config = other.join("config");
    fs::write(
        &config,
        "Include config missing\nHost atlas\n  Port many\n  User alice\n",
    )
    .unwrap();
    // Not even regular files are read there.
    fs::create_dir(other.join("known_hosts")).unwrap();
    window.focus("choose-config");
    window.press("enter");
    window.choose_file(Some(config.clone()));
    let path = config.display();
    assert_eq!(window.label("config-path"), Some(path.to_string()));
    let title = "4 problems in these files";
    assert_eq!(window.label("config-problems").as_deref(), Some(title));
    let mut lines = window.elements(Role::Label);
    lines.retain(|line| line.path().contains(&"problem-lines".into()));
    let lines: Vec<_> = lines.iter().map(|line| line.label().unwrap()).collect();
    let same = dir.join("other").join("config");
    let missing = other.join("missing");
    let known_hosts = other.join("known_hosts");
    let expected = [
        format!(
            "{path}, line 1: the file {} includes itself.",
            same.display()
        ),
        format!(
            "{path}, line 1: the included file {} does not exist.",
            missing.display()
        ),
        format!("{path}, line 3: the line is not valid."),
        format!("{}: the file cannot be read.", known_hosts.display()),
    ];
    assert_eq!(lines, expected);
    assert_eq!(preview(&mut window), ["x | atlas | alice@atlas |  |  | "]);

    // Closing the dialog of the system leaves everything as it is.
    window.press("space");
    window.focus("choose-config");
    window.press("enter");
    window.choose_file(None);
    assert_eq!(chosen(&mut window), [false]);

    window.press("escape");
    assert!(!window.is_there("import-heading"));
    assert_eq!(host_names(&mut window), [""; 0]);
}

/// Hosts with a key that needs a passphrase and with known host keys.
fn write_config_with_keys(window: &Window) {
    key_file(&window.ssh_dir, "plain", "ed25519", "");
    key_file(&window.ssh_dir, "protected", "ed25519", PASSPHRASE);
    let dir = window.ssh_dir.path().display();
    let host_key = host_key(&format!(
        "import-{}",
        window.ssh_dir.path().file_name().unwrap().display()
    ));
    write_config(
        window,
        &format!(
            "Host atlas\n  IdentityFile {dir}/plain\n\
             Host harbor\n  IdentityFile {dir}/protected\n"
        ),
    );
    let known_hosts = window.ssh_dir.path().join("known_hosts");
    fs::write(known_hosts, format!("atlas,harbor {host_key}\n")).unwrap();
}

/// How many Hosts, keys and known Hosts there are.
fn counts(window: &mut Window) -> [usize; 3] {
    contents(window, |contents| {
        [
            contents.hosts.len(),
            contents.keys.len(),
            contents.known_hosts.len(),
        ]
    })
}

#[gpui_kit::test]
async fn takes_over_nothing_if_it_locks(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config_with_keys(&window);
    window.connect_screen_reader();
    let preparations: [fn(&mut Window); 7] = [
        // While the config is read.
        |window| {
            window.focus("import-first-hosts");
            window.update(|window, cx| window.press("enter", cx));
        },
        |window| {
            open_import(window);
            window.focus("import-group");
            window.input("half a group");
        },
        // The system still shows its dialog.
        |window| {
            open_import(window);
            window.focus("choose-config");
            window.press("enter");
        },
        // While the keys are read.
        |window| {
            open_import(window);
            window.focus("start-import");
            window.update(|window, cx| window.press("enter", cx));
        },
        |window| {
            open_import(window);
            start(window);
            window.input(PASSPHRASE);
        },
        // While the passphrase is tried.
        |window| {
            open_import(window);
            start(window);
            window.input(PASSPHRASE);
            window.update(|window, cx| window.press("enter", cx));
        },
        // Another dialog keeps it from asking.
        |window| {
            open_import(window);
            window.focus("start-import");
            window.update(|window, cx| window.press("enter", cx));
            window.toggle_palette();
        },
    ];
    for (index, prepare) in preparations.into_iter().enumerate() {
        prepare(&mut window);
        window.vault(|vault, cx| vault.lock(cx));
        window.assert_only_the_lock_screen_is_there();
        let tree = window.accessibility_tree();
        for hidden in ["half a group", "atlas", "protected"] {
            assert!(!tree.contains(hidden), "{index}: {tree}");
        }
        if index == 2 {
            let config = window.ssh_dir.path().join("config");
            window.choose_file(Some(config));
        }
        window.advance_clock(Duration::ZERO);
        window.assert_only_the_lock_screen_is_there();
        window.unlock();
        window.advance_clock(Duration::ZERO);
        assert_eq!(counts(&mut window), [0; 3], "{index}");
        assert!(!window.is_there("import-heading"), "{index}");
        assert_eq!(window.form_dialog(), None);
        assert_eq!(window.dialogs(), [""; 0]);
    }
}

/// Whenever it locks, there is all or nothing. Nothing is written after that.
#[gpui_kit::test]
async fn takes_over_everything_or_nothing(cx: &mut TestAppContext) {
    let mut outcomes = Vec::new();
    for turns in 0..24 {
        let dir = data_dir_with_vault();
        let file = || fs::read(dir.path().join("vault.cryterm")).unwrap();
        let mut window = Window::start(dir.path(), cx).await;
        window.unlock();
        write_config_with_keys(&window);
        open_import(&mut window);
        window.press("down");
        window.press("space");
        window.focus("start-import");
        let before = file();
        window.update(|window, cx| window.press("enter", cx));
        window.go_on(turns);
        window.vault(|vault, cx| vault.lock(cx));
        let is_written = file() != before;
        window.advance_clock(Duration::ZERO);
        window.unlock();
        let expected = if is_written { [1; 3] } else { [0; 3] };
        assert_eq!(counts(&mut window), expected, "after {turns} turns");
        outcomes.push(is_written);
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
    assert_eq!((outcomes[0], outcomes[11]), (false, true));
}

/// Starts the import of a single Host and stops when it has given everything to
/// the vault, which has not begun to write it.
fn start_until_it_saves(window: &mut Window) {
    write_config(window, "Host atlas\n");
    open_import(window);
    window.focus("start-import");
    window.update(|window, cx| window.press("enter", cx));
    go_on_until_it_saves(window);
}

fn go_on_until_it_saves(window: &mut Window) {
    let is_saving = |window: &mut Window| {
        window.draw();
        window.update(|window, _| window.find("cancel-import").disabled() == Some(true))
    };
    while !is_saving(window) {
        window.go_on(1);
    }
}

#[gpui_kit::test]
async fn writes_nothing_once_it_is_locked(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let file = || fs::read(dir.path().join("vault.cryterm")).unwrap();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    let before = file();
    start_until_it_saves(&mut window);
    window.vault(|vault, cx| vault.lock(cx));
    window.advance_clock(Duration::ZERO);
    window.close();
    assert!(file() == before);
}

/// Starts the import and has the question on the screen before it goes on.
fn ask_to_stop(window: &mut Window) {
    window.focus("start-import");
    let is_mac = cfg!(target_os = "macos");
    // Nothing in the background gets its turn in between.
    window.update(|window, cx| {
        window.press("enter", cx);
        window.press(if is_mac { "cmd-k" } else { "ctrl-shift-k" }, cx);
    });
    window.input("New host");
    window.update(|window, cx| window.press("enter", cx));
}

/// The question whether to stop it is answered in the last moment.
#[gpui_kit::test]
async fn writes_nothing_once_the_user_stops_it(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config(&window, "Host atlas\n");
    open_import(&mut window);
    ask_to_stop(&mut window);
    go_on_until_it_saves(&mut window);
    window.click("answer-yes");
    assert!(window.is_there("host-form-title"));
    assert_eq!(counts(&mut window), [0; 3]);
}

/// The import goes on behind the question whether to stop it.
#[gpui_kit::test]
async fn tells_what_it_did_although_the_user_stops_it_too_late(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config(&window, "Host atlas\n");
    open_import(&mut window);
    ask_to_stop(&mut window);
    window.advance_clock(Duration::ZERO);
    window.click("answer-yes");
    assert!(window.is_there("import-summary"));
    assert_eq!(counts(&mut window), [1, 0, 0]);
}

/// What the vault has accepted is safe, whatever happens to the window.
#[gpui_kit::test]
async fn is_written_although_the_window_is_gone(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    start_until_it_saves(&mut window);
    window.close_and_quit();
    let contents = contents_of_file(dir.path());
    assert_eq!(contents.hosts.len(), 1);
}

/// What is in the file. The folder itself is still locked by this process.
fn contents_of_file(dir: &Path) -> Contents {
    let left = tempfile::tempdir().unwrap();
    let file = "vault.cryterm";
    fs::copy(dir.join(file), left.path().join(file)).unwrap();
    let vault = Vault::unlock(left.path(), &Password::new(PASSWORD).unwrap()).unwrap();
    vault.contents().clone()
}

const UNFINISHED: &str = "The import of hosts is not finished.";

#[gpui_kit::test]
async fn asks_before_it_quits_with_an_import(cx: &mut TestAppContext) {
    for is_running in [false, true] {
        let mut window = Window::open_with(Vec::new(), cx).await;
        window.connect_screen_reader();
        write_config_with_keys(&window);
        open_import(&mut window);
        match is_running {
            // Changes the choice.
            false => window.press("space"),
            true => start(&mut window),
        }
        window.press_quit();
        assert_eq!(window.dialogs(), ["Quit CryTerm?"]);
        let tree = window.accessibility_tree();
        assert!(tree.contains(UNFINISHED) && !tree.contains("about the host"));
        window.press("escape");
        assert!(window.dialogs().is_empty());
        match is_running {
            false => window.press("space"),
            true => {
                window.input(PASSPHRASE);
                window.press("enter");
                assert_eq!(counts(&mut window), [2; 3]);
            }
        }
        // Now there is nothing to lose.
        window.press_quit();
        assert!(!window.is_open());
        cx.update(|cx| cx.clear_key_bindings());
    }
}

/// The import goes on behind the question.
#[gpui_kit::test]
async fn takes_the_question_back_when_the_import_is_finished(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config(&window, "Host atlas\n");
    open_import(&mut window);
    window.focus("start-import");
    let is_mac = cfg!(target_os = "macos");
    // Nothing in the background gets its turn in between.
    window.update(|window, cx| {
        window.press("enter", cx);
        window.press(if is_mac { "cmd-q" } else { "ctrl-shift-q" }, cx);
    });
    assert!(window.update(|window, cx| window.has_active_dialog(cx)));
    window.advance_clock(Duration::ZERO);
    assert!(window.is_open() && window.dialogs().is_empty());
    assert!(window.label("import-summary").is_some());
}

/// Between two questions for a passphrase, one press too many must not end it.
#[gpui_kit::test]
async fn goes_on_after_escape_while_it_runs(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config_with_keys(&window);
    open_import(&mut window);
    window.focus("start-import");
    window.update(|window, cx| {
        window.press("enter", cx);
        window.press("escape", cx);
    });
    window.advance_clock(Duration::ZERO);
    assert!(window.form_dialog().is_some());
    window.press("escape");
    assert_eq!(counts(&mut window)[0], 2);
    window.press("escape");
    assert!(!window.is_there("import-heading"));

    // "Cancel" ends it at any time.
    window.click("import-hosts");
    window.press("down");
    window.press("space");
    window.focus("start-import");
    window.update(|window, cx| {
        window.press("space", cx);
        window.render_frame(cx);
        window.click("cancel-import", cx);
    });
    window.advance_clock(Duration::ZERO);
    assert!(!window.is_there("import-heading") && window.form_dialog().is_none());
    assert_eq!(counts(&mut window)[0], 2);
}

fn change_password(window: &mut Window) {
    window.vault(|vault, cx| {
        let password = |text| Password::new(text).unwrap();
        let new = password("another invented password");
        vault.change_password(password(PASSWORD), new, cx).detach();
    });
}

/// The window takes the dialog for the passphrase away for it.
#[gpui_kit::test]
async fn stops_when_a_new_recovery_code_is_shown(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config_with_keys(&window);
    open_import(&mut window);
    start(&mut window);
    change_password(&mut window);
    window.advance_clock(Duration::ZERO);
    confirm_recovery_code(&mut window);
    assert_eq!(window.form_dialog(), None);
    assert_eq!(window.label("import-failure").as_deref(), Some(STOPPED));
    assert_eq!(counts(&mut window), [0; 3]);
    start(&mut window);
    window.input(PASSPHRASE);
    window.press("enter");
    assert_eq!(
        window.label("import-summary").as_deref(),
        Some("Imported: 2")
    );
    assert_eq!(counts(&mut window), [2; 3]);
    // The keys are sealed for the vault as it is now.
    let id = contents(&mut window, |contents| contents.keys[1].id);
    let text = window.vault(|vault, cx| vault.private_key(id, cx)).await;
    assert!(text.is_ok());
}

/// The code comes at any moment of the last steps. What the window says about the
/// import is true.
#[gpui_kit::test]
async fn tells_what_a_new_recovery_code_has_stopped(cx: &mut TestAppContext) {
    let mut outcomes = Vec::new();
    // Which of the two comes first is up to chance as well.
    for turns in (0..4).cycle().take(24) {
        let mut window = Window::open_with(Vec::new(), cx).await;
        write_config(&window, "Host atlas\nHost harbor\n");
        open_import(&mut window);
        window.focus("start-import");
        change_password(&mut window);
        window.go_on(turns);
        window.draw();
        let has_started = window.update(|window, cx| {
            let is_shown = window.try_find("start-import").is_some();
            if is_shown {
                window.press("enter", cx);
            }
            is_shown
        });
        window.advance_clock(Duration::ZERO);
        confirm_recovery_code(&mut window);
        let hosts = host_names(&mut window).len();
        let failure = window.label("import-failure");
        let summary = window.label("import-summary");
        match hosts {
            0 => {
                let expected = has_started.then_some(STOPPED);
                assert_eq!((failure.as_deref(), summary), (expected, None));
            }
            2 => assert!(failure.is_none() && summary.is_some()),
            _ => panic!("{hosts} hosts"),
        }
        outcomes.push((has_started, hosts));
        window.close();
        cx.update(|cx| cx.clear_key_bindings());
    }
    // Both have happened.
    assert!(
        outcomes.contains(&(true, 0)) && outcomes.contains(&(true, 2)),
        "{outcomes:?}"
    );
}

#[gpui_kit::test]
async fn takes_over_nothing_if_the_app_quits(cx: &mut TestAppContext) {
    for closes_first in [false, true] {
        let dir = data_dir_with_vault();
        let mut window = Window::start(dir.path(), cx).await;
        window.unlock();
        write_config_with_keys(&window);
        open_import(&mut window);
        start(&mut window);
        window.input(PASSPHRASE);
        match closes_first {
            false => window.quit(),
            true => {
                window.update(|window, cx| window.press("enter", cx));
                window.close_and_quit();
            }
        }
        cx.update(|cx| cx.clear_key_bindings());
        let contents = contents_of_file(dir.path());
        assert!(contents.hosts.is_empty() && contents.keys.is_empty());
    }
}

#[cfg(unix)]
#[gpui_kit::test]
async fn keeps_the_preview_if_the_vault_cannot_be_written(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = data_dir_with_vault();
    let set_mode = |mode| {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    write_config(&window, "Host atlas\nHost harbor\n");
    open_import(&mut window);
    window.press("space");
    set_mode(0o500);
    start(&mut window);
    set_mode(0o700);
    assert!(window.is_there("unsaved-notice"));
    let failure = "The vault could not be written. Nothing has been imported.";
    assert_eq!(window.label("import-failure").as_deref(), Some(failure));
    assert_eq!(host_names(&mut window), [""; 0]);
    assert_eq!(chosen(&mut window), [false, true]);
    window.press("enter");
    assert_eq!(host_names(&mut window), ["harbor"]);
}

#[gpui_kit::test]
async fn asks_before_another_command_ends_the_import(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    write_config(&window, "Host atlas\n");
    let new_host = |window: &mut Window| {
        window.toggle_palette();
        window.choose("New host");
    };
    // The command shows the import from everywhere.
    window.click_area("Keys");
    window.toggle_palette();
    window.choose("Import hosts");
    assert_eq!(window.shown_area(), "Hosts");
    assert_eq!(chosen(&mut window), [true]);
    // Nothing has been done yet.
    new_host(&mut window);
    assert!(window.is_there("host-form-title") && !window.is_there("import-heading"));

    window.click("import-first-hosts");
    window.focus("import-group");
    window.input("Homelab");
    new_host(&mut window);
    assert_eq!(window.dialogs(), ["Stop the import?"]);
    window.press("escape");
    assert!(window.is_there("import-heading"));
    new_host(&mut window);
    window.click("answer-yes");
    assert!(window.is_there("host-form-title") && !window.is_there("import-heading"));

    // The other way round it is the form that asks.
    window.input("half a name");
    window.click("import-first-hosts");
    assert_eq!(window.dialogs(), ["Discard your changes?"]);
    window.click("answer-yes");
    assert!(window.is_there("import-heading") && !window.is_there("host-form-title"));

    // A finished one makes room for the next without a question.
    let import = |window: &mut Window| {
        window.toggle_palette();
        window.choose("Import hosts");
    };
    window.press("space");
    window.press("space");
    start(&mut window);
    assert!(window.label("import-summary").is_some());
    import(&mut window);
    assert_eq!(chosen(&mut window), [false]);
    // Any other stays as it is.
    window.press("space");
    import(&mut window);
    assert!(window.dialogs().is_empty());
    assert_eq!(chosen(&mut window), [true]);
}

#[gpui_kit::test]
async fn stays_usable_with_hundreds_of_hosts(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    let hosts = (0..800).map(|number| format!("Host host-{number}\n  Port {}\n", number + 1));
    write_config(&window, &hosts.collect::<String>());
    window.resize(880., 540.);
    open_import(&mut window);
    window.draw();
    // Only a few of them are drawn.
    assert!(rows(&mut window).len() < 40);

    // The keyboard stays with its row, also when that is out of view.
    let scroll = |window: &mut Window, distance| {
        // Whatever row is in the middle.
        let shown = rows(window);
        let id = shown[shown.len() / 2].path().last().unwrap().clone();
        let delta = ScrollDelta::Pixels(point(px(0.), px(distance)));
        window.update(|window, cx| window.scroll(id, delta, cx));
    };
    let started = Instant::now();
    for _ in 0..20 {
        scroll(&mut window, -1000.);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    let shown = rows(&mut window);
    assert!(shown.iter().all(|row| row.focused() != Some(true)));
    assert_ne!(shown[0].label(), Some("host-0"));
    // A row that nobody sees cannot be changed.
    window.press("space");
    assert_eq!(window.label("start-import").unwrap(), "Import 800 hosts");
    window.press("down");
    let focused = |window: &mut Window| {
        let mut rows = rows(window).into_iter();
        let row = rows.find(|row| row.focused() == Some(true))?;
        assert!(row.visible() && row.bounds().bottom() <= px(540.));
        row.label().map(str::to_owned)
    };
    assert_eq!(focused(&mut window).as_deref(), Some("host-1"));
    for _ in 0..30 {
        window.press("down");
    }
    assert_eq!(focused(&mut window).as_deref(), Some("host-31"));
    window.press("space");
    assert_eq!(window.label("start-import").unwrap(), "Import 799 hosts");

    // Tab leads out of the list, and back to a row that is in view.
    window.press("shift-tab");
    scroll(&mut window, 9000.);
    assert_eq!(rows(&mut window)[0].label(), Some("host-0"));
    window.press("tab");
    assert_eq!(focused(&mut window).as_deref(), Some("host-0"));
    // That one keeps the keyboard as well.
    scroll(&mut window, -9000.);
    window.press("down");
    assert_eq!(focused(&mut window).as_deref(), Some("host-1"));

    start(&mut window);
    assert_eq!(host_names(&mut window).len(), 799);
}

#[gpui_kit::test]
async fn fits_into_the_smallest_window(cx: &mut TestAppContext) {
    let host = VaultHost::new("atlas", 22, "alice", VaultKey::generate("import-small"));
    let mut window = Window::open_with(vec![host], cx).await;
    // Many problems leave room for the hosts.
    let includes = (0..30).map(|number| format!("Include missing-{number}\n"));
    write_config(&window, &(includes.collect::<String>() + "Host atlas\n"));
    window.resize(880., 540.);
    window.update(|window, _| {
        let import = window.find("import-hosts").bounds();
        assert!(import.left() > window.find("hosts-view").bounds().right());
        let last = window.find("new-host").bounds();
        assert!(last.right() < window.find("side-panel").bounds().left());
    });
    open_import(&mut window);
    window.draw();
    window.update(|window, _| {
        let heading = window.find("import-heading").bounds();
        let path = window.find("config-path").bounds();
        let choose = window.find("choose-config").bounds();
        let cancel = window.find("cancel-import").bounds();
        assert!(heading.right() < path.left() && path.right() < choose.left());
        assert!(choose.right() < cancel.left() && cancel.right() < px(880.));
        assert!(window.find("start-import").bounds().right() < px(880.));
    });
    let row = &rows(&mut window)[0];
    assert!(row.visible() && row.bounds().size.width > px(600.));
}

#[gpui_kit::test]
#[ignore = "needs the test host"]
async fn connects_to_an_imported_host_without_a_question(cx: &mut TestAppContext) {
    let host = TestHost::shared();
    let mut window = Window::open_with(Vec::new(), cx).await;
    let key = host.key_path().canonicalize().unwrap();
    write_config(
        &window,
        &format!(
            "Host atlas\n  HostName 127.0.0.1\n  Port 52222\n  User dev\n  IdentityFile {}\n",
            key.display()
        ),
    );
    let known_hosts = window.ssh_dir.path().join("known_hosts");
    let line = format!("[127.0.0.1]:52222 {}\n", host.host_key());
    fs::write(&known_hosts, line).unwrap();
    let hashed = Command::new("ssh-keygen")
        .arg("-Hf")
        .arg(&known_hosts)
        .output();
    assert!(hashed.unwrap().status.success());
    open_import(&mut window);
    start(&mut window);
    assert_eq!(
        window.label("import-summary").as_deref(),
        Some("Imported: 1")
    );

    let atlas = contents(&mut window, |contents| contents.hosts[0].clone());
    window.sessions(|sessions, window, cx| sessions.connect(&atlas, window, cx));
    window.look_at_shown();
    window.wait_until("it has connected", |window| {
        assert!(!window.asks_for_host_key());
        window.state() == SessionState::Connected
    });
}
