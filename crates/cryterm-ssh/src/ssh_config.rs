//! Reads the Hosts from an SSH config.
//!
//! `ssh2-config` understands the lines and works out what applies to a Host.
//! Finding the lines happens here, because it gives up at the first unusable
//! line without saying which one, and follows a chain of includes until the
//! stack overflows.

use std::{
    borrow::Cow,
    collections::HashMap,
    env, fs, io, mem,
    path::{Component, Path, PathBuf, is_separator},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use ssh2_config::{
    DefaultAlgorithms, Host, HostClause, HostParams, HostQuery, MatchClause, MatchCriterion,
    ParseRule, SshConfig, SshParserError,
};

use crate::file::{self, MAX_CONFIG_SIZE};

const DEFAULT_PORT: u16 = 22;

/// The home folder for `ssh2-config`, a path that cannot exist. It has no need
/// to open files, but would look for relative includes in the real one.
const NOWHERE: &str = "\0";

/// How deep includes may be nested, as in OpenSSH.
const MAX_INCLUDE_DEPTH: usize = 16;

/// How many files are read at most. Files that include each other through a
/// wildcard would otherwise be read in every possible order.
const MAX_INCLUDED_FILES: usize = 1000;

/// How many problems are reported at most. A long file that is not a config has
/// one in every line.
const MAX_PROBLEMS: usize = 1000;

/// What an SSH config says about the Hosts it names.
pub struct SshConfigHosts {
    /// After those with a name of their own come the ones that are only Jump Hosts of
    /// others. The name of such a one is what the config writes for it.
    pub hosts: Vec<ConfiguredHost>,
    /// What could not be read. The rest is in `hosts`.
    pub problems: Vec<Problem>,
}

/// A Host that an SSH config names, not just a pattern.
pub struct ConfiguredHost {
    pub alias: String,
    pub address: String,
    pub port: u16,
    /// The name of the local user when the config has none, or empty if that is
    /// unknown.
    pub user: String,
    /// In the order OpenSSH tries them. Not all of them need to exist.
    pub identity_files: Vec<PathBuf>,
    /// The way to the Host, as positions in [`SshConfigHosts::hosts`]. The first one is
    /// reached on its own way, the others over the one before. Never leads over the
    /// Host itself, but the ways of several Hosts can make a loop.
    pub jump_hosts: Vec<usize>,
    pub notes: Vec<Note>,
}

/// Something that changes how OpenSSH connects to a Host, or what it does with the
/// connection, and is not taken over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// It cannot be read, so the way to the Host is missing.
    ProxyJump,
    ProxyCommand,
    /// The host key is known by another name than the address.
    HostKeyAlias,
    /// The trusted keys are not in the `known_hosts` beside the config.
    UserKnownHostsFile,
    /// Any number of `LocalForward`, `RemoteForward` and `DynamicForward`.
    PortForwards,
    /// Settings that apply under a condition. They are taken over if it can be
    /// checked without a command or the network, and is met.
    Match,
}

/// A line of an SSH config that is left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub file: PathBuf,
    /// Counted from 1.
    pub line: usize,
    pub kind: ProblemKind,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProblemKind {
    #[error("the line is not valid")]
    InvalidLine,
    #[error("the option is unknown")]
    UnknownOption,
    #[error("the included file {} does not exist", .0.display())]
    MissingFile(PathBuf),
    /// Or a folder in which a pattern has to look for files.
    #[error("the included file {} cannot be read", .0.display())]
    UnreadableFile(PathBuf),
    #[error("the environment variable {0} is not set")]
    UnsetVariable(String),
    #[error("the include has a pattern or token that is not supported")]
    UnsupportedInclude,
    #[error("the file {} includes itself", .0.display())]
    IncludeLoop(PathBuf),
    #[error("too many files are included")]
    TooManyIncludes,
}

/// Why nothing of an SSH config can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SshConfigError {
    #[error("the file does not exist")]
    NotFound,
    #[error("the file cannot be read")]
    Unreadable,
}

