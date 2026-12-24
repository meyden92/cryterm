use cryterm_vault::{Contents, Host, HostId, HostLogin, IdentityId, Login};

/// Where in the Vault a login is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginOwner {
    Host(HostId),
    Identity(IdentityId),
}

impl LoginOwner {
    /// Of the login that the Host uses.
    pub fn of(host: &Host) -> Self {
        match host.login {
            HostLogin::Own(_) => Self::Host(host.id),
            HostLogin::Identity(id) => Self::Identity(id),
        }
    }

    /// `None` if it is gone, or if the Host has an Identity by now. Finds it in the
    /// Trash as well.
    pub fn login(self, contents: &Contents) -> Option<&Login> {
        match self {
            Self::Host(id) => {
                let host = contents.hosts.iter().find(|host| host.id == id)?;
                match &host.login {
                    HostLogin::Own(login) => Some(login),
                    HostLogin::Identity(_) => None,
                }
            }
            Self::Identity(id) => {
                let mut identities = contents.identities.iter();
                let identity = identities.find(|identity| identity.id == id)?;
                Some(&identity.login)
            }
        }
    }

    pub fn login_mut(self, contents: &mut Contents) -> Option<&mut Login> {
        match self {
            Self::Host(id) => {
                let host = contents.hosts.iter_mut().find(|host| host.id == id)?;
                match &mut host.login {
                    HostLogin::Own(login) => Some(login),
                    HostLogin::Identity(_) => None,
                }
            }
            Self::Identity(id) => {
                let mut identities = contents.identities.iter_mut();
                let identity = identities.find(|identity| identity.id == id)?;
                Some(&mut identity.login)
            }
        }
    }
}
