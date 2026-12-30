//! What the preview window shows for a file. Built on every open, so an edited or deleted
//! file is never shown from memory.

use super::file_kind::{FileKind, classify, classify_name, is_pdf, is_special, type_token};
use super::files::{ResolvedFile, base_name, resolve};
use crate::db::queries::FileLocation;
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_TEXT_BYTES: u64 = 256 * 1024;
const MAX_TEXT_LINES: usize = 2000;
const MAX_ENTRIES: usize = 300;
/// A folder can hold millions of files; past this many the rest go uncounted.
const MAX_FOLDER_SCAN: usize = 10_000;
/// Tarballs have no index: listing one means reading through it, up to this much.
const MAX_TAR_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewMode {
    Image,
    Video,
    Audio,
    Pdf,
    /// A picture of the first page (or an app icon) drawn by the operating system.
    Page,
    Text,
    Markdown,
    Table,
    List,
    /// Nothing to show but name, size and location.
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextContent {
    pub content: String,
    pub truncated: bool,
    pub encoding: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub kind: FileKind,
    /// None for folders.
    pub size: Option<u64>,
    pub missing: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entries {
    pub items: Vec<Entry>,
    /// None when the listing stopped early and the real number is unknown.
    pub total: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePreview {
    pub mode: PreviewMode,
    pub kind: FileKind,
    /// Where the content can be read, which may be our copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub missing: bool,
    /// Pixel size to lay the window out with, when it is known.
    #[serde(skip)]
    pub dimensions: Option<(u32, u32)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<TextContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries: Option<Entries>,
}

impl FilePreview {
    fn info(kind: FileKind, missing: bool) -> Self {
        Self {
            mode: PreviewMode::Info,
            kind,
            path: None,
            missing,
            dimensions: None,
            text: None,
            entries: None,
        }
    }

    /// For a source that does not answer in time, such as a sleeping network volume.
    pub fn unavailable(location: &FileLocation) -> Self {
        Self::info(stored_kind(location), false)
    }
}

pub fn stored_kind(location: &FileLocation) -> FileKind {
    FileKind::parse(&location.file_kind).unwrap_or_else(|| {
        classify_name(location.file_path.as_deref().unwrap_or(&location.file_name))
    })
}

/// A thumbnail tells the shape of a page or video; blow it up to a comfortable size.
/// One below the usual edge length means the original is that small.
pub fn dimensions_from_thumbnail(png: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = super::oriented_dimensions(std::io::Cursor::new(png))?;
    let scale = if width.max(height) * 10 < super::THUMBNAIL_EDGE * 9 {
        1
    } else {
        4
    };
    Some((width * scale, height * scale))
}

/// Run on a blocking worker: reads the disk.
pub fn build(location: &FileLocation) -> FilePreview {
    let files = resolve(location);
    if files.len() > 1 {
        return FilePreview {
            mode: PreviewMode::List,
            missing: files.iter().all(|file| file.available.is_none()),
            entries: Some(Entries {
                total: Some(files.len()),
                items: files.iter().take(MAX_ENTRIES).map(file_entry).collect(),
            }),
            ..FilePreview::info(FileKind::Multiple, false)
        };
    }
    let Some(path) = files.into_iter().next().and_then(|file| file.available) else {
        return FilePreview::info(stored_kind(location), true);
    };

    let kind = classify(&path);
    if is_special(&path) {
        return FilePreview::info(kind, false);
    }
    let mut preview = FilePreview {
        path: Some(path.to_string_lossy().to_string()),
        ..FilePreview::info(kind, false)
    };
    preview.mode = match kind {
        FileKind::Image => {
            preview.dimensions = super::image_file_dimensions(&path);
            PreviewMode::Image
        }
        FileKind::Video => PreviewMode::Video,
        FileKind::Audio => PreviewMode::Audio,
        FileKind::Pdf if is_pdf(&path) => PreviewMode::Pdf,
        FileKind::Pdf | FileKind::Document | FileKind::App | FileKind::Other => PreviewMode::Page,
        FileKind::Text => {
            preview.text = read_text(&path).ok();
            match type_token(&path.to_string_lossy()).as_str() {
                _ if preview.text.is_none() => PreviewMode::Info,
                "md" | "markdown" | "mdx" => PreviewMode::Markdown,
                "csv" | "tsv" => PreviewMode::Table,
                _ => PreviewMode::Text,
            }
        }
        FileKind::Folder | FileKind::Archive | FileKind::Multiple => {
            preview.entries = if kind == FileKind::Folder {
                list_folder(&path, MAX_FOLDER_SCAN).ok()
            } else {
                list_archive(&path)
            };
            match preview.entries {
                Some(_) => PreviewMode::List,
                None => PreviewMode::Info,
            }
        }
    };
    preview
}

fn file_entry(file: &ResolvedFile) -> Entry {
    match &file.available {
        Some(path) => disk_entry(base_name(&file.original), path),
        None => Entry {
            name: base_name(&file.original),
            kind: classify_name(&file.original),
            size: None,
            missing: true,
        },
    }
}

fn disk_entry(name: String, path: &Path) -> Entry {
    let meta = path.metadata().ok();
    let is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
    let kind = match classify_name(&name) {
        // Bundles keep their kind; `src.zip/` is still a folder.
        kind @ (FileKind::App | FileKind::Document) if is_dir && name.contains('.') => kind,
        _ if is_dir => FileKind::Folder,
        kind => kind,
    };
    Entry {
        name,
        kind,
        size: meta.filter(|_| !is_dir).map(|meta| meta.len()),
        missing: false,
    }
}

fn read_text(path: &Path) -> std::io::Result<TextContent> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_TEXT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let mut truncated = bytes.len() as u64 > MAX_TEXT_BYTES;
    bytes.truncate(MAX_TEXT_BYTES as usize);
    let (mut content, encoding) = super::text::decode(&bytes);
    if truncated {
        // The cut may have split a character.
        content.truncate(content.trim_end_matches('\u{fffd}').len());
    }
    if let Some((end, _)) = content.match_indices('\n').nth(MAX_TEXT_LINES - 1)
        && end + 1 < content.len()
    {
        content.truncate(end);
        truncated = true;
    }
    Ok(TextContent {
        content,
        truncated,
        encoding: encoding.to_string(),
    })
}

/// Folders first, then by name, the way file managers do.
fn sort_entries(items: &mut [Entry]) {
    items.sort_by_cached_key(|entry| (entry.kind != FileKind::Folder, entry.name.to_lowercase()));
}

fn list_folder(path: &Path, limit: usize) -> std::io::Result<Entries> {
    let mut listing = std::fs::read_dir(path)?;
    let mut children: Vec<_> = listing
        .by_ref()
        .take(limit)
        .flatten()
        .filter(|child| !child.file_name().to_string_lossy().starts_with('.'))
        .collect();
    let total = listing.next().is_none().then_some(children.len());
    // Reading details of every file in a huge folder is what makes this slow, so choose
    // the ones to show first.
    children.sort_by_cached_key(|child| {
        let is_dir = child.file_type().is_ok_and(|kind| kind.is_dir());
        (!is_dir, child.file_name().to_string_lossy().to_lowercase())
    });
    let mut items: Vec<_> = children
        .iter()
        .take(MAX_ENTRIES)
        .map(|child| {
            disk_entry(
                child.file_name().to_string_lossy().to_string(),
                &child.path(),
            )
        })
        .collect();
    sort_entries(&mut items);
    Ok(Entries { items, total })
}

/// Fails after `left` bytes. Skipping by seeking is free.
struct Budget<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            return Err(std::io::Error::other("too much to read for a preview"));
        }
        let wanted = buffer.len().min(self.left.try_into().unwrap_or(usize::MAX));
        let read = self.inner.read(&mut buffer[..wanted])?;
        self.left -= read as u64;
        Ok(read)
    }
}