/// Reads the Hosts from an SSH config and the files it includes. A relative
/// `Include` starts at the folder of the config, which for `~/.ssh/config` is
/// the same as in OpenSSH.
pub fn read_ssh_config(path: &Path) -> Result<SshConfigHosts, SshConfigError> {
    read_with_variables(path, |name| env::var(name).ok())
}

fn read_with_variables(
    path: &Path,
    variable: fn(&str) -> Option<String>,
) -> Result<SshConfigHosts, SshConfigError> {
    let content = read_lossy(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => SshConfigError::NotFound,
        _ => SshConfigError::Unreadable,
    })?;
    let mut reader = Reader {
        variable,
        home: env::home_dir(),
        folder: match path.parent() {
            Some(folder) if folder != Path::new("") => folder.to_owned(),
            _ => PathBuf::from("."),
        },
        rules: Vec::new(),
        aliases: Vec::new(),
        problems: Vec::new(),
        ignored_options: Vec::new(),
        open_files: path.canonicalize().into_iter().collect(),
        included_files: 0,
    };
    reader.read(path, &content, &[]);
    Ok(reader.finish())
}

struct Reader {
    /// Looks up an environment variable.
    variable: fn(&str) -> Option<String>,
    home: Option<PathBuf>,
    /// Where relative includes start.
    folder: PathBuf,
    /// Every block in the order in which it counts. A block with an `Include`
    /// is split around the blocks of the included file.
    rules: Vec<Host>,
    aliases: Vec<String>,
    problems: Vec<Problem>,
    /// Patterns from `IgnoreUnknown`.
    ignored_options: Vec<HostClause>,
    /// The file being read and those that led to it, as canonical paths.
    open_files: Vec<PathBuf>,
    included_files: usize,
}

