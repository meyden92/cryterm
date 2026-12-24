//! The ways to the Hosts of an import. A config can reach a Jump Host in another way
//! for every Host behind it, but in CryTerm it has one way of its own.

use std::collections::{HashMap, HashSet};

use cryterm_vault::{Contents, Host, HostId};

use crate::route::{ARROW, jump_host_name};

/// A Host that a config offers.
pub(crate) struct Offered<'a> {
    /// What it gets if it is imported.
    pub id: HostId,
    pub name: &'a str,
    /// See [`cryterm_ssh::ConfiguredHost::jump_hosts`].
    pub jump_hosts: &'a [usize],
    /// The Host in the Vault that is used instead for the way to others.
    pub present: Option<HostId>,
    pub is_chosen: bool,
}

/// How an offered Host is reached after the import.
#[derive(Clone, Default)]
pub(crate) struct Way {
    pub jump_host: Option<HostId>,
    /// The names of all Jump Hosts.
    pub through: Option<String>,
    /// What is not as in the config.
    pub note: Option<String>,
    /// Whether the Host comes without the Jump Host that it has in the config.
    pub is_lost: bool,
    /// The name of a chosen Host that cannot be reached without this one.
    pub needed_by: Option<String>,
}

/// For Hosts that are not chosen, as if nobody needed them.
pub(crate) fn find_ways(contents: &Contents, offered: &[Offered]) -> Vec<Way> {
    let mut taken: Vec<_> = offered.iter().map(|host| host.is_chosen).collect();
    loop {
        let mut ways = Ways::new(contents, offered);
        ways.link(&taken);
        let needed_by = ways.needed_by();
        let mut is_complete = true;
        for (is_taken, needed_by) in taken.iter_mut().zip(&needed_by) {
            if needed_by.is_some() && !*is_taken {
                *is_taken = true;
                is_complete = false;
            }
        }
        // More Hosts can mean other ways.
        if is_complete {
            return ways.finish(needed_by);
        }
    }
}

struct Ways<'a> {
    contents: &'a Contents,
    offered: &'a [Offered<'a>],
    stored: HashMap<HostId, &'a Host>,
    positions: HashMap<HostId, usize>,
    /// The Jump Hosts of the offered Hosts.
    links: HashMap<HostId, HostId>,
    notes: Vec<Option<String>>,
    /// Whether the way of a Host would lead over itself.
    loops: Vec<bool>,
}

