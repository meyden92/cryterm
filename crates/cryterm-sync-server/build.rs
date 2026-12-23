fn main() {
    // `sqlx::migrate!` embeds the files, but Cargo does not notice new ones.
    println!("cargo::rerun-if-changed=migrations");
}