impl Reader {
    /// Reads a file that is included where `conditions` hold.
    fn read(&mut self, file: &Path, content: &str, conditions: &[MatchClause]) {
        let mut rule = Host::new(vec![HostClause::new("*".to_owned(), false)], no_params());
        restrict(&mut rule, conditions);
        // Editors on Windows may start a file with a mark.
        let content = content.trim_start_matches('\u{feff}');
        for (index, line) in content.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let at = |kind| Problem {
                file: file.to_owned(),
                line: index + 1,
                kind,
            };
            let line = &*without_quoted_keyword(line);
            let keyword = keyword_of(line);
            let starts_block = ["host", "match"].contains(&&*keyword.to_ascii_lowercase());

            if keyword.eq_ignore_ascii_case("include") {
                let Some(arguments) = self.include_arguments(&line[keyword.len()..]) else {
                    self.report(at(ProblemKind::InvalidLine));
                    continue;
                };
                let rest = Host {
                    params: no_params(),
                    ..rule.clone()
                };
                self.rules.push(rule);
                for argument in arguments {
                    match self.include_path(&argument) {
                        Ok(pattern) => self.include(&pattern, &conditions_of(&rest), at),
                        Err(kind) => self.report(at(kind)),
                    }
                }
                rule = rest;
                continue;
            }

            let mut parsed = match self.parse(line) {
                Ok(blocks) => blocks,
                Err(kind) => {
                    if let Some(kind) = kind {
                        self.report(at(kind));
                    }
                    if starts_block {
                        // What follows must not count for the block before.
                        self.rules.push(rule);
                        rule = Host::new(Vec::new(), no_params());
                    }
                    continue;
                }
            };
            if parsed.len() > 1 {
                let mut block = parsed.pop().expect("the line starts a block");
                if let Some(criteria) = &mut block.criteria
                    && criteria
                        .iter()
                        .any(|clause| clause.criterion != MatchCriterion::All)
                {
                    criteria.push(match_marker());
                }
                let names = block.pattern.clone();
                restrict(&mut block, conditions);
                self.add_aliases(names, &block);
                self.rules.push(rule);
                rule = block;
            } else {
                for name in parsed[0].params.ignore_unknown.iter().flatten() {
                    let pattern = HostClause::new(name.to_ascii_lowercase(), false);
                    self.ignored_options.push(pattern);
                }
                let mut params = parsed.swap_remove(0).params;
                if let Some(paths) = params.identity_file.take() {
                    let paths = paths.iter().map(|path| {
                        let path = match (path.strip_prefix(NOWHERE), &self.home) {
                            (Err(_), _) => path.clone(),
                            (Ok(rest), Some(home)) => home.join(rest),
                            (Ok(_), None) => return Err(ProblemKind::InvalidLine),
                        };
                        let path = self.expand_variables(&path.to_string_lossy())?;
                        Ok(PathBuf::from(path))
                    });
                    match paths.collect() {
                        Ok(paths) => params.identity_file = Some(paths),
                        Err(kind) => self.report(at(kind)),
                    }
                }
                // Either of the two keeps a later one of both from counting.
                // In one field `ssh2-config` sees to that, with an empty list
                // for a command, which cannot be written as a `ProxyJump`.
                if let Some(command) = params.proxy_command.take() {
                    let is_none = is_none(&command);
                    params.proxy_jump = Some(is_none.then_some(command).into_iter().collect());
                }
                rule.params.overwrite_if_none(&params);
            }
        }
        self.rules.push(rule);
    }

    /// The blocks that a single line makes: one for the options before the
    /// first block, and the one it starts. The error is `None` for an option
    /// that the config itself says to ignore.
    fn parse(&self, line: &str) -> Result<Vec<Host>, Option<ProblemKind>> {
        if line.contains(char::REPLACEMENT_CHARACTER) {
            return Err(Some(ProblemKind::InvalidLine));
        }
        // `ssh2-config` would open the files itself.
        if keyword_of(line.trim()).eq_ignore_ascii_case("include") {
            return Err(Some(ProblemKind::InvalidLine));
        }
        let config = SshConfig::default()
            .default_algorithms(DefaultAlgorithms::empty())
            .home_dir(NOWHERE);
        match config.parse(&mut line.as_bytes(), ParseRule::STRICT) {
            Ok(config) if config.get_hosts()[0].params.port == Some(0) => {
                Err(Some(ProblemKind::InvalidLine))
            }
            Ok(config) => Ok(config.get_hosts().clone()),
            Err(SshParserError::UnknownField(name, _)) => {
                let name = name.to_ascii_lowercase();
                let mut ignored = self.ignored_options.iter();
                let is_ignored = ignored.any(|pattern| pattern.intersects(&name));
                Err((!is_ignored).then_some(ProblemKind::UnknownOption))
            }
            Err(_) => Err(Some(ProblemKind::InvalidLine)),
        }
    }

    /// Splits the arguments of an `Include`, or returns `None` if they are not
    /// valid. `Host` is written in the same way.
    fn include_arguments(&self, arguments: &str) -> Option<Vec<String>> {
        let block = self.parse(&format!("Host{arguments}")).ok()?.pop()?;
        Some(block.pattern.iter().map(HostClause::to_string).collect())
    }

    /// The path that an argument of an `Include` stands for, with wildcards.
    fn include_path(&self, argument: &str) -> Result<PathBuf, ProblemKind> {
        // A token like `%h` would make the files depend on the Host.
        if argument.contains('%') {
            return Err(ProblemKind::UnsupportedInclude);
        }
        let path = self.expand_variables(argument)?.replace("%%", "%");
        if path.contains('[') {
            return Err(ProblemKind::UnsupportedInclude);
        }
        Ok(match (path.strip_prefix('~'), &self.home) {
            (Some(""), Some(home)) => home.clone(),
            (Some(rest), Some(home)) if rest.starts_with(is_separator) => {
                home.join(rest.trim_start_matches(is_separator))
            }
            _ => self.folder.join(path),
        })
    }

    /// Replaces variables like `${HOME}`. A `%` in a value becomes `%%`, so that
    /// it does not start a token.
    fn expand_variables(&self, text: &str) -> Result<String, ProblemKind> {
        let mut expanded = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("${") {
            let (name, after) = after.split_once('}').ok_or(ProblemKind::InvalidLine)?;
            let value =
                (self.variable)(name).ok_or_else(|| ProblemKind::UnsetVariable(name.to_owned()))?;
            expanded.push_str(before);
            expanded.push_str(&value.replace('%', "%%"));
            rest = after;
        }
        Ok(expanded + rest)
    }

    /// Reads all files that match `pattern`.
    fn include(
        &mut self,
        pattern: &Path,
        conditions: &[MatchClause],
        at: impl Fn(ProblemKind) -> Problem,
    ) {
        for path in matching_files(pattern) {
            let path = match path {
                Ok(path) => path,
                Err(folder) => {
                    self.report(at(ProblemKind::UnreadableFile(folder)));
                    continue;
                }
            };
            let canonical = match path.canonicalize() {
                Ok(canonical) => canonical,
                Err(error) => {
                    self.report(at(unreadable(path, &error)));
                    continue;
                }
            };
            if self.open_files.contains(&canonical) {
                self.report(at(ProblemKind::IncludeLoop(canonical)));
                continue;
            }
            if self.open_files.len() > MAX_INCLUDE_DEPTH
                || self.included_files == MAX_INCLUDED_FILES
            {
                self.report(at(ProblemKind::TooManyIncludes));
                return;
            }
            let content = match read_lossy(&path) {
                Ok(content) => content,
                Err(error) => {
                    self.report(at(unreadable(path, &error)));
                    continue;
                }
            };
            self.included_files += 1;
            self.open_files.push(canonical);
            self.read(&path, &content, conditions);
            self.open_files.pop();
        }
    }

    /// Reports a line once, however often its file is included.
    fn report(&mut self, problem: Problem) {
        if self.problems.len() < MAX_PROBLEMS && !self.problems.contains(&problem) {
            self.problems.push(problem);
        }
    }

    /// Adds the names that `block` can be reached by. A name in an included
    /// file may be out of reach, because the block around the `Include` does
    /// not match it.
    fn add_aliases(&mut self, names: Vec<HostClause>, block: &Host) {
        let mut by_name = conditions_of(block);
        by_name.retain(|clause| matches!(clause.criterion, MatchCriterion::OriginalHost(_)));
        let block = SshConfig::from_hosts(vec![Host::new_match(by_name, no_params())]);
        for HostClause { pattern, negated } in names {
            if !negated
                && !has_wildcard(&pattern)
                && !self.aliases.contains(&pattern)
                && block.intersecting_hosts(&pattern).next().is_some()
            {
                self.aliases.push(pattern);
            }
        }
    }

    fn finish(self) -> SshConfigHosts {
        let local_user = local_user();
        let depends_on_match = Arc::new(AtomicBool::new(false));
        let asked = depends_on_match.clone();
        let config = SshConfig::from_hosts(self.rules)
            .default_algorithms(DefaultAlgorithms::empty())
            // Asked about conditions that need a command or the network, and
            // about the marker, once all others of the block are met.
            .match_hook(move |context| {
                asked.store(true, Ordering::Relaxed);
                (*context.criterion == match_marker().criterion).then_some(true)
            });
        // What `ssh jump` connects to.
        let look_up = |jump: JumpTarget| {
            depends_on_match.store(false, Ordering::Relaxed);
            let mut query = HostQuery::new(&*jump.host).local_user(&*local_user);
            if let Some(user) = &jump.user {
                query = query.user(user);
            }
            let mut params = config.query_with(&query);
            params.user = jump.user.or(params.user);
            params.port = jump.port.or(params.port);
            let depends_on_match = depends_on_match.load(Ordering::Relaxed);
            configured_host(
                jump.host,
                params,
                depends_on_match,
                &local_user,
                self.home.as_deref(),
            )
        };
        let named = self.aliases.into_iter().map(JumpTarget::alias);
        let (mut hosts, mut jumps): (Vec<_>, Vec<_>) = named.map(look_up).unzip();
        // Every `ProxyJump` stands for the same Host wherever it is.
        let mut found = HashMap::new();
        let mut index = 0;
        while index < hosts.len() {
            let texts = mem::take(&mut jumps[index]).into_iter();
            let targets = texts.map(|text| JumpTarget::parse(&text).map(|target| (text, target)));
            let Some(targets) = targets.collect::<Option<Vec<_>>>() else {
                hosts[index].notes.insert(0, Note::ProxyJump);
                index += 1;
                continue;
            };
            let way = targets.into_iter().map(|(text, target)| {
                if let Some(position) = found.get(&text) {
                    return *position;
                }
                let (host, further_jumps) = look_up(target);
                let same = |other: &&ConfiguredHost| is_same_target(other, &host);
                let by_name = hosts
                    .iter()
                    .position(|other| same(&other) && other.alias == host.alias);
                let position = by_name.or_else(|| hosts.iter().position(|other| same(&other)));
                let position = position.unwrap_or_else(|| {
                    let alias = without_scheme(&text).to_owned();
                    hosts.push(ConfiguredHost { alias, ..host });
                    jumps.push(further_jumps);
                    hosts.len() - 1
                });
                found.insert(text, position);
                position
            });
            let mut way: Vec<_> = way.collect();
            // A `ProxyJump` for all Hosts counts for the Jump Hosts as well.
            let itself = |jump: &usize| is_same_target(&hosts[*jump], &hosts[index]);
            if let Some(end) = way.iter().position(itself) {
                way.truncate(end);
            }
            hosts[index].jump_hosts = way;
            index += 1;
        }
        SshConfigHosts {
            hosts,
            problems: self.problems,
        }
    }
}

