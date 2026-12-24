//! The programs that open files, and the section of the settings about them.

mod support;

use std::path::{Path, PathBuf};

use cryterm_app::{program_for, remember_program};
use gpui_kit::{Role, TestAppContext, test::TestWindowExt};
use support::session::{Window, data_dir_with_vault};

const DEFAULT: &str = "CryTerm opens files with the default program of this computer.";

async fn remember(window: &mut Window<'_>, name: &str, program: &str) {
    let vault = window.vault(|_, cx| cx.entity());
    let saved = window.update(|_, cx| remember_program(&vault, name, program.into(), cx));
    saved.await.unwrap();
    window.settle();
}

fn program(window: &mut Window, name: &str) -> Option<PathBuf> {
    window.vault(|vault, _| {
        let settings = &vault.contents().unwrap().settings;
        program_for(settings, name).map(Path::to_owned)
    })
}

/// The type and the program of every row in the settings.
fn rows(window: &mut Window) -> Vec<String> {
    let labels = window.elements(Role::Label).into_iter();
    let labels = labels.filter(|label| label.path().contains(&"programs".into()));
    labels
        .map(|label| label.label().unwrap().to_owned())
        .collect()
}

fn remove(window: &mut Window, file_type: &'static str) {
    window.draw();
    window.update(|window, cx| window.within(file_type).click("remove-program", cx));
    window.settle();
}

#[gpui_kit::test]
async fn keeps_the_program_of_a_file_type_until_it_is_removed(cx: &mut TestAppContext) {
    let dir = data_dir_with_vault();
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.resize(1280., 2400.);
    window.click_area("Settings");
    assert_eq!(window.label("no-programs").as_deref(), Some(DEFAULT));

    remember(&mut window, "nginx.CONF", "/invented/first").await;
    remember(&mut window, "x.conf", "/invented/editor").await;
    remember(&mut window, "Dockerfile", "/invented/other").await;
    let editor = Some(PathBuf::from("/invented/editor"));
    assert_eq!(program(&mut window, "other.conf"), editor);
    assert_eq!(program(&mut window, "dockerfile"), None);
    window.close();

    cx.update(|cx| cx.clear_key_bindings());
    let mut window = Window::start(dir.path(), cx).await;
    window.unlock();
    window.resize(1280., 2400.);
    window.click_area("Settings");
    let both = ["Dockerfile", "/invented/other", "conf", "/invented/editor"];
    assert_eq!(rows(&mut window), both);
    remove(&mut window, "Dockerfile");
    assert_eq!(rows(&mut window), ["conf", "/invented/editor"]);
    assert_eq!(program(&mut window, "Dockerfile"), None);

    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        let set_mode = |mode| {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o500);
        remove(&mut window, "conf");
        set_mode(0o700);
        assert_eq!(rows(&mut window), ["conf", "/invented/editor"]);
        assert!(window.is_there("unsaved-notice"));
    }
    remove(&mut window, "conf");
    assert_eq!(window.label("no-programs").as_deref(), Some(DEFAULT));
}
