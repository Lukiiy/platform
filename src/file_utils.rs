use std::{path::Path, fs, io, os, process, io::ErrorKind};
use anyhow::{Result, bail};

use crate::ui;

/// Opens a folder in the system's file explorer.
/// path: The path of the folder to open.
pub fn open_folder(path: &str) {
    #[cfg(target_os = "windows")]
    let cmd = "explorer";

    #[cfg(target_os = "macos")]
    let cmd = "open";

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let cmd = "xdg-open";

    if process::Command::new(cmd).arg(path).spawn().is_err() {
        ui::warn(&format!("Could not open: {path}"));
    }
}

/// Copies the contents of a folder/file to a dest.
///
/// target: Path to target;
/// dest: Path to end folder.
///
/// Returns an error if the copy fails.
pub fn copy(source: &Path, dest: &Path) -> Result<()> {
    let kind = fs::symlink_metadata(source)?;

    if kind.is_symlink() {
        bail!("Cannot copy symlink: {}", source.display());
    }

    if kind.is_dir() {
        fs::create_dir_all(dest)?;

        for entry in fs::read_dir(source)? {
            let entry = entry?;

            copy(&entry.path(), &dest.join(entry.file_name()))?;
        }
    } else if kind.is_file() {
        fs::copy(source, dest)?;
    }

    Ok(())
}

/// Moves a file or directory to a destination.
///
/// source: Path to target
/// dest`: Path to destination
pub fn move_path(source: &Path, dest: &Path) -> Result<()> {
    if fs::rename(source, dest).is_ok() {
        return Ok(());
    }

    copy(source, dest)?;
    remove_path(source)?;

    Ok(())
}

/// Moves a directory to a new location.
///
/// source: Path to the source;
/// dest: Path to the end folder.
pub fn move_dir(source: &Path, dest: &Path) -> Result<()> {
    if fs::rename(source, dest).is_ok() {
        return Ok(()); // same drive yayy
    }

    fs::create_dir_all(dest)?;
    copy(source, dest)?;
    fs::remove_dir_all(source)?;

    Ok(())
}

/// Creates a symlink from one folder to another!
///
/// source: Path to the source;
/// dest: Path to the end folder.
#[cfg(unix)]
pub fn create_symlink(source: &Path, dest: &Path) -> io::Result<()> {
    os::unix::fs::symlink(source, dest)
}

/// Creates a symlink from one folder to another!
///
/// source: Path to the source;
/// dest: Path to the end folder.
#[cfg(windows)]
pub fn create_symlink(source: &Path, dest: &Path) -> io::Result<()> {
    if source.is_dir() {
        os::windows::fs::symlink_dir(source, dest)
    } else {
        os::windows::fs::symlink_file(source, dest)
    }
}

/// Returns whether the given path is a managed symlink.
pub fn is_managed_symlink(path: &Path, group_source: &Path) -> bool {
    path.is_symlink() && fs::read_link(path).map(|t| t.starts_with(group_source)).unwrap_or(false)
}

/// Removes a file, directory, or symlink.
pub fn remove_path(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path)?,
        Ok(_) => fs::remove_file(path)?,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into())
    }

    Ok(())
}

/// nicely reformats a file/folder's size
pub fn format_size(size: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let size = size as f64;

    if size >= GB {
        format!("{:.2} GB", size / GB)
    } else if size >= MB {
        format!("{:.2} MB", size / MB)
    } else if size >= KB {
        format!("{:.2} KB", size / KB)
    } else {
        format!("{size:.0} B")
    }
}