fn unreadable(path: PathBuf, error: &io::Error) -> ProblemKind {
    match error.kind() {
        io::ErrorKind::NotFound => ProblemKind::MissingFile(path),
        _ => ProblemKind::UnreadableFile(path),
    }
}

/// A Host as it is given to `ssh`, or as a part of a `ProxyJump`.
struct JumpTarget {
    host: String,
    user: Option<String>,
    port: Option<u16>,
}

impl JumpTarget {
    fn alias(host: String) -> Self {
        Self {
            host,
            user: None,
            port: None,
        }
    }

    /// Reads `[user@]host[:port]`, also behind `ssh://`. Tokens and encoded characters
    /// are not supported.
    fn parse(text: &str) -> Option<Self> {
        let target = without_scheme(text);
        let (user, target) = match target.rsplit_once('@') {
            Some((user, target)) => (Some(user), target),
            None => (None, target),
        };
        let (host, port) = match target.strip_prefix('[') {
            Some(target) => {
                let (host, rest) = target.split_once(']')?;
                match rest {
                    "" => (host, None),
                    rest => (host, Some(rest.strip_prefix(':')?)),
                }
            }
            None => match target.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (target, None),
            },
        };
        let is_valid = |part: &str| {
            let is_unusual = |c: char| c.is_whitespace() || c.is_control() || "%/;[]".contains(c);
            !part.is_empty() && !part.starts_with('-') && !part.contains(is_unusual)
        };
        if !is_valid(host) || !user.is_none_or(is_valid) {
            return None;
        }
        Some(Self {
            host: host.to_owned(),
            user: user.map(str::to_owned),
            port: match port {
                None => None,
                Some(port) => Some(port.parse().ok().filter(|port| *port != 0)?),
            },
        })
    }
}

