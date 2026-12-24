use cryterm_ui::DetailList;
use cryterm_vault::{Contents, EntryValue, Host, HostLogin, HostValue, IdentityValue, Login};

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
    let is_own = |login: &HostLogin| match login {
        HostLogin::Own(login) => has_password(login),
        HostLogin::Identity(_) => false,
    };
    let keys = contents.keys.iter().map(|key| {
        let hosts = names(hosts_with_key(contents, key.id));
        ("SSH key", format!("{}: {hosts}", key.name))
    });
    let own = contents.hosts.iter().filter(|host| is_own(&host.login));
    let own = own.map(|host| ("Password", format!("Host {}", host.name)));
    let identities = contents.identities.iter();
    let shared = identities.filter(|identity| has_password(&identity.login));
    let shared = shared.map(|identity| {
        let hosts = names(hosts_with_identity(contents, identity.id));
        ("Password", format!("Identity {}: {hosts}", identity.name))
    });
    // The one that does not apply here may be the one that a Host takes.
    let disputed = contents.conflicts.iter().filter_map(|conflict| {
        let entry = match &conflict.other {
            EntryValue::Host(id, HostValue::Login(login)) if is_own(login) => {
                let host = contents.hosts.iter().find(|host| host.id == *id)?;
                format!("Host {}", host.name)
            }
            EntryValue::Identity(id, IdentityValue::Login(login)) if has_password(login) => {
                let mut identities = contents.identities.iter();
                let identity = identities.find(|identity| identity.id == *id)?;
                format!("Identity {}", identity.name)
            }
            _ => return None,
        };
        Some((
            "Password",
            format!("{entry}, the other value of a conflict"),
        ))
    });
    let rows = keys.chain(own).chain(shared).chain(disputed);
    rows.fold(DetailList::new("lost-secrets"), |list, (kind, text)| {
        list.row(kind, text)
    })
}
