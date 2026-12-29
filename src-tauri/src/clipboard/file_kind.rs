//! The one place that decides what a file is. The panel, thumbnails and previews all
//! follow the kind stored with the item, so they cannot disagree about a format.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Image,
    Video,
    Audio,
    Pdf,
    /// Office, iWork, RTF, e-books: laid out in pages, drawn by the system.
    Document,
    Archive,
    /// Source code, Markdown, CSV and any other readable text.
    Text,
    Folder,
    App,
    /// Several files copied together.
    Multiple,
    Other,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Pdf => "pdf",
            Self::Document => "document",
            Self::Archive => "archive",
            Self::Text => "text",
            Self::Folder => "folder",
            Self::App => "app",
            Self::Multiple => "multiple",
            Self::Other => "other",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "image" => Self::Image,
            "video" => Self::Video,
            "audio" => Self::Audio,
            "pdf" => Self::Pdf,
            "document" => Self::Document,
            "archive" => Self::Archive,
            "text" => Self::Text,
            "folder" => Self::Folder,
            "app" => Self::App,
            "multiple" => Self::Multiple,
            "other" => Self::Other,
            _ => return None,
        })
    }

    /// Whether a picture of the file tells more than its icon would.
    pub fn has_thumbnail(self) -> bool {
        !matches!(self, Self::Text | Self::Folder | Self::Archive)
    }
}

/// Lowercase extension; for dotfiles and bare names such as `Dockerfile` the whole name.
pub fn type_token(name: &str) -> String {
    // Elsewhere a backslash is an ordinary character of a name.
    let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    let name = name.rsplit(separators).next().unwrap_or(name);
    match name.rsplit_once('.') {
        Some((_, extension)) => extension,
        None => name,
    }
    .to_lowercase()
}

fn from_token(token: &str) -> Option<FileKind> {
    Some(match token {
        "png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "bmp" | "ico" | "icns" | "svg"
        | "tif" | "tiff" | "heic" | "heif" | "avif" | "jxl" | "psd" | "raw" | "cr2" | "cr3"
        | "nef" | "arw" | "dng" => FileKind::Image,
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp"
        | "m2ts" => FileKind::Video,
        "mp3" | "m4a" | "aac" | "wav" | "flac" | "ogg" | "oga" | "opus" | "aif" | "aiff"
        | "wma" | "caf" => FileKind::Audio,
        "pdf" => FileKind::Pdf,
        "doc" | "docx" | "dot" | "dotx" | "xls" | "xlsx" | "xlsm" | "ppt" | "pptx" | "pps"
        | "ppsx" | "odt" | "ods" | "odp" | "rtf" | "rtfd" | "pages" | "numbers" | "key"
        | "epub" => FileKind::Document,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "tbz" | "xz" | "txz" | "zst" | "7z" | "rar"
        | "jar" | "war" | "apk" | "ipa" | "cab" => FileKind::Archive,
        "app" | "exe" | "msi" | "dmg" | "pkg" | "iso" => FileKind::App,
        "txt" | "text" | "log" | "md" | "markdown" | "mdx" | "rst" | "adoc" | "tex" | "csv"
        | "tsv" | "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "xml" | "xsd" | "plist"
        | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "config" | "properties" | "env"
        | "lock" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "vue"
        | "svelte" | "astro" | "html" | "htm" | "xhtml" | "css" | "scss" | "sass" | "less"
        | "styl" | "py" | "pyi" | "pyw" | "ipynb" | "rs" | "go" | "java" | "kt" | "kts"
        | "groovy" | "gradle" | "scala" | "clj" | "c" | "h" | "cc" | "cpp" | "cxx" | "hh"
        | "hpp" | "hxx" | "m" | "mm" | "cs" | "fs" | "vb" | "swift" | "dart" | "rb" | "php"
        | "pl" | "pm" | "lua" | "r" | "jl" | "ex" | "exs" | "erl" | "hs" | "elm" | "ml" | "nim"
        | "zig" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "bat" | "cmd" | "sql"
        | "graphql" | "gql" | "proto" | "tf" | "hcl" | "cmake" | "mk" | "diff" | "patch"
        | "srt" | "vtt" | "ass" | "dockerfile" | "makefile" | "gemfile" | "rakefile"
        | "procfile" | "justfile" | "license" | "licence" | "readme" | "changelog" | "notice"
        | "authors" | "gitignore" | "gitattributes" | "gitmodules" | "dockerignore"
        | "editorconfig" | "npmrc" | "nvmrc" | "prettierrc" | "eslintrc" | "babelrc" | "zshrc"
        | "bashrc" | "vimrc" => FileKind::Text,
        _ => return None,
    })
}

/// By name alone, for files that may no longer exist.
pub fn classify_name(name: &str) -> FileKind {
    from_token(&type_token(name)).unwrap_or(FileKind::Other)
}

