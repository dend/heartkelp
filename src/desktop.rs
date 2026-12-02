//! Desktop integration: the native folder chooser, "show in file manager"
//! and "open with the default application". All of them block, so they run
//! off the UI thread.

use std::path::{Path, PathBuf};

/// Ask the user for a folder with the desktop's own file chooser.
/// Returns `None` if they cancel or no portal is available.
pub fn choose_folder(current: &Path) -> Option<PathBuf> {
    pollster::block_on(async {
        use ashpd::desktop::file_chooser::SelectedFiles;
        let request = SelectedFiles::open_file()
            .title("Save recordings to")
            .accept_label("Select")
            .directory(true)
            .modal(true);
        let request = match request.current_folder::<&Path>(Some(current)) {
            Ok(r) => r,
            Err(_) => SelectedFiles::open_file()
                .title("Save recordings to")
                .directory(true)
                .modal(true),
        };
        let files = request.send().await.ok()?.response().ok()?;
        files.uris().first()?.to_file_path().ok()
    })
}

/// Open the file manager with `file` selected, falling back to just
/// opening its folder.
pub fn reveal(file: &Path) {
    let file = file.to_owned();
    std::thread::spawn(move || {
        if show_items(&file).is_err()
            && let Some(dir) = file.parent()
        {
            let _ = std::process::Command::new("xdg-open").arg(dir).status();
        }
    });
}

/// Open `file` with whatever the desktop uses for its type.
pub fn open(file: &Path) {
    let file = file.to_owned();
    std::thread::spawn(move || {
        // Waited for, so the helper does not linger as a zombie.
        let _ = std::process::Command::new("xdg-open")
            .arg(&file)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

fn show_items(file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let uri = ashpd::url::Url::from_file_path(file).map_err(|_| "not an absolute path")?;
    let connection = zbus::blocking::Connection::session()?;
    connection.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowItems",
        &(vec![uri.as_str()], ""),
    )?;
    Ok(())
}
