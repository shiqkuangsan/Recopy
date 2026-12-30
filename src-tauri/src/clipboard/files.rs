//! Files on the clipboard: which to keep, which to copy because their source is about to
//! disappear, and where to find them again.

use super::file_kind::{FileKind, classify, classify_name};
use crate::db::queries::FileLocation;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

/// Directory below app data that holds copies of temporary files.
pub const SNAPSHOT_ROOT: &str = "files";

/// Error of any command that needs a file nobody has anymore; the panel explains it.
pub const SOURCE_MISSING: &str = "source_missing";

/// Paths on the clipboard, or an empty list. Reads the pasteboard directly: the plugin's
/// `read_files` walks every copied folder to add up a size nobody uses.
pub fn read_clipboard_paths() -> Vec<String> {
    use clipboard_rs::{Clipboard, ClipboardContext, ContentFormat};
    let Ok(context) = ClipboardContext::new() else {
        return Vec::new();
    };
    if !context.has(ContentFormat::Files) {
        return Vec::new();
    }
    let paths = context.get_files().unwrap_or_default();
    paths
        .into_iter()
        .map(|path| match path.strip_prefix("file://") {
            Some(stripped) => stripped.to_string(),
            None => path,
        })
        .collect()
}

fn has_components(path: &Path, wanted: &[&str]) -> bool {
    let parts: Vec<_> = path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    parts.windows(wanted.len()).any(|window| {
        window
            .iter()
            .zip(wanted)
            .all(|(part, want)| part.eq_ignore_ascii_case(want))
    })
}

/// Places whose content is cleaned up behind the user's back: caches, temp directories
/// and Universal Clipboard. Synced input methods and phones hand files over through these.
pub fn is_temporary(path: &Path) -> bool {
    path.starts_with("/tmp")
        || path.starts_with("/private/tmp")
        || path.starts_with("/var/folders")
        || path.starts_with("/private/var/folders")
        || has_components(path, &["Library", "Caches"])
        || has_components(path, &["shared-pasteboard", "items"])
        || has_components(path, &["AppData", "Local", "Temp"])
        || (has_components(path, &["AppData"])
            && (has_components(path, &["Cache"]) || has_components(path, &["INetCache"])))
}

/// An empty file inside another app's private data is a promise that app has not kept
/// (yet), not something the user copied. Empty files elsewhere are real.
fn is_placeholder(path: &Path, size: u64) -> bool {
    let synced = has_components(path, &["Library", "Mobile Documents"])
        || has_components(path, &["Library", "CloudStorage"]);
    size == 0
        && !synced
        && (is_temporary(path)
            || has_components(path, &["Library"])
            || has_components(path, &["AppData"]))
}

