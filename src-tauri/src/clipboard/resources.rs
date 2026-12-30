use super::file_kind::FileKind;
use std::{io::Read, path::Path};
use tokio::sync::Semaphore;

/// Admission for decoding captured images. Move the permit into blocking work so
/// cancellation cannot release it early.
pub static THUMBNAIL_SLOTS: Semaphore = Semaphore::const_new(2);

/// Larger pictures go to the system, which streams them instead of loading the file.
const MAX_THUMBNAIL_INPUT: u64 = 50 * 1024 * 1024;

/// Picture for a file's card: our own decoder for the common formats, the operating
/// system for everything else (PDF, Office, video, HEIC, very large photos...).
/// Run on a blocking worker.
pub fn file_thumbnail(path: &Path, kind: FileKind) -> Result<Vec<u8>, String> {
    if !kind.has_thumbnail() {
        return Err("This kind of file has no thumbnail".into());
    }
    if kind == FileKind::Image
        && let Ok(thumbnail) = read_thumbnail_file(path, MAX_THUMBNAIL_INPUT)
            .and_then(|bytes| super::generate_thumbnail(&bytes))
    {
        return Ok(thumbnail);
    }
    system_picture(path, super::THUMBNAIL_EDGE, kind)
}

/// Let the operating system draw the file, no larger than `edge` on either side.
pub fn system_picture(path: &Path, edge: u32, kind: FileKind) -> Result<Vec<u8>, String> {
    if !path.exists() {
        return Err("File is not available".into());
    }
    // An application has no content to show, but its icon says exactly what it is.
    let png = crate::platform::files::system_thumbnail(path, edge, kind == FileKind::App)?;
    super::bound_png(png, edge)
}

/// Run only after admission, on a blocking worker. Limit actual reads as well as metadata.
pub fn read_thumbnail_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > max_bytes {
        return Err("File exceeds thumbnail input budget or is not a regular file".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Thumbnail input is not a regular file".into());
    }
    read_limited(file, max_bytes)
}

fn read_limited(reader: impl Read, max_bytes: u64) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > max_bytes {
        return Err("File grew beyond thumbnail input budget".into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn app_icons_are_no_larger_than_other_thumbnails() {
        let png = file_thumbnail(
            Path::new("/System/Library/CoreServices/Finder.app"),
            FileKind::App,
        );
        let icon = image::load_from_memory(&png.unwrap()).unwrap();
        assert!(icon.width().max(icon.height()) <= super::super::THUMBNAIL_EDGE);
    }

    #[test]
    fn actual_read_is_bounded_even_if_metadata_was_stale() {
        let mut source = std::io::Cursor::new(vec![0; 100]);
        assert!(read_limited(&mut source, 10).is_err());
        assert_eq!(source.position(), 11);
        assert_eq!(read_limited(&b"abc"[..], 3).unwrap(), b"abc");
    }
}
