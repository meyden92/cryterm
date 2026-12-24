//! Puts the icon into the program for Windows. For the other systems this does
//! nothing.

fn main() {
    println!("cargo::rerun-if-changed=icons/cryterm.rc");
    println!("cargo::rerun-if-changed=icons/CryTerm.ico");
    embed_resource::compile_for("icons/cryterm.rc", ["cryterm"], embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
