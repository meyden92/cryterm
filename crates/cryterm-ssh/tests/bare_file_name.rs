//! On its own, because the working folder belongs to the whole process.

use std::{env, fs, path::Path};

use cryterm_ssh::read_ssh_config;
use tempfile::tempdir;

#[test]
fn finds_includes_beside_a_config_without_a_folder_in_its_path() {
    let folder = tempdir().unwrap();
    fs::write(folder.path().join("config"), "Include *.conf\n").unwrap();
    fs::write(folder.path().join("a.conf"), "Host atlas\n").unwrap();
    env::set_current_dir(folder.path()).unwrap();
    let config = read_ssh_config(Path::new("config")).unwrap_or_else(|error| panic!("{error}"));
    // Windows cannot delete the folder otherwise.
    env::set_current_dir(env::temp_dir()).unwrap();
    assert!(config.problems.is_empty());
    let aliases: Vec<_> = config.hosts.iter().map(|host| &*host.alias).collect();
    assert_eq!(aliases, ["atlas"]);
}
