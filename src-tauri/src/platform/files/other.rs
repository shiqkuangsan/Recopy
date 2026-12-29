use crate::clipboard::file_kind::FileKind;
use std::path::Path;
use std::process::Command;

pub fn system_kind(_extension: &str) -> Option<FileKind> {
    None
}

pub fn system_thumbnail(_path: &Path, _edge: u32, _icon: bool) -> Result<Vec<u8>, String> {
    Err("No system thumbnails on this platform".into())
}

pub fn open(path: &Path) -> Result<(), String> {
    Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn reveal(path: &Path) -> Result<(), String> {
    open(path.parent().unwrap_or(path))
}