fn without_scheme(target: &str) -> &str {
    match target.strip_prefix("ssh://") {
        Some(target) => target.strip_suffix('/').unwrap_or(target),
        None => target,
    }
}

/// Whether both are the same account of the same server.
fn is_same_target(one: &ConfiguredHost, other: &ConfiguredHost) -> bool {
    one.address.eq_ignore_ascii_case(&other.address)
        && (one.port, &one.user) == (other.port, &other.user)
}

/// The Host without its Jump Hosts, and those as the config writes them.
fn configured_host(
    alias: String,
    params: HostParams,
    depends_on_match: bool,
    local_user: &str,
    home: Option<&Path>,
) -> (ConfiguredHost, Vec<String>) {
    let address = params.host_name.map_or_else(
        || alias.clone(),
        |name| expand(&name, |token| (token == 'h').then(|| alias.clone())),
    );
    let port = params.port.unwrap_or(DEFAULT_PORT);
    let user = params.user.unwrap_or_else(|| local_user.to_owned());

    let identity_files = params.identity_file.into_iter().flatten();
    let identity_files = identity_files
        .filter_map(|path| path.into_os_string().into_string().ok())
        .filter(|path| !is_none(path))
        .map(|path| {
            let path = expand(&path, |token| match token {
                'd' => Some(home?.to_str()?.to_owned()),
                'h' => Some(address.clone()),
                'n' => Some(alias.clone()),
                'p' => Some(port.to_string()),
                'r' => Some(user.clone()),
                'u' => Some(local_user.to_owned()),
                _ => None,
            });
            PathBuf::from(path)
        })
        .collect();

    let mut notes = Vec::new();
    let jumps = match params.proxy_jump {
        None => Vec::new(),
        // See `Reader::read`.
        Some(jumps) if jumps.is_empty() => {
            notes.push(Note::ProxyCommand);
            jumps
        }
        Some(jumps) if jumps.iter().all(|jump| is_none(jump)) => Vec::new(),
        Some(jumps) => jumps,
    };
    if params.host_key_alias.is_some() {
        notes.push(Note::HostKeyAlias);
    }
    if params.user_known_hosts_file.is_some() {
        notes.push(Note::UserKnownHostsFile);
    }
    if !(params.local_forward.is_empty()
        && params.remote_forward.is_empty()
        && params.dynamic_forward.is_empty())
    {
        notes.push(Note::PortForwards);
    }
    if depends_on_match {
        notes.push(Note::Match);
    }
    let host = ConfiguredHost {
        alias,
        address,
        port,
        user,
        identity_files,
        jump_hosts: Vec::new(),
        notes,
    };
    (host, jumps)
}