impl<R: Seek> Seek for Budget<R> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(position)
    }
}

/// None for formats we cannot list (7z, rar...) and damaged archives.
fn list_archive(path: &Path) -> Option<Entries> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    if name.ends_with(".tar") {
        // Seeking skips the contents, which may be many gigabytes; the budget is for long
        // names and attributes, which are read into memory whatever their size.
        let file = Budget {
            inner: file,
            left: MAX_TAR_BYTES,
        };
        list_tar(tar::Archive::new(file).entries_with_seek().ok()?)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        let unpacked = Budget {
            inner: flate2::read::GzDecoder::new(file),
            left: MAX_TAR_BYTES,
        };
        list_tar(tar::Archive::new(unpacked).entries().ok()?)
    } else {
        list_zip(file)
    }
}

fn archive_entry(name: String, is_dir: bool, size: u64) -> Entry {
    let name = name.trim_end_matches('/').to_string();
    Entry {
        kind: if is_dir {
            FileKind::Folder
        } else {
            classify_name(&name)
        },
        size: (!is_dir).then_some(size),
        name,
        missing: false,
    }
}

fn list_zip(reader: impl Read + Seek) -> Option<Entries> {
    // Unlike ZipArchive, reads entry by entry: an index can hold millions, and room for as
    // many as it claims would be reserved up front.
    let mut archive = zip::unstable::read::ZipIterable::try_new(reader, Default::default()).ok()?;
    let total = archive.len();
    let mut items = Vec::new();
    let mut raw_names = Vec::new();
    for entry in archive.files().ok()?.take(MAX_ENTRIES) {
        let entry = entry.ok()?;
        raw_names.push(entry.name_raw().to_vec());
        items.push(archive_entry(String::new(), entry.is_dir(), entry.size()));
    }
    // Names carry no reliable encoding: Windows tools write the local code page. Judge
    // all of them together, since a single short name gives a detector little to go by.
    let encoding = super::text::detect(&raw_names.join(&b'\n'));
    for (item, name) in items.iter_mut().zip(&raw_names) {
        let is_dir = item.kind == FileKind::Folder;
        let name = encoding.decode(name).0.into_owned();
        *item = archive_entry(name, is_dir, item.size.unwrap_or(0));
    }
    sort_entries(&mut items);
    Some(Entries {
        items,
        total: Some(total),
    })
}