/// Only then is a file lost. Missing permissions or a server that is down say nothing
/// about the file itself.
fn is_gone(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// What to store for a file copy.
#[derive(Debug)]
pub enum FileCapture {
    /// A lone temporary picture: kept as an image, like a screenshot.
    Image(Vec<u8>),
    Files(CapturedFiles),
}

#[derive(Debug, Clone)]
pub struct CapturedFiles {
    pub paths: Vec<String>,
    pub kind: FileKind,
    /// Total bytes of the regular files; folders are not walked.
    /// None if the files did not answer.
    pub size: Option<u64>,
    pub snapshot_dir: Option<PathBuf>,
    /// Dedup key: the paths, or the content for files that were copied.
    pub identity: Vec<u8>,
}

impl CapturedFiles {
    /// Plain references, for files on a volume that does not answer: nothing is known about
    /// them but their names.
    pub fn unchecked(paths: Vec<String>) -> Self {
        Self {
            kind: match paths.as_slice() {
                [path] => classify_name(&base_name(path)),
                _ => FileKind::Multiple,
            },
            identity: paths.join("\0").into_bytes(),
            paths,
            size: None,
            snapshot_dir: None,
        }
    }

    pub fn file_name(&self) -> String {
        base_name(&self.paths[0])
    }

    /// Only stored for several files; one path already has its own column.
    pub fn paths_json(&self) -> Option<String> {
        (self.paths.len() > 1).then(|| serde_json::to_string(&self.paths).unwrap_or_default())
    }
}

pub fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

/// Decide what to keep of the copied files. `max_bytes` limits what Recopy stores itself;
/// a plain reference costs nothing, so it has no size limit. Run on a blocking worker.
pub fn capture(paths: Vec<String>, app_data: &Path, max_bytes: u64) -> Option<FileCapture> {
    // Our own copies go away with their item, so a second item needs its own.
    let is_temporary = |path: &str| {
        let path = Path::new(path);
        is_temporary(path) || path.starts_with(app_data)
    };
    // The size is None for anything but a readable regular file.
    let mut files: Vec<(String, Option<u64>)> = Vec::new();
    for path in paths {
        let size = match std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path)) {
            Ok(meta) => meta.is_file().then_some(meta.len()),
            Err(error) if is_gone(&error) => {
                log::info!("Skipping a copied file that no longer exists");
                continue;
            }
            Err(error) => {
                log::info!("Keeping a copied file that cannot be read now: {}", error);
                None
            }
        };
        if size.is_some_and(|size| is_placeholder(Path::new(&path), size)) {
            log::info!("Skipping an empty placeholder file");
            continue;
        }
        files.push((path, size));
    }

    if let [(path, Some(size))] = files.as_slice()
        && *size <= max_bytes
        && is_temporary(path)
        && let Some(bytes) = read_picture(Path::new(path), max_bytes)
    {
        return Some(FileCapture::Image(bytes));
    }

    let kind = match files.as_slice() {
        [] => return None,
        [(path, _)] => classify(Path::new(path)),
        _ => FileKind::Multiple,
    };
    let size = files.iter().filter_map(|(_, size)| *size).sum();
    let temporary: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, (path, size))| size.is_some() && is_temporary(path))
        .map(|(index, _)| index)
        .collect();
    let snapshot_bytes: u64 = temporary.iter().filter_map(|&index| files[index].1).sum();
    let paths: Vec<String> = files.into_iter().map(|(path, _)| path).collect();

    let mut captured = CapturedFiles {
        identity: paths.join("\0").into_bytes(),
        paths,
        kind,
        size: Some(size),
        snapshot_dir: None,
    };
    if !temporary.is_empty() && snapshot_bytes <= max_bytes {
        match snapshot(app_data, &captured.paths, &temporary, max_bytes) {
            Ok((dir, identity)) => {
                captured.snapshot_dir = Some(dir);
                captured.identity = identity;
            }
            Err(error) => log::warn!("Failed to keep temporary files: {}", error),
        }
    }
    Some(FileCapture::Files(captured))
}

/// The bytes of a still picture that can be stored and pasted as an image. Animations and
/// formats we cannot decode stay files, which keeps them intact.
fn read_picture(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use image::ImageFormat::{Bmp, Jpeg, Png, Tiff, WebP};
    let bytes = super::resources::read_thumbnail_file(path, max_bytes).ok()?;
    let format = image::guess_format(&bytes).ok()?;
    if !matches!(format, Bmp | Jpeg | Png | Tiff | WebP) || is_animated(&bytes, format) {
        return None;
    }
    // A readable header is enough here; oversized pictures are still worth keeping.
    super::oriented_dimensions(std::io::Cursor::new(&bytes)).map(|_| bytes)
}

fn is_animated(bytes: &[u8], format: image::ImageFormat) -> bool {
    use image::codecs::{png::PngDecoder, webp::WebPDecoder};
    let reader = std::io::Cursor::new(bytes);
    match format {
        image::ImageFormat::Png => {
            PngDecoder::new(reader).is_ok_and(|png| png.is_apng().unwrap_or(false))
        }
        image::ImageFormat::WebP => WebPDecoder::new(reader).is_ok_and(|webp| webp.has_animation()),
        _ => false,
    }
}

/// Copy the listed files into a directory of their own, one numbered folder per file so
/// that equal names cannot collide. Returns it with an identity made from the content.
fn snapshot(
    app_data: &Path,
    paths: &[String],
    temporary: &[usize],
    max_bytes: u64,
) -> Result<(PathBuf, Vec<u8>), String> {
    let dir = app_data
        .join(SNAPSHOT_ROOT)
        .join(chrono::Utc::now().format("%Y-%m").to_string())
        .join(uuid::Uuid::new_v4().to_string());
    let copy = || -> std::io::Result<Vec<u8>> {
        let mut identity = b"snapshot".to_vec();
        let mut budget = max_bytes;
        for (index, path) in paths.iter().enumerate() {
            identity.push(0);
            if !temporary.contains(&index) {
                identity.extend_from_slice(path.as_bytes());
                continue;
            }
            let folder = dir.join(index.to_string());
            std::fs::create_dir_all(&folder)?;
            let name = base_name(path);
            let digest = copy_bounded(Path::new(path), &folder.join(&name), &mut budget)?;
            identity.extend_from_slice(name.as_bytes());
            identity.push(0);
            identity.extend_from_slice(&digest);
        }
        Ok(identity)
    };
    copy()
        .map(|identity| (dir.clone(), identity))
        .map_err(|error| {
            let _ = std::fs::remove_dir_all(&dir);
            error.to_string()
        })
}