/// Replaces tokens like `%h`. Those without a value stay as they are.
fn expand(text: &str, value: impl Fn(char) -> Option<String>) -> String {
    let mut expanded = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('%') {
        expanded.push_str(before);
        rest = after;
        let token = after.chars().next();
        let value = match token {
            Some('%') => Some("%".to_owned()),
            Some(token) => value(token),
            None => None,
        };
        match (token, value) {
            (Some(token), Some(value)) => {
                expanded.push_str(&value);
                rest = &after[token.len_utf8()..];
            }
            _ => expanded.push('%'),
        }
    }
    expanded + rest
}

fn is_none(value: &str) -> bool {
    value.eq_ignore_ascii_case("none")
}

/// Who is logged in to this computer. Empty if the system does not tell.
pub fn local_user() -> String {
    env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default()
}

fn no_params() -> HostParams {
    HostParams::new(&DefaultAlgorithms::empty())
}

/// Stands at the end of a `Match` block to notice that its conditions are met.
/// The parser accepts no such line.
fn match_marker() -> MatchClause {
    MatchClause::new(MatchCriterion::Version(String::new()), false)
}

/// Makes a block count only where `conditions` hold as well.
fn restrict(block: &mut Host, conditions: &[MatchClause]) {
    if conditions.is_empty() && block.criteria.is_none() {
        return;
    }
    let mut criteria = [conditions, &conditions_of(block)].concat();
    // Conditions that cannot be checked only matter when all others are met.
    criteria.sort_by_key(|clause| {
        !matches!(
            clause.criterion,
            MatchCriterion::All
                | MatchCriterion::Canonical
                | MatchCriterion::Final
                | MatchCriterion::Host(_)
                | MatchCriterion::OriginalHost(_)
                | MatchCriterion::User(_)
                | MatchCriterion::LocalUser(_)
        )
    });
    *block = Host::new_match(criteria, block.params.clone());
}

/// The conditions of a block, also for one that starts with `Host`.
fn conditions_of(block: &Host) -> Vec<MatchClause> {
    block.criteria.clone().unwrap_or_else(|| {
        let patterns: Vec<_> = block.pattern.iter().map(HostClause::to_string).collect();
        let criterion = MatchCriterion::OriginalHost(patterns.join(","));
        vec![MatchClause::new(criterion, false)]
    })
}

/// The keyword of a line, found in the same way as by `ssh2-config`.
fn keyword_of(line: &str) -> &str {
    line.split(|c: char| c == '=' || c.is_whitespace())
        .next()
        .unwrap_or_default()
}

