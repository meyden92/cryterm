//! Puts entries that belong together below the same heading.

/// Without a distinction of case, and those without a Group last. The order within
/// a Group stays.
pub(crate) fn by_group<'a, E>(
    entries: impl Iterator<Item = &'a E>,
    group: impl Fn(&'a E) -> Option<&'a str>,
) -> Vec<(Option<&'a str>, Vec<&'a E>)> {
    let mut groups: Vec<(Option<&str>, Vec<&E>)> = Vec::new();
    for entry in entries {
        let group = group(entry);
        match groups.iter_mut().find(|(other, _)| *other == group) {
            Some((_, entries)) => entries.push(entry),
            None => groups.push((group, vec![entry])),
        }
    }
    groups.sort_by_cached_key(|(group, _)| (group.is_none(), group.map(str::to_lowercase)));
    groups
}