fn list_tar<R: Read>(entries: tar::Entries<R>) -> Option<Entries> {
    let mut items = Vec::new();
    let mut complete = true;
    for entry in entries {
        // Hitting the unpack limit looks like a damaged file; show what was read so far.
        let Ok(entry) = entry else {
            complete = false;
            break;
        };
        if items.len() == MAX_ENTRIES {
            complete = false;
            break;
        }
        let name = String::from_utf8_lossy(&entry.path_bytes()).to_string();
        items.push(archive_entry(
            name,
            entry.header().entry_type().is_dir(),
            entry.size(),
        ));
    }
    if items.is_empty() {
        return None;
    }
    let total = complete.then_some(items.len());
    sort_entries(&mut items);
    Some(Entries { items, total })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("recopy-preview-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn preview(&self, name: &str, bytes: &[u8]) -> FilePreview {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            build(&at(&path))
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn at(path: &Path) -> FileLocation {
        FileLocation {
            file_path: Some(path.to_str().unwrap().into()),
            ..Default::default()
        }
    }

    #[test]
    fn each_format_gets_its_own_mode() {
        let dir = Dir::new();
        for (name, mode) in [
            ("a.png", PreviewMode::Image),
            ("a.heic", PreviewMode::Image),
            ("a.tiff", PreviewMode::Image),
            ("a.mp4", PreviewMode::Video),
            ("a.mp3", PreviewMode::Audio),
            ("a.docx", PreviewMode::Page),
            ("a.md", PreviewMode::Markdown),
            ("a.csv", PreviewMode::Table),
            ("Dockerfile", PreviewMode::Text),
            ("a.7z", PreviewMode::Info),
        ] {
            let preview = dir.preview(name, b"x");
            assert_eq!(preview.mode, mode, "{name}");
            assert!(!preview.missing);
        }
    }

    #[test]
    fn only_a_real_pdf_reaches_the_embedded_viewer() {
        let dir = Dir::new();
        assert_eq!(dir.preview("a.pdf", b"%PDF-1.7\n").mode, PreviewMode::Pdf);
        let page = dir.preview("b.pdf", b"<html><script>alert(1)</script></html>");
        assert_eq!((page.mode, page.kind), (PreviewMode::Page, FileKind::Pdf));
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_is_not_opened() {
        let dir = Dir::new();
        let pipe = dir.0.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        assert_eq!(build(&at(&pipe)).mode, PreviewMode::Info);
    }

    /// Listing used to read through every member.
    #[test]
    fn a_tar_with_a_huge_member_is_listed_at_once() {
        let dir = Dir::new();
        let path = dir.0.join("big.tar");
        let size = 64u64 << 30;
        let mut header = tar::Header::new_gnu();
        header.set_path("big.bin").unwrap();
        header.set_size(size);
        header.set_cksum();
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(header.as_bytes()).unwrap();
        file.set_len(512 + size + 1024).unwrap();
        let start = std::time::Instant::now();
        let entries = build(&at(&path)).entries.unwrap();
        assert_eq!(
            (entries.items[0].size, entries.total),
            (Some(size), Some(1))
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn text_is_decoded_and_bounded() {
        let dir = Dir::new();
        let (gbk, _, _) = encoding_rs::GBK.encode("中文内容，用于测试编码识别");
        let text = dir.preview("gbk.txt", &gbk).text.unwrap();
        assert_eq!(text.content, "中文内容，用于测试编码识别");
        assert!(!text.truncated);

        let text = dir.preview("long.txt", "行\n".repeat(5000).as_bytes());
        let text = text.text.unwrap();
        assert!(text.truncated);
        assert_eq!(text.content.lines().count(), MAX_TEXT_LINES);

        let exact = "x\n".repeat(MAX_TEXT_LINES);
        assert!(
            !dir.preview("exact.txt", exact.as_bytes())
                .text
                .unwrap()
                .truncated
        );

        let text = dir.preview("wide.txt", "宽".repeat(200_000).as_bytes());
        let text = text.text.unwrap();
        assert!(text.truncated && !text.content.contains('\u{fffd}'));
    }

    #[test]
    fn an_edited_file_is_read_again() {
        let dir = Dir::new();
        assert_eq!(dir.preview("a.txt", b"old").text.unwrap().content, "old");
        assert_eq!(dir.preview("a.txt", b"new").text.unwrap().content, "new");
    }

    #[test]
    fn a_missing_file_keeps_its_kind() {
        let preview = build(&at(Path::new("/nowhere/report.pdf")));
        assert!(preview.missing);
        assert_eq!(
            (preview.mode, preview.kind),
            (PreviewMode::Info, FileKind::Pdf)
        );
    }

    #[test]
    fn folders_and_archives_are_listed_folders_first() {
        let dir = Dir::new();
        let folder = dir.0.join("project");
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::write(folder.join("Readme.md"), b"12345").unwrap();
        std::fs::write(folder.join(".hidden"), b"").unwrap();
        let entries = build(&at(&folder)).entries.unwrap();
        assert_eq!(entries.total, Some(2));
        assert_eq!(list_folder(&folder, 3).unwrap().total, Some(2));
        let partial = list_folder(&folder, 2).unwrap();
        assert!(partial.items.len() <= 2 && partial.total.is_none());
        let listed: Vec<_> = entries
            .items
            .iter()
            .map(|entry| (entry.name.as_str(), entry.kind, entry.size))
            .collect();
        assert_eq!(
            listed,
            [
                ("src", FileKind::Folder, None),
                ("Readme.md", FileKind::Text, Some(5))
            ]
        );

        let mut tar = tar::Builder::new(Vec::new());
        tar.append_dir_all("project", &folder).unwrap();
        let tar = tar.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        gz.write_all(&tar).unwrap();
        for (name, bytes) in [("a.tar", tar), ("a.tar.gz", gz.finish().unwrap())] {
            let preview = dir.preview(name, &bytes);
            assert_eq!(preview.mode, PreviewMode::List, "{name}");
            let entries = preview.entries.unwrap();
            assert!(
                entries
                    .items
                    .iter()
                    .any(|entry| entry.name == "project/Readme.md" && entry.size == Some(5))
            );
            assert_eq!(entries.total, Some(entries.items.len()));
        }
        assert_eq!(dir.preview("bad.zip", b"PK").mode, PreviewMode::Info);
    }

    #[test]
    fn a_tarball_is_not_read_beyond_its_budget() {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, size) in [("a.txt", 4096), ("b.txt", 0)] {
            let mut header = tar::Header::new_gnu();
            header.set_size(size);
            tar.append_data(&mut header, name, std::io::repeat(0).take(size))
                .unwrap();
        }
        let bytes = tar.into_inner().unwrap();
        let list = |left| {
            let inner = std::io::Cursor::new(&bytes);
            list_tar(
                tar::Archive::new(Budget { inner, left })
                    .entries_with_seek()
                    .unwrap(),
            )
        };
        assert_eq!(list(3000).unwrap().total, Some(2));
        let partial = list(1000).unwrap();
        assert_eq!((partial.items.len(), partial.total), (1, None));
        assert!(list(100).is_none());
    }

    /// Hand-made, because the writer always declares UTF-8 and Windows tools do not.
    fn stored_zip(name: &[u8]) -> Vec<u8> {
        let len = (name.len() as u16).to_le_bytes();
        let mut zip = b"PK\x03\x04\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec();
        zip.extend(len);
        zip.extend([0, 0]);
        zip.extend(name);
        let central = zip.len() as u32;
        zip.extend(b"PK\x01\x02\x0a\0\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        zip.extend(len);
        zip.extend([0; 16]);
        zip.extend(name);
        let size = zip.len() as u32 - central;
        zip.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
        zip.extend(size.to_le_bytes());
        zip.extend(central.to_le_bytes());
        zip.extend([0, 0]);
        zip
    }

    #[test]
    fn zip_names_from_chinese_windows_are_readable() {
        let dir = Dir::new();
        let name = "项目资料/会议纪要与安排.txt";
        let (gbk, _, _) = encoding_rs::GBK.encode(name);
        let preview = dir.preview("a.zip", &stored_zip(&gbk));
        assert_eq!(preview.entries.unwrap().items[0].name, name);
        let preview = dir.preview("b.zip", &stored_zip(b"first\npart.txt"));
        assert_eq!(preview.entries.unwrap().items[0].name, "first\npart.txt");
    }

    #[test]
    fn only_the_listed_part_of_a_zip_index_is_read() {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for i in 0..5000 {
            zip.start_file(format!("{i:04}.txt"), stored).unwrap();
        }
        let inner = zip.finish().unwrap();
        // The index alone takes 270 KB.
        let entries = list_zip(Budget {
            inner,
            left: 150_000,
        })
        .unwrap();
        assert_eq!((entries.items.len(), entries.total), (300, Some(5000)));
    }

    #[test]
    fn several_files_are_listed_with_the_missing_ones_marked() {
        let dir = Dir::new();
        let here = dir.0.join("a.txt");
        std::fs::write(&here, b"abc").unwrap();
        let paths = [here.to_str().unwrap(), "/nowhere/b.png"];
        let preview = build(&FileLocation {
            file_paths: Some(serde_json::to_string(&paths).unwrap()),
            ..at(&here)
        });
        assert_eq!(
            (preview.mode, preview.kind, preview.missing),
            (PreviewMode::List, FileKind::Multiple, false)
        );
        let items = preview.entries.unwrap().items;
        assert_eq!((items[0].size, items[0].missing), (Some(3), false));
        assert_eq!((items[1].kind, items[1].missing), (FileKind::Image, true));
    }
}
