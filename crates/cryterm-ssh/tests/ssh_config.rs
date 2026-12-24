//! Every `Include` in these tests stays inside a temporary folder.

use std::{env, fs, path::PathBuf};

use cryterm_ssh::{
    ConfiguredHost, Note, Problem, ProblemKind, SshConfigError, SshConfigHosts, read_ssh_config,
};
use tempfile::{TempDir, tempdir};

/// A folder with the files of an SSH config, of which `config` is the first.
struct Files(TempDir);

impl Files {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempdir().unwrap();
        for (name, content) in files {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        Self(folder)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn read(&self) -> SshConfigHosts {
        read_ssh_config(&self.path("config")).unwrap_or_else(|error| panic!("{error}"))
    }

    fn problem(&self, name: &str, line: usize, kind: ProblemKind) -> Problem {
        Problem {
            file: self.path(name),
            line,
            kind,
        }
    }
}

fn read(config: &str) -> SshConfigHosts {
    Files::new(&[("config", config)]).read()
}

fn aliases(config: &SshConfigHosts) -> Vec<&str> {
    config.hosts.iter().map(|host| &*host.alias).collect()
}

/// Where a Host is, as "user@address:port".
fn target(host: &ConfiguredHost) -> String {
    format!("{}@{}:{}", host.user, host.address, host.port)
}

fn targets(config: &SshConfigHosts) -> Vec<String> {
    config.hosts.iter().map(target).collect()
}

/// The names of the Jump Hosts of every Host.
fn ways(config: &SshConfigHosts) -> Vec<Vec<&str>> {
    let name = |jump: &usize| &*config.hosts[*jump].alias;
    let hosts = config.hosts.iter();
    hosts
        .map(|host| host.jump_hosts.iter().map(name).collect())
        .collect()
}

fn local_user() -> String {
    let name = if cfg!(windows) { "USERNAME" } else { "USER" };
    env::var(name).unwrap()
}

#[test]
fn reads_named_hosts_with_the_defaults_from_patterns() {
    let config = read(
        "\
# Comment
Host atlas atlas-alias
    HostName atlas.example.com
    Port 2222
    IdentityFile /keys/first

host=harbor
    HostName %h.example.com
Host *.internal quarry !other
    User miner
Host atlas
    IdentityFile \"/keys/with space\"
Host *
    User deploy
    IdentityFile /keys/%r-%h-%p
    IdentityFile none
",
    );
    assert!(config.problems.is_empty());
    assert_eq!(
        aliases(&config),
        ["atlas", "atlas-alias", "harbor", "quarry"]
    );
    assert_eq!(
        targets(&config),
        [
            "deploy@atlas.example.com:2222",
            "deploy@atlas.example.com:2222",
            "deploy@harbor.example.com:22",
            "miner@quarry:22",
        ]
    );
    assert_eq!(
        config.hosts[0].identity_files,
        [
            PathBuf::from("/keys/first"),
            "/keys/with space".into(),
            "/keys/deploy-atlas.example.com-2222".into(),
        ]
    );
    assert!(config.hosts.iter().all(|host| host.notes.is_empty()));
}

#[test]
fn fills_in_the_local_user_and_the_home_folder() {
    let config = read("Host atlas\n  IdentityFile ~/keys/atlas\n  IdentityFile %d/other\n");
    assert_eq!(targets(&config), [format!("{}@atlas:22", local_user())]);
    let home = env::home_dir().unwrap();
    assert_eq!(
        config.hosts[0].identity_files,
        [home.join("keys/atlas"), home.join("other")]
    );
}

#[test]
fn notes_what_changes_the_connection_and_is_not_supported() {
    let config = read(
        "\
Host jump
    ProxyJump gate.example.com
Host command
    ProxyCommand nc %h %p
Host direct
    ProxyJump none
    ProxyCommand none
Host aliased
    HostKeyAlias other-name
Host apart
    UserKnownHostsFile /dev/null
Host matched
    Port 2200
Match host matched exec \"touch /never/run\"
    User nobody
Match exec \"touch /never/run\" host elsewhere
    User nobody
Match originalhost direct
    User somebody
Match all
    Port 2222
",
    );
    let notes: Vec<_> = config.hosts.iter().map(|host| &*host.notes).collect();
    assert_eq!(
        notes,
        [
            &[][..],
            &[Note::ProxyCommand],
            &[Note::Match],
            &[Note::HostKeyAlias],
            &[Note::UserKnownHostsFile],
            &[Note::Match],
            // The jump host of the first one.
            &[],
        ]
    );
    assert_eq!(ways(&config)[0], ["gate.example.com"]);
    // What needs no command and no network is taken over.
    assert_eq!(target(&config.hosts[2]), "somebody@direct:2222");
    assert_eq!(
        target(&config.hosts[5]),
        format!("{}@matched:2200", local_user())
    );
}

#[test]
fn notes_port_forwards_of_every_kind_once() {
    let hosts = "\
Host local
    LocalForward 5432 db.internal:5432
    LocalForward 127.0.0.1:8080 localhost:80
Host remote
    RemoteForward 8080 localhost:3000
Host proxy-on-the-host
    RemoteForward 1080
Host dynamic
    DynamicForward 1080
Host all
    LocalForward 5432 db.internal:5432
    RemoteForward 8080 localhost:3000
    DynamicForward 1080
Host none
    Port 2222
";
    let notes = |config: &str| {
        let hosts = read(config).hosts.into_iter();
        hosts.map(|host| host.notes).collect::<Vec<_>>()
    };
    let noted = vec![Note::PortForwards];
    let mut expected = vec![noted.clone(); 5];
    expected.push(Vec::new());
    assert_eq!(notes(hosts), expected);

    let for_all = format!("{hosts}Host *\n    DynamicForward 1081\n");
    assert_eq!(notes(&for_all), vec![noted; 6]);
}

#[test]
fn follows_includes_relative_to_the_config() {
    let files = Files::new(&[
        (
            "config",
            "\
Include conf.d/*.conf missing-*
Host inner
    Include only-inner
    Port 2222
Host *
    User deploy
",
        ),
        ("conf.d/b.conf", "Host b\n  HostName b.example.com\n"),
        ("conf.d/a.conf", "Host a\n  Include \"conf.d/nested\"\n"),
        ("conf.d/nested", "HostName a.example.com\n"),
        ("conf.d/.hidden.conf", "Host hidden\n"),
        ("conf.d/ignored", "Host ignored\n"),
        ("conf.d/folder.conf/file", ""),
        // Only ever applies to `inner`, so `ssh unreachable` does not see it.
        (
            "only-inner",
            "User inside\nHost unreachable\n  Port 1\nHost inn*\n  HostName inner.example.com\n",
        ),
    ]);
    let config = files.read();
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    assert_eq!(aliases(&config), ["a", "b", "inner"]);
    assert_eq!(
        targets(&config),
        [
            "deploy@a.example.com:22",
            "deploy@b.example.com:22",
            "inside@inner.example.com:2222",
        ]
    );
}

#[test]
fn reports_unusable_lines_and_reads_the_rest() {
    let files = Files::new(&[
        (
            "config",
            "\
\u{feff}Host atlas
    Port many
    Port 0
    Speed fast
    Port 2222
    \"
Host
    User lost
Match nonsense atlas
    User lost
Include missing
Include broken
Host harbor
    IgnoreUnknown Spe*,Other
    speed fast
",
        ),
        ("broken", "Host quarry\n  HostName \"open\n  Port 2200\n"),
    ]);
    let config = files.read();
    let user = local_user();
    assert_eq!(aliases(&config), ["atlas", "harbor"]);
    assert_eq!(
        targets(&config),
        [format!("{user}@atlas:2222"), format!("{user}@harbor:22")]
    );
    let missing = files.path("missing");
    assert_eq!(
        config.problems,
        [
            files.problem("config", 2, ProblemKind::InvalidLine),
            files.problem("config", 3, ProblemKind::InvalidLine),
            files.problem("config", 4, ProblemKind::UnknownOption),
            files.problem("config", 6, ProblemKind::InvalidLine),
            files.problem("config", 7, ProblemKind::InvalidLine),
            files.problem("config", 9, ProblemKind::InvalidLine),
            files.problem("config", 11, ProblemKind::MissingFile(missing)),
            files.problem("broken", 2, ProblemKind::InvalidLine),
        ]
    );
}

#[test]
fn only_comments_may_be_something_else_than_utf_8() {
    let files = Files::new(&[]);
    let content = b"# M\xfcnchen\nHost atlas\n  HostName m\xfcnchen.example.com\n  Port 2222\n";
    fs::write(files.path("config"), content).unwrap();
    let config = files.read();
    assert_eq!(targets(&config), [format!("{}@atlas:2222", local_user())]);
    let problem = files.problem("config", 3, ProblemKind::InvalidLine);
    assert_eq!(config.problems, [problem]);
}

#[test]
fn stops_at_include_loops() {
    let files = Files::new(&[
        ("config", "Include config\nInclude a\nHost atlas\n"),
        ("a", "Include b\nHost harbor\n"),
        ("b", "Host quarry\nInclude a\n"),
    ]);
    let config = files.read();
    let canonical = |name| files.path(name).canonicalize().unwrap();
    assert_eq!(
        config.problems,
        [
            files.problem("config", 1, ProblemKind::IncludeLoop(canonical("config"))),
            files.problem("b", 2, ProblemKind::IncludeLoop(canonical("a"))),
        ]
    );
    assert_eq!(aliases(&config), ["quarry", "harbor", "atlas"]);
}

#[test]
fn limits_how_much_is_included() {
    // Every file includes all of them, which are more ways than can be tried.
    let names: Vec<_> = (0..20)
        .map(|number| format!("conf.d/{number:02}"))
        .collect();
    let mut all = vec![("config", "Include conf.d/*\nHost atlas\n")];
    all.extend(names.iter().map(|name| (&**name, "Include conf.d/*\n")));
    let config = Files::new(&all).read();
    assert_eq!(aliases(&config), ["atlas"]);
    let kinds: Vec<_> = config
        .problems
        .iter()
        .map(|problem| &problem.kind)
        .collect();
    assert!(kinds.contains(&&ProblemKind::TooManyIncludes));

    // A chain without a loop that would need a lot of the stack.
    let names: Vec<_> = (0..1000).map(|number| number.to_string()).collect();
    let next: Vec<_> = (1..=1000)
        .map(|number| format!("Include {number}\n"))
        .collect();
    let mut chain = vec![("config", "Include 0\nHost atlas\n")];
    chain.extend(
        names
            .iter()
            .map(|name| &**name)
            .zip(next.iter().map(|line| &**line)),
    );
    let config = Files::new(&chain).read();
    assert_eq!(aliases(&config), ["atlas"]);
    assert_eq!(config.problems.len(), 1);
    assert_eq!(config.problems[0].kind, ProblemKind::TooManyIncludes);
}

/// Like a log file that was chosen by mistake.
#[test]
fn limits_how_many_problems_it_reports() {
    let config = read(&"no such option\n".repeat(3000));
    assert_eq!(config.problems.len(), 1000);
}

#[test]
fn says_why_the_config_itself_cannot_be_read() {
    let files = Files::new(&[("folder/file", "")]);
    let error = |name| read_ssh_config(&files.path(name)).err().unwrap();
    assert_eq!(error("missing"), SshConfigError::NotFound);
    assert_eq!(error("folder"), SshConfigError::Unreadable);
}

#[test]
fn reports_includes_with_patterns_it_does_not_support() {
    let files = Files::new(&[
        (
            "config",
            "Include conf.d/[0-9]*.conf\nInclude conf.d/%h*\nInclude conf.d/[0-9].conf\nHost atlas\n",
        ),
        ("conf.d/1.conf", "Host harbor\n"),
    ]);
    let config = files.read();
    assert_eq!(aliases(&config), ["atlas"]);
    assert_eq!(
        config.problems,
        [1, 2, 3].map(|line| files.problem("config", line, ProblemKind::UnsupportedInclude))
    );
}

#[test]
fn a_quoted_keyword_starts_a_block_as_well() {
    let config = read(
        "\
Host atlas
\"Match\" host elsewhere
    User nobody
\"Host\" harbor
    \"Port\" 2222
Mat\"ch\" host elsewhere
    User nobody
\"Match\" nonsense
    User nobody
\"\" Include config
",
    );
    let user = local_user();
    assert_eq!(
        targets(&config),
        [format!("{user}@atlas:22"), format!("{user}@harbor:2222")]
    );
    let problems: Vec<_> = config
        .problems
        .iter()
        .map(|it| (it.line, &it.kind))
        .collect();
    assert_eq!(
        problems,
        [
            (8, &ProblemKind::InvalidLine),
            (10, &ProblemKind::UnknownOption),
        ]
    );
}

#[test]
fn only_the_first_proxy_setting_counts() {
    let config = read(
        "\
Host jump
    ProxyJump gate.example.com
    ProxyCommand nc %h %p
Host command
    ProxyCommand nc %h %p
    ProxyJump gate.example.com
Host direct
    ProxyCommand none
Host also-direct
    ProxyJump none
Host *
    ProxyCommand nc %h %p
    ProxyJump gate.example.com
",
    );
    let notes: Vec<_> = config.hosts.iter().map(|host| &*host.notes).collect();
    assert_eq!(
        notes,
        [
            &[][..],
            &[Note::ProxyCommand],
            &[],
            &[],
            &[Note::ProxyCommand]
        ]
    );
    let none: [&str; 0] = [];
    assert_eq!(
        ways(&config),
        [&["gate.example.com"][..], &none, &none, &none, &none]
    );
}

#[test]
fn finds_the_jump_hosts() {
    let config = read(
        "\
Host list
    ProxyJump gate,harbor,[2001:db8::1]:2222
Host named
    ProxyJump root@gate:2200
Host url
    ProxyJump ssh://miner@quarry.internal:2222/
Host same
    ProxyJump GATE.example.com
Host unreadable
    ProxyJump lonely.example.com,%h.example.com
Host no-port
    ProxyJump gate:0
Host none
    ProxyJump none
Host gate
    HostName gate.example.com
    IdentityFile /keys/%r
Host harbor
    ProxyJump quarry.internal
Host *.internal
    ProxyJump far.internal
Host *
    User deploy
    ProxyJump gate
",
    );
    let none: &[&str] = &[];
    let quarry = "miner@quarry.internal:2222";
    let expected = [
        ("list", &["gate", "harbor", "[2001:db8::1]:2222"][..]),
        ("named", &["root@gate:2200"]),
        ("url", &[quarry]),
        ("same", &["gate"]),
        ("unreadable", none),
        ("no-port", none),
        ("none", none),
        // The one for all hosts does not lead over itself.
        ("gate", none),
        ("harbor", &["quarry.internal"]),
        ("[2001:db8::1]:2222", &["gate"]),
        ("root@gate:2200", &["gate"]),
        (quarry, &["far.internal"]),
        ("quarry.internal", &["far.internal"]),
        ("far.internal", none),
    ];
    let ways = ways(&config);
    let found: Vec<_> = aliases(&config)
        .into_iter()
        .zip(ways.iter().map(|way| &**way))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(
        targets(&config)[9..],
        [
            "deploy@2001:db8::1:2222",
            "root@gate.example.com:2200",
            quarry,
            "deploy@quarry.internal:22",
            "deploy@far.internal:22",
        ]
    );
    // What the config says about its name counts, but not against the `ProxyJump`.
    assert_eq!(
        config.hosts[10].identity_files,
        [PathBuf::from("/keys/root")]
    );
    let unreadable = config.hosts.iter().filter(|host| !host.notes.is_empty());
    let unreadable: Vec<_> = unreadable
        .map(|host| (&*host.alias, &*host.notes))
        .collect();
    let note = &[Note::ProxyJump][..];
    assert_eq!(unreadable, [("unreadable", note), ("no-port", note)]);
}

#[cfg(unix)]
#[test]
fn reports_a_folder_it_may_not_look_into() {
    use std::os::unix::fs::PermissionsExt;

    let files = Files::new(&[
        (
            "config",
            "Include closed/* missing/* config/*\nInclude unsearchable/*\nHost atlas\n",
        ),
        ("closed/hosts", "Host harbor\n"),
        ("unsearchable/hosts", "Host quarry\n"),
    ]);
    let set_mode = |name, mode| {
        fs::set_permissions(files.path(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode("closed", 0o000);
    // Names its files, but does not let anyone read them.
    set_mode("unsearchable", 0o400);
    let config = files.read();
    set_mode("closed", 0o700);
    set_mode("unsearchable", 0o700);

    assert_eq!(aliases(&config), ["atlas"]);
    let unreadable = |name| ProblemKind::UnreadableFile(files.path(name));
    assert_eq!(
        config.problems,
        [
            files.problem("config", 1, unreadable("closed")),
            files.problem("config", 2, unreadable("unsearchable/hosts")),
        ]
    );
}
