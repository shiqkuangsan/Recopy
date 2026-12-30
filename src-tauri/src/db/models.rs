use serde::{Deserialize, Serialize};

/// Content type of a clipboard item.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ContentType {
    PlainText,
    RichText,
    Image,
    File,
    Link,
}

impl ContentType {
    pub fn as_str(&self) -> &str {
        match self {
            ContentType::PlainText => "plain_text",
            ContentType::RichText => "rich_text",
            ContentType::Image => "image",
            ContentType::File => "file",
            ContentType::Link => "link",
        }
    }

    #[allow(dead_code)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "plain_text" => Some(ContentType::PlainText),
            "rich_text" => Some(ContentType::RichText),
            "image" => Some(ContentType::Image),
            "file" => Some(ContentType::File),
            "link" => Some(ContentType::Link),
            _ => None,
        }
    }
}

/// A clipboard item stored in the database.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ClipboardItem {
    pub id: String,
    pub note_title: String,
    pub content_type: String,
    pub plain_text: String,
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    pub source_app: String,
    pub source_app_name: String,
    pub content_size: i64,
    pub content_hash: String,
    pub is_favorited: bool,
    pub created_at: String,
    pub updated_at: String,
    /// FileKind of a file item; empty for everything else.
    pub file_kind: String,
    pub file_count: i64,
}

/// Full item detail returned for preview (includes rich_content as string).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemDetail {
    pub id: String,
    pub note_title: String,
    pub content_type: String,
    pub plain_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rich_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    pub content_size: i64,
    /// What to show for a file item, read from disk each time the preview opens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<crate::clipboard::preview::FilePreview>,
    /// Set by PreviewState::open; see there.
    pub revision: u64,
}

/// Shared state holding the current preview item detail.
/// `active` tells the preview page whether to keep polling; a hidden preview
/// parks its poll loop until the backend wakes it on the next show.
#[derive(Default)]
pub struct PreviewState(std::sync::Mutex<PreviewSlot>);

#[derive(Default)]
struct PreviewSlot {
    detail: Option<ItemDetail>,
    active: bool,
    opened: u64,
}

impl PreviewState {
    /// Clipboard content is immutable for an ID, but the file behind an item is not: each
    /// opening of a file is a revision of its own, which the page has to load again.
    pub fn open(&self, mut detail: ItemDetail) {
        let mut slot = self.0.lock().unwrap();
        slot.opened += 1;
        if detail.file.is_some() {
            detail.revision = slot.opened;
        }
        slot.detail = Some(detail);
        slot.active = true;
    }

    /// Release the (possibly multi-MB) detail once the preview is hidden.
    pub fn close(&self) {
        let mut slot = self.0.lock().unwrap();
        slot.detail = None;
        slot.active = false;
    }

    pub fn update_note_title(&self, id: &str, note_title: &str) {
        let mut slot = self.0.lock().unwrap();
        if let Some(detail) = slot.detail.as_mut().filter(|detail| detail.id == id) {
            detail.note_title = note_title.to_string();
        }
    }

    /// Callers keep their last detail and only get a different one.
    pub fn snapshot(
        &self,
        known_id: Option<&str>,
        known_revision: u64,
        closing: bool,
    ) -> PreviewResponse {
        let slot = self.0.lock().unwrap();
        PreviewResponse {
            detail: slot
                .detail
                .as_ref()
                .filter(|item| {
                    Some(item.id.as_str()) != known_id || item.revision != known_revision
                })
                .cloned(),
            closing,
            note_title: slot.detail.as_ref().map(|item| item.note_title.clone()),
            active: slot.active,
        }
    }
}

/// Atomic flag: true while preview exit animation is playing.
pub struct PreviewClosing(pub std::sync::atomic::AtomicBool);

/// Response from get_current_preview: item detail + closing animation flag.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewResponse {
    pub detail: Option<ItemDetail>,
    pub closing: bool,
    pub note_title: Option<String>,
    pub active: bool,
}

/// Payload for inserting a new clipboard item.
pub struct NewClipboardItem {
    pub content_type: ContentType,
    pub plain_text: String,
    pub rich_content: Option<Vec<u8>>,
    pub thumbnail: Option<Vec<u8>>,
    pub image_path: Option<String>,
    pub file_path: Option<String>,
    pub file_name: Option<String>,
    pub source_app: String,
    pub source_app_name: String,
    pub content_size: i64,
    pub content_hash: String,
    pub extras: ItemExtras,
}

/// Columns added by migration 010; empty for text and links.
#[derive(Debug, Clone, Default)]
pub struct ItemExtras {
    pub file_kind: String,
    /// JSON array, only when several files were copied together.
    pub file_paths: Option<String>,
    pub snapshot_dir: Option<String>,
    pub pixel_hash: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_poll_omits_unchanged_content_but_keeps_closing_signal() {
        let state = PreviewState::default();
        state.open(ItemDetail {
            id: "large".into(),
            note_title: String::new(),
            content_type: "plain_text".into(),
            plain_text: "x".repeat(1024 * 1024),
            rich_content: None,
            image_path: None,
            file_path: None,
            file_name: None,
            content_size: 1024 * 1024,
            file: None,
            revision: 0,
        });
        assert!(state.snapshot(None, 0, false).detail.is_some());
        assert!(state.snapshot(Some("other"), 0, false).detail.is_some());
        for _ in 0..100 {
            let response = state.snapshot(Some("large"), 0, true);
            assert!(response.detail.is_none());
            assert!(response.closing);
            assert!(serde_json::to_vec(&response).unwrap().len() < 64);
        }
        assert!(!state.snapshot(Some("large"), 0, false).closing);
    }