impl<'a> Ways<'a> {
    fn new(contents: &'a Contents, offered: &'a [Offered<'a>]) -> Self {
        let positions = offered.iter().enumerate();
        Self {
            contents,
            offered,
            stored: contents.hosts.iter().map(|host| (host.id, host)).collect(),
            positions: positions.map(|(index, host)| (host.id, index)).collect(),
            links: HashMap::new(),
            notes: vec![None; offered.len()],
            loops: vec![false; offered.len()],
        }
    }

    fn link(&mut self, taken: &[bool]) {
        let offered = self.offered;
        let ways: Vec<Vec<HostId>> = offered
            .iter()
            .map(|host| {
                let jumps = host.jump_hosts.iter().map(|jump| &offered[*jump]);
                jumps.map(|jump| jump.present.unwrap_or(jump.id)).collect()
            })
            .collect();
        // As in OpenSSH, this comes before what the config says about a Jump Host.
        for (index, way) in ways.iter().enumerate() {
            if taken[index] {
                self.link_jump_hosts(index, way);
            }
            if self.notes[index].is_none() {
                self.notes[index] = self.other_way_in_vault(index, &ways);
            }
        }
        for (index, way) in ways.iter().enumerate() {
            let Some(last) = way.last() else {
                continue;
            };
            let id = offered[index].id;
            match self.links.get(&id) {
                Some(jump_host) if jump_host == last => {}
                Some(jump_host) => {
                    self.notes[index] = Some(self.other_way(Some(*jump_host), Some(*last)));
                }
                None if self.loops[index] => {}
                None if self.leads_over(*last, id) => self.loops[index] = true,
                None => {
                    self.links.insert(id, *last);
                }
            }
        }
    }

    /// Links the Jump Hosts of an offered Host with each other.
    fn link_jump_hosts(&mut self, index: usize, way: &[HostId]) {
        let mut added = Vec::new();
        for pair in way.windows(2) {
            let (before, host) = (pair[0], pair[1]);
            let known = match self.stored.get(&host) {
                Some(stored) => Some(stored.jump_host),
                None => self.links.get(&host).copied().map(Some),
            };
            match known {
                Some(jump_host) if jump_host == Some(before) => {}
                Some(jump_host) => {
                    let note = self.other_way(jump_host, Some(before));
                    self.notes[index].get_or_insert(note);
                }
                None if self.leads_over(before, host) => {
                    self.loops[index] = true;
                    self.notes[index] = None;
                    for host in added {
                        self.links.remove(&host);
                    }
                    return;
                }
                None => {
                    self.links.insert(host, before);
                    added.push(host);
                }
            }
        }
    }

    /// The first Jump Host has a way of its own. If it is in the Vault, that may be
    /// another one than in the config, and nothing else tells the user.
    fn other_way_in_vault(&self, index: usize, ways: &[Vec<HostId>]) -> Option<String> {
        let mut seen = HashSet::new();
        let mut index = index;
        while let Some(first) = self.offered[index].jump_hosts.first()
            && seen.insert(*first)
        {
            let first_id = ways[index][0];
            let mut before = ways[*first].first().copied();
            for host in ways[*first].iter().skip(1).chain([&first_id]) {
                if let Some(stored) = self.stored.get(host)
                    && stored.jump_host != before
                {
                    return Some(self.other_way(stored.jump_host, before));
                }
                before = Some(*host);
            }
            // Otherwise its own row tells.
            if !self.stored.contains_key(&first_id) {
                return None;
            }
            index = *first;
        }
        None
    }

    fn other_way(&self, jump_host: Option<HostId>, wanted: Option<HostId>) -> String {
        let name = |id: Option<HostId>| id.map(|id| self.name(id));
        match (name(jump_host), name(wanted)) {
            (Some(jump_host), Some(wanted)) => {
                format!("Reached through {jump_host} instead of {wanted}")
            }
            (Some(jump_host), None) => format!("Reached through {jump_host} as well"),
            (None, wanted) => format!("Reached without {}", wanted.unwrap_or_default()),
        }
    }

    fn name(&self, id: HostId) -> String {
        match self.positions.get(&id) {
            Some(position) => self.offered[*position].name.to_owned(),
            None => jump_host_name(self.contents, id),
        }
    }

    /// The Jump Hosts on the way to a Host, beginning at the Host. A loop in the Vault
    /// ends it.
    fn follow(&self, id: HostId) -> Vec<HostId> {
        let mut way = Vec::new();
        let mut next = Some(id);
        while let Some(id) = next {
            next = match self.stored.get(&id) {
                Some(host) => host.jump_host,
                None => self.links.get(&id).copied(),
            };
            next = next.filter(|next| !way.contains(next));
            way.extend(next);
        }
        way
    }

    fn leads_over(&self, id: HostId, other: HostId) -> bool {
        id == other || self.follow(id).contains(&other)
    }

    /// Only Hosts that the user has chosen need others.
    fn needed_by(&self) -> Vec<Option<String>> {
        let mut needed_by = vec![None; self.offered.len()];
        for host in self.offered.iter().filter(|host| host.is_chosen) {
            for jump_host in self.follow(host.id) {
                if let Some(position) = self.positions.get(&jump_host) {
                    needed_by[*position].get_or_insert_with(|| host.name.to_owned());
                }
            }
        }
        needed_by
    }

    fn finish(self, needed_by: Vec<Option<String>>) -> Vec<Way> {
        let ways = self.offered.iter().zip(needed_by).enumerate();
        let ways = ways.map(|(index, (host, needed_by))| {
            let way = self.follow(host.id);
            let names: Vec<_> = way.iter().rev().map(|id| self.name(*id)).collect();
            let is_lost = self.loops[index] && way.is_empty();
            let circle = is_lost.then(|| "ProxyJump leads in a circle and is left out".to_owned());
            Way {
                jump_host: way.first().copied(),
                through: (!names.is_empty()).then(|| names.join(ARROW)),
                note: circle.or(self.notes[index].clone()),
                is_lost,
                needed_by,
            }
        });
        ways.collect()
    }
}
