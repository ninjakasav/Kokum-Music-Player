//! The desktop's own dialogs for files.

use std::path::PathBuf;

use slint::Window;

/// Files of one kind, such as `("JSON", &["json"])`.
type Kind<'a> = (&'a str, &'a [&'a str]);

fn dialog(window: &Window, title: &str, (name, extensions): Kind) -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(name, extensions)
        .set_parent(&window.window_handle())
}

/// Lets the user choose a file that is there.
pub fn choose_file(
    window: &Window,
    title: &str,
    kind: Kind,
) -> impl Future<Output = Option<PathBuf>> + use<> {
    let chosen = dialog(window, title, kind).pick_file();
    async { chosen.await.map(|file| file.path().to_owned()) }
}

/// Lets the user choose where to save something, at first as `name`.
pub fn new_file(
    window: &Window,
    title: &str,
    name: &str,
    kind: Kind,
) -> impl Future<Output = Option<PathBuf>> + use<> {
    let chosen = dialog(window, title, kind).set_file_name(name).save_file();
    async { chosen.await.map(|file| file.path().to_owned()) }
}
