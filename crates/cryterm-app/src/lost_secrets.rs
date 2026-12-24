use cryterm_ui::DetailList;
use cryterm_vault::{Contents, Host, HostLogin, Login};

use crate::{identities::hosts_with_identity, keys_area::hosts_with_key};

fn names<'a>(hosts: impl Iterator<Item = &'a Host>) -> String {
    let names: Vec<_> = hosts.map(|host| host.name.as_str()).collect();
    match names.is_empty() {
        true => "no host uses it".to_owned(),
        false => names.join(", "),
    }
}

/// What the user has to replace after somebody else may have read the Vault: every SSH
/// key and every saved password, with the Hosts that use them. Also what is in the Trash,
/// because it may still open something.
pub(crate) fn lost_secrets(contents: &Contents) -> DetailList {
    let has_password = |login: &Login| login.password.is_some();
    let keys = contents.keys.iter().map(|key| {
        let hosts = names(hosts_with_key(contents, key.id));
        ("SSH key", format!("{}: {hosts}", key.name))
    });
    let own = contents.hosts.iter().filter(|host| match &host.login {
        HostLogin::Own(login) => has_password(login),
        HostLogin::Identity(_) => false,
    });
    let own = own.map(|host| ("Password", format!("Host {}", host.name)));
    let identities = contents.identities.iter();
    let shared = identities.filter(|identity| has_password(&identity.login));
    let shared = shared.map(|identity| {
        let hosts = names(hosts_with_identity(contents, identity.id));
        ("Password", format!("Identity {}: {hosts}", identity.name))
    });
    let rows = keys.chain(own).chain(shared);
    rows.fold(DetailList::new("lost-secrets"), |list, (kind, text)| {
        list.row(kind, text)
    })
}