/// OpenSSH allows quotes around the keyword of a line, `ssh2-config` mostly not.
fn without_quoted_keyword(line: &str) -> Cow<'_, str> {
    match line.strip_prefix('"').and_then(|rest| rest.split_once('"')) {
        Some((keyword, rest))
            if !keyword.is_empty() && keyword.chars().all(char::is_alphanumeric) =>
        {
            Cow::Owned(format!("{keyword} {rest}"))
        }
        _ => Cow::Borrowed(line),
    }
}

fn has_wildcard(pattern: &str) -> bool {
    pattern.contains(['*', '?'])
}

/// The files that a path with `*` and `?` stands for, in alphabetical order.
/// Without wildcards it is the path itself, whether it exists or not. An error
/// is a folder that cannot be read.
fn matching_files(pattern: &Path) -> Vec<Result<PathBuf, PathBuf>> {
    let mut paths = vec![PathBuf::new()];
    let mut unreadable = Vec::new();
    let mut has_wildcards = false;
    for component in pattern.components() {
        match component {
            Component::Normal(name) if has_wildcard(&name.to_string_lossy()) => {
                has_wildcards = true;
                let name = name.to_string_lossy();
                for folder in mem::take(&mut paths) {
                    match entries(&folder, &name) {
                        Ok(entries) => paths.extend(entries),
                        Err(error) if is_absent(&error) => {}
                        Err(_) => unreadable.push(Err(folder)),
                    }
                }
            }
            _ => paths.iter_mut().for_each(|path| path.push(component)),
        }
    }
    if has_wildcards {
        // What cannot be read stays, to be reported, and so does a broken link.
        paths.retain(|path| match path.symlink_metadata() {
            Ok(_) => !path.is_dir(),
            Err(error) => !is_absent(&error),
        });
    }
    unreadable.extend(paths.into_iter().map(Ok));
    unreadable
}

/// Whether there is nothing at a path, rather than something unreadable.
fn is_absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// What `pattern` matches in a folder. As in a shell, hidden files have to be
/// asked for.
fn entries(folder: &Path, pattern: &str) -> io::Result<Vec<PathBuf>> {
    let clause = HostClause::new(pattern.to_owned(), false);
    let mut paths = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if clause.intersects(&name) && (pattern.starts_with('.') || !name.starts_with('.')) {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

/// Reads a file, with a replacement character for everything that is not UTF-8.
fn read_lossy(path: &Path) -> io::Result<String> {
    let content = file::read(path, MAX_CONFIG_SIZE)?;
    Ok(String::from_utf8_lossy(&content).into_owned())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    /// Here, because a test cannot set variables of its own process.
    #[test]
    fn expands_environment_variables() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("config");
        let content = "\
Include ${PART}/hosts ${MISSING}/*
Host atlas
    IdentityFile /keys/${PART}/${ODD}-%h
    IdentityFile ${MISSING}/key
    IdentityFile ${PART
    IdentityFile $PART
";
        fs::write(&path, content).unwrap();
        fs::create_dir(folder.path().join("work")).unwrap();
        fs::write(folder.path().join("work/hosts"), "Host harbor\n").unwrap();

        let config = read_with_variables(&path, |name| match name {
            "PART" => Some("work".to_owned()),
            "ODD" => Some("100%h".to_owned()),
            _ => None,
        });
        let config = config.unwrap_or_else(|error| panic!("{error}"));

        let aliases: Vec<_> = config.hosts.iter().map(|host| &*host.alias).collect();
        assert_eq!(aliases, ["harbor", "atlas"]);
        assert_eq!(
            config.hosts[1].identity_files,
            [Path::new("/keys/work/100%h-atlas"), Path::new("$PART")]
        );
        let unset = || ProblemKind::UnsetVariable("MISSING".to_owned());
        let problems: Vec<_> = config
            .problems
            .into_iter()
            .map(|it| (it.line, it.kind))
            .collect();
        assert_eq!(
            problems,
            [(1, unset()), (4, unset()), (5, ProblemKind::InvalidLine)]
        );
    }
}