/// Known names first, then what the system knows about the extension, then the bytes.
/// Reads at most a few KB; run it on a blocking worker.
pub fn classify(path: &Path) -> FileKind {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let token = type_token(&name);
    if path.is_dir() {
        // Bundles are folders on disk but one document or app to their user.
        return match from_token(&token) {
            Some(kind @ (FileKind::App | FileKind::Document)) if name.contains('.') => kind,
            _ => FileKind::Folder,
        };
    }
    match from_token(&token) {
        // `.ts` is TypeScript far more often than an MPEG transport stream.
        Some(FileKind::Text) if token == "ts" && is_transport_stream(&read_head(path)) => {
            FileKind::Video
        }
        Some(kind) => kind,
        None => {
            let has_extension = name.trim_start_matches('.').contains('.');
            // macOS takes any `.bin` for a MacBinary archive; its bytes know better.
            (has_extension && token != "bin")
                .then(|| crate::platform::files::system_kind(&token))
                .flatten()
                .unwrap_or_else(|| sniff(&read_head(path)))
        }
    }
}

fn read_head(path: &Path) -> Vec<u8> {
    let mut head = Vec::new();
    // A FIFO or device would block the open; only regular files have content to look at.
    if path.is_file()
        && let Ok(file) = std::fs::File::open(path)
    {
        let _ = file.take(4096).read_to_end(&mut head);
    }
    head
}

/// Whether the content is a PDF, whatever the name says. A web page named `.pdf` would
/// otherwise run as one in the preview.
pub fn is_pdf(path: &Path) -> bool {
    read_head(path).starts_with(b"%PDF-")
}

/// Pipes and devices: opening one can wait forever.
pub fn is_special(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| !meta.is_file() && !meta.is_dir())
}

fn is_transport_stream(head: &[u8]) -> bool {
    head.len() > 376 && [0, 188, 376].iter().all(|&at| head[at] == 0x47)
}

fn sniff(head: &[u8]) -> FileKind {
    if head.starts_with(b"%PDF-") {
        FileKind::Pdf
    } else if head.len() >= 12 && &head[4..8] == b"ftyp" {
        match &head[8..12] {
            b"heic" | b"heix" | b"mif1" | b"avif" => FileKind::Image,
            b"M4A " => FileKind::Audio,
            _ => FileKind::Video,
        }
    } else if head.starts_with(b"ID3") || head.starts_with(b"fLaC") {
        FileKind::Audio
    } else if head.starts_with(b"PK\x03\x04") || head.starts_with(b"\x1f\x8b") {
        FileKind::Archive
    } else if image::guess_format(head).is_ok() {
        FileKind::Image
    } else if super::text::looks_like_text(head) {
        FileKind::Text
    } else {
        FileKind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_without_a_dot_and_dotfiles_are_recognized() {
        for (name, kind) in [
            ("Dockerfile", FileKind::Text),
            ("Makefile", FileKind::Text),
            (".gitignore", FileKind::Text),
            ("/a/b.c/LICENSE", FileKind::Text),
            (r"C:\Users\me\photo.HEIC", FileKind::Image),
            #[cfg(unix)]
            (r"notes.txt\README", FileKind::Other),
            #[cfg(windows)]
            (r"C:\notes.txt\README", FileKind::Text),
            ("report.final.PDF", FileKind::Pdf),
            ("backup.tar.gz", FileKind::Archive),
            ("clip.mov", FileKind::Video),
            ("unknown.zzz", FileKind::Other),
            ("", FileKind::Other),
        ] {
            assert_eq!(classify_name(name), kind, "{name}");
        }
    }

    #[test]
    fn content_decides_when_the_name_does_not() {
        let dir = tempdir();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            classify(&path)
        };
        assert_eq!(write("noext", b"plain words\n"), FileKind::Text);
        assert_eq!(write("noext-zh", "没有扩展名".as_bytes()), FileKind::Text);
        assert_eq!(write("noext-pdf", b"%PDF-1.7\n"), FileKind::Pdf);
        assert_eq!(
            write("noext-png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            FileKind::Image
        );
        assert_eq!(
            write("blob.zzz", &[0, 159, 146, 150, 0, 1]),
            FileKind::Other
        );
        assert_eq!(write("data.bin", &[0, 159, 146, 150]), FileKind::Other);
        assert_eq!(write("a.ts", b"export const a = 1;\n"), FileKind::Text);
        let mut stream = vec![0u8; 1024];
        for at in [0, 188, 376] {
            stream[at] = 0x47;
        }
        assert_eq!(write("b.ts", &stream), FileKind::Video);
        std::fs::create_dir(dir.join("src")).unwrap();
        std::fs::create_dir(dir.join("Tool.app")).unwrap();
        std::fs::create_dir(dir.join("key")).unwrap();
        assert_eq!(classify(&dir.join("src")), FileKind::Folder);
        assert_eq!(classify(&dir.join("Tool.app")), FileKind::App);
        assert_eq!(classify(&dir.join("key")), FileKind::Folder);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stored_kinds_round_trip() {
        for kind in [
            FileKind::Image,
            FileKind::Video,
            FileKind::Audio,
            FileKind::Pdf,
            FileKind::Document,
            FileKind::Archive,
            FileKind::Text,
            FileKind::Folder,
            FileKind::App,
            FileKind::Multiple,
            FileKind::Other,
        ] {
            assert_eq!(FileKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(FileKind::parse(""), None);
    }

    fn tempdir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("recopy-kind-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }
}