/// Let the system copy the file: that keeps the executable bit and the mark of a download
/// from the internet, which a copy of the bytes alone would lose. Returns its SHA-256.
fn copy_bounded(from: &Path, to: &Path, budget: &mut u64) -> std::io::Result<Vec<u8>> {
    // The file may have grown since it was measured; do not write all of it to find out.
    let grown = || std::io::Error::other("file grew beyond the size limit");
    if std::fs::metadata(from)?.len() > *budget {
        return Err(grown());
    }
    std::fs::copy(from, to)?;
    #[cfg(target_os = "macos")]
    unlock(to)?;
    let mut copy = std::fs::File::open(to)?;
    *budget = budget
        .checked_sub(copy.metadata()?.len())
        .ok_or_else(grown)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match copy.read(&mut buffer)? {
            0 => return Ok(hasher.finalize().to_vec()),
            read => hasher.update(&buffer[..read]),
        }
    }
}

/// A file locked in Finder yields a locked copy, which nobody could delete again.
#[cfg(target_os = "macos")]
fn unlock(path: &Path) -> std::io::Result<()> {
    use std::os::macos::fs::MetadataExt;
    use std::os::unix::ffi::OsStrExt;
    let flags = std::fs::metadata(path)?.st_flags();
    // Only these: clearing UF_COMPRESSED would empty the file.
    let unlocked = flags & !(libc::UF_IMMUTABLE | libc::UF_APPEND);
    if unlocked == flags {
        return Ok(());
    }
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    match unsafe { libc::chflags(path.as_ptr(), unlocked) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Whether every file of a fresh snapshot is found unchanged in a kept one.
pub fn same_snapshot(fresh: &Path, kept: &Path) -> std::io::Result<bool> {
    for folder in std::fs::read_dir(fresh)? {
        let folder = folder?;
        for file in std::fs::read_dir(folder.path())? {
            let file = file?;
            let twin = kept.join(folder.file_name()).join(file.file_name());
            if !same_content(&file.path(), &twin)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whether two files hold the same bytes.
pub fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::{BufRead, BufReader};
    // A pipe that took the place of a file would block the open.
    if !a.metadata()?.is_file() || !b.metadata()?.is_file() {
        return Ok(false);
    }
    let (a, b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(a), BufReader::new(b));
    loop {
        let (left, right) = (a.fill_buf()?, b.fill_buf()?);
        let count = left.len().min(right.len());
        if count == 0 || left[..count] != right[..count] {
            return Ok(left.is_empty() && right.is_empty());
        }
        a.consume(count);
        b.consume(count);
    }
}

/// One file of an item and where it can be read now.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedFile {
    pub original: String,
    /// Our copy if there is one (it cannot change or vanish), else the source, else None.
    pub available: Option<PathBuf>,
}

/// Look for every file of an item. Touches the disk: run it on a blocking worker, since a
/// disconnected network volume can take long to answer.
pub fn resolve(location: &FileLocation) -> Vec<ResolvedFile> {
    let paths: Vec<String> = location
        .file_paths
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_else(|| location.file_path.iter().cloned().collect());
    paths
        .into_iter()
        .enumerate()
        .map(|(index, original)| {
            let copy = location.snapshot_dir.as_deref().map(|dir| {
                Path::new(dir)
                    .join(index.to_string())
                    .join(base_name(&original))
            });
            let available = copy
                .into_iter()
                .chain([PathBuf::from(&original)])
                .find(|path| !matches!(path.symlink_metadata(), Err(error) if is_gone(&error)));
            ResolvedFile {
                original,
                available,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dirs {
        root: PathBuf,
    }
    impl Dirs {
        /// The system temp directory counts as temporary itself, so tests for ordinary
        /// files need a home of their own.
        fn new() -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("recopy-files-{}", uuid::Uuid::new_v4()));
            for dir in ["Library/Caches/ime", "Library/Private", "Documents", "data"] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            Self { root }
        }
        fn file(&self, name: &str, bytes: &[u8]) -> String {
            let path = self.root.join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_str().unwrap().to_string()
        }
        fn capture(&self, paths: &[&String], max: u64) -> Option<FileCapture> {
            capture(
                paths.iter().map(|path| path.to_string()).collect(),
                &self.root.join("data"),
                max,
            )
        }
        fn files(&self, paths: &[&String], max: u64) -> CapturedFiles {
            match self.capture(paths, max) {
                Some(FileCapture::Files(files)) => files,
                other => panic!("expected files, got {other:?}"),
            }
        }
    }
    impl Drop for Dirs {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }

    fn location(files: &CapturedFiles) -> FileLocation {
        FileLocation {
            content_type: "file".into(),
            file_path: Some(files.paths[0].clone()),
            file_paths: files.paths_json(),
            snapshot_dir: files
                .snapshot_dir
                .as_ref()
                .map(|dir| dir.to_str().unwrap().to_string()),
            ..Default::default()
        }
    }

    fn png(width: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(width, 4)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn temporary_places_are_told_from_the_users_own() {
        for path in [
            "/Users/me/Library/Caches/WeType/dsclp/mac_1.png",
            "/Users/me/Library/Group Containers/group.com.apple.coreservices.useractivityd/shared-pasteboard/items/A/x.jpeg",
            "/private/var/folders/ab/cd/T/shot.png",
            "/tmp/out.txt",
        ] {
            assert!(is_temporary(Path::new(path)), "{path}");
        }
        for path in [
            "/Users/me/Documents/report.pdf",
            "/Users/me/Projects/Caches/a.png",
            "/Users/me/Library/Containers/com.tencent.xinWeChat/Data/a.png",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.png",
            "/tmpfiles/a.txt",
        ] {
            assert!(!is_temporary(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn a_temporary_picture_becomes_an_image_and_a_kept_one_stays_a_file() {
        let dirs = Dirs::new();
        let bytes = png(8);
        let cached = dirs.file("Library/Caches/ime/a.png", &bytes);
        assert!(matches!(
            dirs.capture(&[&cached], 1 << 20),
            Some(FileCapture::Image(kept)) if kept == bytes
        ));
        let own = dirs.file("Documents/a.png", &bytes);
        let files = dirs.files(&[&own], 1 << 20);
        assert_eq!((files.kind, files.snapshot_dir), (FileKind::Image, None));
        assert_eq!(files.identity, own.as_bytes());
    }

    #[test]
    fn an_animation_stays_a_file_however_late_it_is_announced() {
        let dirs = Dirs::new();
        let chunk = |kind: &[u8], data: &[u8]| {
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(data);
            let len = (data.len() as u32).to_be_bytes();
            [&len, kind, data, &crc.sum().to_be_bytes()].concat()
        };
        let still = png(8);
        let (header, rest) = still.split_at(33);
        let comment = chunk(b"tEXt", &[&b"Comment\0"[..], &[b'x'; 5000]].concat());
        let animation = chunk(b"acTL", &[0, 0, 0, 1, 0, 0, 0, 0]);
        let animated = [header, &comment, &animation, rest].concat();
        let path = dirs.file("Library/Caches/ime/a.png", &animated);
        assert!(dirs.files(&[&path], 1 << 20).snapshot_dir.is_some());
        let path = dirs.file(
            "Library/Caches/ime/b.png",
            &[header, &comment, rest].concat(),
        );
        let capture = dirs.capture(&[&path], 1 << 20);
        assert!(matches!(capture, Some(FileCapture::Image(_))));
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_is_never_opened_for_a_comparison() {
        let dirs = Dirs::new();
        let file = dirs.file("Documents/a.txt", b"x");
        let pipe = dirs.root.join("Documents/pipe");
        let status = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(status.unwrap().success());
        assert!(!same_content(Path::new(&file), &pipe).unwrap());
    }

    #[test]
    fn temporary_files_survive_their_source() {
        let dirs = Dirs::new();
        let cached = dirs.file("Library/Caches/ime/note.txt", b"first");
        let own = dirs.file("Documents/note.txt", b"mine");
        let files = dirs.files(&[&cached, &own], 1 << 20);
        assert_eq!((files.kind, files.size), (FileKind::Multiple, Some(9)));

        std::fs::remove_file(&cached).unwrap();
        let resolved = resolve(&location(&files));
        let copy = resolved[0].available.clone().unwrap();
        assert!(copy.starts_with(files.snapshot_dir.as_ref().unwrap()));
        assert_eq!(copy.file_name().unwrap(), "note.txt");
        assert_eq!(std::fs::read(copy).unwrap(), b"first");
        assert_eq!(resolved[1].available.as_deref(), Some(Path::new(&own)));
    }

    #[test]
    fn a_copy_of_our_copy_gets_its_own() {
        let dirs = Dirs::new();
        let cached = dirs.file("Library/Caches/ime/note.txt", b"first");
        let first = dirs.files(&[&cached], 1 << 20);
        std::fs::remove_file(&cached).unwrap();
        let copy = resolve(&location(&first))[0].available.clone().unwrap();
        let second = dirs.files(&[&copy.to_string_lossy().to_string()], 1 << 20);
        assert!(second.snapshot_dir.is_some() && second.snapshot_dir != first.snapshot_dir);
        assert_eq!(second.identity, first.identity);
        let (first, second) = (first.snapshot_dir.unwrap(), second.snapshot_dir.unwrap());
        assert!(same_snapshot(&second, &first).unwrap());
        std::fs::write(&copy, b"edited").unwrap();
        assert!(!same_snapshot(&second, &first).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn copies_stay_executable_and_keep_the_download_mark() {
        use std::os::unix::fs::PermissionsExt;
        let dirs = Dirs::new();
        let cached = dirs.file("Library/Caches/ime/run.command", b"#!/bin/sh\n");
        std::fs::set_permissions(&cached, std::fs::Permissions::from_mode(0o755)).unwrap();
        #[cfg(target_os = "macos")]
        let xattr = |args: &[&str], path: &Path| {
            let output = std::process::Command::new("/usr/bin/xattr")
                .args(args)
                .arg(path)
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        #[cfg(target_os = "macos")]
        xattr(
            &["-w", "com.apple.quarantine", "0081;0;Safari;"],
            Path::new(&cached),
        );
        let files = dirs.files(&[&cached], 1 << 20);
        let copy = resolve(&location(&files))[0].available.clone().unwrap();
        assert_ne!(copy, Path::new(&cached));
        assert_eq!(copy.metadata().unwrap().permissions().mode() & 0o777, 0o755);
        #[cfg(target_os = "macos")]
        assert!(xattr(&["-p", "com.apple.quarantine"], &copy).contains("Safari"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_of_a_locked_file_can_be_removed() {
        let dirs = Dirs::new();
        let cached = dirs.file("Library/Caches/ime/locked.txt", b"x");
        let lock = |flag| {
            let status = std::process::Command::new("/usr/bin/chflags")
                .args([flag, cached.as_str()])
                .status();
            assert!(status.unwrap().success());
        };
        lock("uchg");
        let files = dirs.files(&[&cached], 1 << 20);
        lock("nouchg");
        std::fs::remove_dir_all(files.snapshot_dir.unwrap()).unwrap();
    }

    /// Clearing every flag of a file the system stores compressed would empty it.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_of_a_compressed_locked_file_keeps_its_content() {
        use std::os::macos::fs::MetadataExt;
        let dirs = Dirs::new();
        let text = "the same line again\n".repeat(2000);
        let cached = dirs.file("Library/Caches/ime/packed.txt", b"");
        let run = |command: &str, args: &[&str]| {
            let status = std::process::Command::new(command).args(args).status();
            assert!(status.unwrap().success());
        };
        // The way the system stores it: no data, the zlib stream in an attribute, a flag.
        let mut packed = b"fpmc\x03\0\0\0".to_vec();
        packed.extend((text.len() as u64).to_le_bytes());
        let mut encoder = flate2::write::ZlibEncoder::new(packed, flate2::Compression::best());
        std::io::Write::write_all(&mut encoder, text.as_bytes()).unwrap();
        let packed = encoder.finish().unwrap();
        let hex: String = packed.iter().map(|byte| format!("{byte:02x}")).collect();
        run(
            "/usr/bin/xattr",
            &["-wx", "com.apple.decmpfs", &hex, &cached],
        );
        let path = std::ffi::CString::new(cached.as_str()).unwrap();
        assert_eq!(
            unsafe { libc::chflags(path.as_ptr(), libc::UF_COMPRESSED) },
            0
        );
        let flags = std::fs::metadata(&cached).unwrap().st_flags();
        assert_ne!(flags & libc::UF_COMPRESSED, 0);
        assert!(std::fs::read(&cached).unwrap() == text.as_bytes());
        run("/usr/bin/chflags", &["uchg", &cached]);
        let files = dirs.files(&[&cached], 1 << 20);
        run("/usr/bin/chflags", &["nouchg", &cached]);
        let copy = resolve(&location(&files))[0].available.clone().unwrap();
        assert_ne!(copy, Path::new(&cached));
        assert!(std::fs::read(copy).unwrap() == text.as_bytes());
        std::fs::remove_dir_all(files.snapshot_dir.unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_we_may_not_read_is_not_a_lost_one() {
        use std::os::unix::fs::PermissionsExt;
        let dirs = Dirs::new();
        let path = dirs.file("Documents/a.txt", b"x");
        let folder = Path::new(&path).parent().unwrap().to_path_buf();
        let mode = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode));
        mode(0o000).unwrap();
        // Root reads everything; then there is nothing to check here.
        if std::fs::metadata(&path).is_err() {
            let files = dirs.files(&[&path], 1 << 20);
            assert_eq!((files.size, files.paths.len()), (Some(0), 1));
            assert!(resolve(&location(&files))[0].available.is_some());
        }
        mode(0o755).unwrap();
    }

    #[test]
    fn snapshots_are_identified_by_content_not_by_path() {
        let dirs = Dirs::new();
        let path = dirs.file("Library/Caches/ime/out.txt", b"one");
        let first = dirs.files(&[&path], 1 << 20).identity;
        assert_eq!(dirs.files(&[&path], 1 << 20).identity, first);
        dirs.file("Library/Caches/ime/out.txt", b"two");
        assert_ne!(dirs.files(&[&path], 1 << 20).identity, first);
    }

    #[test]
    fn the_size_limit_only_applies_to_what_is_copied() {
        let dirs = Dirs::new();
        let cached = dirs.file("Library/Caches/ime/big.bin", &[1; 100]);
        let own = dirs.file("Documents/big.bin", &[1; 100]);
        for path in [&cached, &own] {
            let files = dirs.files(&[path], 10);
            assert_eq!((files.size, files.snapshot_dir), (Some(100), None));
        }
        assert!(!dirs.root.join("data/files").exists());
    }

    #[test]
    fn a_file_that_outgrew_the_limit_is_not_written_out() {
        let dirs = Dirs::new();
        let from = dirs.file("Library/Caches/ime/big.bin", &[1; 100]);
        let to = dirs.root.join("data/copy.bin");
        let mut budget = 99;
        assert!(copy_bounded(Path::new(&from), &to, &mut budget).is_err());
        assert!(!to.exists());
        budget = 100;
        copy_bounded(Path::new(&from), &to, &mut budget).unwrap();
        assert_eq!((budget, to.exists()), (0, true));
    }

    #[test]
    fn placeholders_are_dropped_but_empty_files_of_the_user_are_kept() {
        let dirs = Dirs::new();
        let promise = dirs.file("Library/Private/.uuremote_1", b"");
        assert!(dirs.capture(&[&promise], 1 << 20).is_none());
        let empty = dirs.file("Documents/.gitkeep", b"");
        assert_eq!(dirs.files(&[&promise, &empty], 1 << 20).paths, [empty]);
        assert!(dirs.capture(&[&"/nowhere/a.txt".to_string()], 1).is_none());
    }

    #[test]
    fn folders_are_kept_without_being_walked() {
        let dirs = Dirs::new();
        let folder = dirs.root.join("Documents").to_str().unwrap().to_string();
        let files = dirs.files(&[&folder], 1);
        assert_eq!((files.kind, files.size), (FileKind::Folder, Some(0)));
        assert_eq!(files.paths_json(), None);
    }

    #[test]
    fn missing_files_resolve_to_nothing() {
        let gone = FileLocation {
            file_path: Some("/nowhere/a.txt".into()),
            ..Default::default()
        };
        assert_eq!(resolve(&gone)[0].available, None);
    }
}