    #[test]
    fn reopening_a_file_sends_it_again_because_it_may_have_changed() {
        use crate::clipboard::preview::FilePreview;
        let state = PreviewState::default();
        let open = || {
            state.open(ItemDetail {
                id: "report".into(),
                note_title: String::new(),
                content_type: "file".into(),
                plain_text: "/tmp/report.txt".into(),
                rich_content: None,
                image_path: None,
                file_path: None,
                file_name: None,
                content_size: 1,
                file: Some(FilePreview::unavailable(&Default::default())),
                revision: 0,
            });
        };
        open();
        let first = state.snapshot(None, 0, false).detail.unwrap().revision;
        assert!(
            state
                .snapshot(Some("report"), first, false)
                .detail
                .is_none()
        );
        open();
        assert!(
            state
                .snapshot(Some("report"), first, false)
                .detail
                .is_some()
        );
    }

    #[test]
    fn preview_poll_sends_changed_note_without_resending_unchanged_content() {
        let state = PreviewState::default();
        state.open(ItemDetail {
            id: "note-item".into(),
            note_title: "Original".into(),
            content_type: "plain_text".into(),
            plain_text: "82719406".into(),
            rich_content: None,
            image_path: None,
            file_path: None,
            file_name: None,
            content_size: 8,
            file: None,
            revision: 0,
        });
        state.update_note_title("other", "Ignored");
        state.update_note_title("note-item", "Company VPN");
        let response = state.snapshot(Some("note-item"), 0, false);
        assert!(response.detail.is_none());
        assert_eq!(response.note_title.as_deref(), Some("Company VPN"));
    }

    #[test]
    fn preview_close_parks_polling_and_releases_detail() {
        let state = PreviewState::default();
        assert!(!state.snapshot(None, 0, false).active);
        state.open(ItemDetail {
            id: "big".into(),
            note_title: String::new(),
            content_type: "plain_text".into(),
            plain_text: "x".repeat(1024),
            rich_content: None,
            image_path: None,
            file_path: None,
            file_name: None,
            content_size: 1024,
            file: None,
            revision: 0,
        });
        assert!(state.snapshot(None, 0, false).active);
        state.close();
        let response = state.snapshot(None, 0, false);
        assert!(!response.active);
        assert!(response.detail.is_none());
        assert!(response.note_title.is_none());
        assert!(state.0.lock().unwrap().detail.is_none());
    }

    #[test]
    fn test_content_type_as_str() {
        assert_eq!(ContentType::PlainText.as_str(), "plain_text");
        assert_eq!(ContentType::RichText.as_str(), "rich_text");
        assert_eq!(ContentType::Image.as_str(), "image");
        assert_eq!(ContentType::File.as_str(), "file");
        assert_eq!(ContentType::Link.as_str(), "link");
    }

    #[test]
    fn test_content_type_from_str() {
        assert_eq!(
            ContentType::from_str("plain_text"),
            Some(ContentType::PlainText)
        );
        assert_eq!(
            ContentType::from_str("rich_text"),
            Some(ContentType::RichText)
        );
        assert_eq!(ContentType::from_str("image"), Some(ContentType::Image));
        assert_eq!(ContentType::from_str("file"), Some(ContentType::File));
        assert_eq!(ContentType::from_str("link"), Some(ContentType::Link));
    }

    #[test]
    fn test_content_type_from_str_invalid() {
        assert_eq!(ContentType::from_str(""), None);
        assert_eq!(ContentType::from_str("unknown"), None);
        assert_eq!(ContentType::from_str("PlainText"), None);
        assert_eq!(ContentType::from_str("PLAIN_TEXT"), None);
    }

    #[test]
    fn test_content_type_roundtrip() {
        let variants = vec![
            ContentType::PlainText,
            ContentType::RichText,
            ContentType::Image,
            ContentType::File,
            ContentType::Link,
        ];

        for variant in variants {
            let s = variant.as_str();
            let recovered = ContentType::from_str(s);
            assert_eq!(recovered, Some(variant));
        }
    }

    #[test]
    fn test_content_type_serde_roundtrip() {
        let variants = vec![
            ContentType::PlainText,
            ContentType::RichText,
            ContentType::Image,
            ContentType::File,
            ContentType::Link,
        ];

        for variant in &variants {
            let json = serde_json::to_string(variant).unwrap();
            let deserialized: ContentType = serde_json::from_str(&json).unwrap();
            assert_eq!(&deserialized, variant);
        }
    }

    #[test]
    fn test_content_type_serde_snake_case() {
        // Verify serde(rename_all = "snake_case") produces expected JSON strings
        assert_eq!(
            serde_json::to_string(&ContentType::PlainText).unwrap(),
            "\"plain_text\""
        );
        assert_eq!(
            serde_json::to_string(&ContentType::RichText).unwrap(),
            "\"rich_text\""
        );
        assert_eq!(
            serde_json::to_string(&ContentType::Image).unwrap(),
            "\"image\""
        );
        assert_eq!(
            serde_json::to_string(&ContentType::File).unwrap(),
            "\"file\""
        );
        assert_eq!(
            serde_json::to_string(&ContentType::Link).unwrap(),
            "\"link\""
        );
    }
}
