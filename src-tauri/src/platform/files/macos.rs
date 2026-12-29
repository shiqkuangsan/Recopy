use crate::clipboard::file_kind::FileKind;
use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSDictionary, NSError, NSString, NSURL};
use objc2_quick_look_thumbnailing::{
    QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes,
    QLThumbnailGenerator, QLThumbnailRepresentation,
};
use objc2_uniform_type_identifiers::*;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

/// The first Office file waits for the system to start its converter.
const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(8);

pub fn system_kind(extension: &str) -> Option<FileKind> {
    autoreleasepool(|_| {
        let kind = UTType::typeWithFilenameExtension(&NSString::from_str(extension))?;
        // Most specific first: PDF is composite content, source code is text.
        let known: [(&UTType, FileKind); 10] = unsafe {
            [
                (UTTypePDF, FileKind::Pdf),
                (UTTypeImage, FileKind::Image),
                (UTTypeAudio, FileKind::Audio),
                (UTTypeAudiovisualContent, FileKind::Video),
                (UTTypePresentation, FileKind::Document),
                (UTTypeSpreadsheet, FileKind::Document),
                (UTTypeArchive, FileKind::Archive),
                (UTTypeText, FileKind::Text),
                (UTTypeCompositeContent, FileKind::Document),
                (UTTypeApplication, FileKind::App),
            ]
        };
        known
            .into_iter()
            .find(|(wanted, _)| kind.conformsToType(wanted))
            .map(|(_, kind)| kind)
    })
}

pub fn system_thumbnail(path: &Path, edge: u32, icon: bool) -> Result<Vec<u8>, String> {
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let size = CGSize::new(edge.into(), edge.into());
        let types = if icon {
            QLThumbnailGenerationRequestRepresentationTypes::Icon
        } else {
            QLThumbnailGenerationRequestRepresentationTypes::Thumbnail
        };
        let (send, receive) = sync_channel(1);
        // Called once, on a queue of the generator's choosing; no run loop needed.
        let done = RcBlock::new(
            move |picture: *mut QLThumbnailRepresentation, error: *mut NSError| {
                let result = autoreleasepool(|_| match unsafe { picture.as_ref() } {
                    Some(picture) => encode(picture),
                    None => Err(unsafe { error.as_ref() }
                        .map(|error| error.localizedDescription().to_string())
                        .unwrap_or_else(|| "No thumbnail".into())),
                });
                let _ = send.try_send(result);
            },
        );
        unsafe {
            let request: Retained<QLThumbnailGenerationRequest> =
                QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                    QLThumbnailGenerationRequest::alloc(),
                    &url,
                    size,
                    1.0,
                    types,
                );
            let generator = QLThumbnailGenerator::sharedGenerator();
            generator.generateBestRepresentationForRequest_completionHandler(&request, &done);
            receive.recv_timeout(THUMBNAIL_TIMEOUT).unwrap_or_else(|_| {
                generator.cancelRequest(&request);
                Err("Timed out waiting for a system thumbnail".into())
            })
        }
    })
}

fn encode(picture: &QLThumbnailRepresentation) -> Result<Vec<u8>, String> {
    let bitmap =
        unsafe { NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &picture.CGImage()) };
    unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .map(|data| data.to_vec())
    .ok_or_else(|| "Failed to encode a system thumbnail".into())
}

pub fn open(path: &Path) -> Result<(), String> {
    run_open(&[], path)
}

pub fn reveal(path: &Path) -> Result<(), String> {
    run_open(&["-R"], path)
}

/// `open` reports missing files and file types nothing can open through its exit code.
fn run_open(options: &[&str], path: &Path) -> Result<(), String> {
    let output = Command::new("/usr/bin/open")
        .args(options)
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_knows_types_our_table_does_not() {
        assert_eq!(system_kind("jp2"), Some(FileKind::Image));
        assert_eq!(system_kind("m4b"), Some(FileKind::Audio));
        assert_eq!(system_kind("f90"), Some(FileKind::Text));
        assert_eq!(system_kind("recopy-unknown"), None);
    }

    #[test]
    fn the_system_draws_formats_we_cannot_decode() {
        let path = std::env::temp_dir().join(format!("recopy-ql-{}.rtf", uuid::Uuid::new_v4()));
        std::fs::write(&path, br"{\rtf1\ansi Hello from Recopy}").unwrap();
        let png = system_thumbnail(&path, 200, false);
        let icon = system_thumbnail(&path, 64, true);
        std::fs::remove_file(&path).unwrap();
        for (png, edge) in [(png, 200), (icon, 64)] {
            let picture = image::load_from_memory(&png.unwrap()).unwrap();
            // Icons come at the display's scale, whatever the request says.
            assert!(picture.width().max(picture.height()) <= edge * 2);
        }
        assert!(system_thumbnail(&path, 200, false).is_err());
    }
}
