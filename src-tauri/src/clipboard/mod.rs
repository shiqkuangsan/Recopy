pub mod file_kind;
pub mod files;
pub mod preview;
pub mod resources;
pub mod storage;
pub mod text;

use sha2::{Digest, Sha256};
use std::io::Cursor;

/// Default max item size: 10MB
pub const DEFAULT_MAX_ITEM_SIZE_MB: usize = 10;

/// Thumbnail max edge in pixels.
pub const THUMBNAIL_EDGE: u32 = 400;
const THUMBNAIL_MAX_PIXELS: u64 = 32_000_000;
const THUMBNAIL_MAX_ALLOC: u64 = 128 * 1024 * 1024;

/// Legacy identity used only for verified compatibility lookup.
pub fn compute_hash(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    bytes_to_lower_hex(&hasher.finalize())
}

/// Versioned, length-framed identity for new captures only. Legacy hashes are untouched.
pub fn content_identity(kind: &str, content: &[u8], rich: Option<&[u8]>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"recopy-content-v2\0");
    for part in [kind.as_bytes(), content] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    hasher.update([u8::from(rich.is_some())]);
    if let Some(bytes) = rich {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    format!("v2:{}", bytes_to_lower_hex(&hasher.finalize()))
}

pub fn payload_size(content: &[u8], rich: Option<&[u8]>) -> usize {
    content
        .len()
        .saturating_add(rich.map_or(0, |bytes| bytes.len()))
}

fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

/// Check if content size exceeds the limit.
pub fn exceeds_size_limit(size: usize, limit_mb: usize) -> bool {
    size > limit_mb.saturating_mul(1024 * 1024)
}

/// Decode an image the way it is meant to be seen: camera orientation applied.
/// Rejects anything above the given budget before touching its pixels.
fn decode_image(
    image_data: &[u8],
    max_pixels: u64,
    max_alloc: u64,
) -> Result<image::DynamicImage, String> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::new(Cursor::new(image_data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > max_pixels || decoder.total_bytes() > max_alloc {
        return Err("Image exceeds decode budget".into());
    }
    limits
        .reserve(decoder.total_bytes())
        .map_err(|e| e.to_string())?;
    decoder.set_limits(limits).map_err(|e| e.to_string())?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// Size as displayed, from the header alone.
pub fn oriented_dimensions(reader: impl std::io::BufRead + std::io::Seek) -> Option<(u32, u32)> {
    use image::{ImageDecoder, metadata::Orientation};
    let mut decoder = image::ImageReader::new(reader)
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    let swapped = matches!(
        decoder.orientation(),
        Ok(Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH)
    );
    Some(if swapped {
        (height, width)
    } else {
        (width, height)
    })
}

pub fn image_file_dimensions(path: &std::path::Path) -> Option<(u32, u32)> {
    oriented_dimensions(std::io::BufReader::new(std::fs::File::open(path).ok()?))
}

/// Convert any decodable picture to PNG, the format every paste target accepts.
pub fn to_png(image_data: &[u8]) -> Result<Vec<u8>, String> {
    // Pasting happens once per keypress, so it may cost more than a thumbnail.
    let img = decode_image(image_data, 200_000_000, 1024 * 1024 * 1024)?;
    encode_png(&img)
}

fn encode_png(img: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
        .map_err(|e| format!("Failed to encode PNG: {}", e))?;
    Ok(buf)
}

/// What a captured image is decoded for. Both are None beyond the decode budget.
#[derive(Default)]
pub struct ImageAnalysis {
    pub thumbnail: Option<Vec<u8>>,
    /// Equal for equal pixels: one picture can arrive as a PNG from a screenshot tool
    /// and again as a file from a syncing input method. None as well for more than 8 bits
    /// per channel, where comparing 8 would mistake different pictures for the same one.
    pub pixel_hash: Option<String>,
}

fn pixel_hash(img: &image::DynamicImage) -> Option<String> {
    let color = img.color();
    if color.bytes_per_pixel() > color.channel_count() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"recopy-pixels-v1");
    hasher.update(img.width().to_le_bytes());
    hasher.update(img.height().to_le_bytes());
    match img.as_rgba8() {
        Some(pixels) => hasher.update(pixels.as_raw()),
        None => hasher.update(img.to_rgba8().as_raw()),
    }
    Some(bytes_to_lower_hex(&hasher.finalize()))
}

pub fn analyze_image(image_data: &[u8]) -> ImageAnalysis {
    let Ok(img) = decode_image(image_data, THUMBNAIL_MAX_PIXELS, THUMBNAIL_MAX_ALLOC) else {
        return ImageAnalysis::default();
    };
    ImageAnalysis {
        pixel_hash: pixel_hash(&img),
        thumbnail: shrink(img, THUMBNAIL_EDGE).ok(),
    }
}

/// Generate a thumbnail from image bytes.
/// Bounds both dimensions to THUMBNAIL_EDGE while maintaining aspect ratio.
/// Output format is PNG.
pub fn generate_thumbnail(image_data: &[u8]) -> Result<Vec<u8>, String> {
    let img = decode_image(image_data, THUMBNAIL_MAX_PIXELS, THUMBNAIL_MAX_ALLOC)?;
    shrink(img, THUMBNAIL_EDGE)
}

/// Scale a PNG down to `edge` if it is larger than that.
fn bound_png(png: Vec<u8>, edge: u32) -> Result<Vec<u8>, String> {
    match oriented_dimensions(Cursor::new(&png)) {
        Some((width, height)) if width.max(height) > edge => {
            let img = decode_image(&png, THUMBNAIL_MAX_PIXELS, THUMBNAIL_MAX_ALLOC)?;
            shrink(img, edge)
        }
        _ => Ok(png),
    }
}

fn shrink(img: image::DynamicImage, edge: u32) -> Result<Vec<u8>, String> {
    let thumb = if img.width() > edge || img.height() > edge {
        // Lanczos over a full screenshot takes longer than decoding it. Averaging down to
        // twice the target first leaves it a fraction of the pixels at the same quality.
        let coarse = edge * 2;
        let img = if img.width() > coarse * 2 || img.height() > coarse * 2 {
            img.thumbnail(coarse, coarse)
        } else {
            img
        };
        img.resize(edge, edge, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };

    encode_png(&thumb)
}

/// Save original image to filesystem.
/// Returns the saved file path.
pub fn save_original_image(
    app_data_dir: &std::path::Path,
    image_data: &[u8],
    ext: &str,
) -> Result<String, String> {
    let now = chrono::Utc::now();
    let dir = app_data_dir
        .join("images")
        .join(now.format("%Y-%m").to_string());

    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create image dir: {}", e))?;

    let filename = format!("{}.{}", uuid::Uuid::new_v4(), ext);
    let path = dir.join(&filename);

    // Own only a newly-created file; remove a partial write on failure.
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("Failed to create image: {}", e))?;
    if let Err(error) = file.write_all(image_data) {
        drop(file);
        if let Err(cleanup) = std::fs::remove_file(&path) {
            log::warn!("Failed to clean partial image: {}", cleanup);
        }
        return Err(format!("Failed to write image: {}", error));
    }

    Ok(path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_includes_type_format_and_unambiguous_boundaries() {
        let rich = content_identity("rich_text", b"hello", Some(b"<b>hello</b>"));
        assert_eq!(
            rich,
            content_identity("rich_text", b"hello", Some(b"<b>hello</b>"))
        );
        assert_ne!(
            rich,
            content_identity("rich_text", b"hello", Some(b"<i>hello</i>"))
        );
        assert_ne!(rich, content_identity("plain_text", b"hello", None));
        assert_ne!(
            content_identity("plain_text", b"hello", None),
            compute_hash(b"hello")
        );
        assert_ne!(
            content_identity("rich_text", b"a", Some(b"bc")),
            content_identity("rich_text", b"ab", Some(b"c"))
        );
        assert_ne!(
            content_identity("file", b"hello", None),
            content_identity("plain_text", b"hello", None)
        );
    }

    #[test]
    fn rich_payload_is_counted_in_limit() {
        let html = vec![b'x'; 1024 * 1024];
        assert!(exceeds_size_limit(payload_size(b"x", Some(&html)), 1));
        assert!(!exceeds_size_limit(payload_size(b"", Some(&html)), 1));
        assert_eq!(payload_size(b"abc", Some(b"def")), 6);
    }

    #[test]
    fn oversized_header_is_rejected_before_pixel_decode() {
        // Valid PPM headers without a pixel body: budget rejection must precede EOF.
        let error = generate_thumbnail(b"P6\n6000 6000\n255\n").unwrap_err();
        assert!(error.contains("budget"), "{error}");
        assert!(generate_thumbnail(b"P6\n32769 1\n255\n").is_err());
        // 25M RGB16 pixels pass the pixel ceiling but exceed the output-byte budget.
        let error = generate_thumbnail(b"P6\n5000 5000\n65535\n").unwrap_err();
        assert!(error.contains("budget"), "{error}");
    }

    /// A JPEG whose EXIF block says "rotate 90 degrees", as phones write for portraits.
    fn portrait_jpeg() -> Vec<u8> {
        let mut jpeg = Cursor::new(Vec::new());
        image::RgbImage::new(40, 20)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let mut bytes = jpeg.into_inner();
        let exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        bytes.splice(2..2, exif.iter().copied());
        bytes
    }

    #[test]
    fn camera_orientation_is_applied() {
        let jpeg = portrait_jpeg();
        assert_eq!(oriented_dimensions(Cursor::new(&jpeg)), Some((20, 40)));
        for png in [generate_thumbnail(&jpeg).unwrap(), to_png(&jpeg).unwrap()] {
            let decoded = image::load_from_memory(&png).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (20, 40));
        }
    }

    #[test]
    fn pixel_identity_ignores_the_container_but_not_the_picture() {
        let encode = |seed: u8, format| {
            let mut bytes = Cursor::new(Vec::new());
            image::RgbImage::from_fn(9, 5, |x, y| image::Rgb([x as u8, y as u8, seed]))
                .write_to(&mut bytes, format)
                .unwrap();
            analyze_image(&bytes.into_inner()).pixel_hash
        };
        let png = encode(1, image::ImageFormat::Png);
        assert!(png.is_some());
        assert_eq!(png, encode(1, image::ImageFormat::Bmp));
        assert_ne!(png, encode(2, image::ImageFormat::Png));
        assert!(analyze_image(b"P6\n6000 6000\n255\n").pixel_hash.is_none());
        let mut deep = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba16(2, 2)
            .write_to(&mut deep, image::ImageFormat::Png)
            .unwrap();
        let deep = analyze_image(deep.get_ref());
        assert!(deep.pixel_hash.is_none() && deep.thumbnail.is_some());
    }

    #[test]
    fn thumbnail_bounds_both_dimensions() {
        for (width, height) in [(100, 10000), (10000, 100), (1, 1000)] {
            let img = image::DynamicImage::new_rgb8(width, height);
            let mut bytes = Cursor::new(Vec::new());
            img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            let thumbnail = generate_thumbnail(bytes.get_ref()).unwrap();
            let decoded = image::load_from_memory(&thumbnail).unwrap();
            assert!(decoded.width() <= 400 && decoded.height() <= 400);
            assert!(decoded.width() > 0 && decoded.height() > 0);
        }
    }

    /// Opt-in: cargo test --release thumbnail_cost -- --ignored --nocapture
    #[test]
    #[ignore = "timing only"]
    fn thumbnail_cost() {
        let img = image::RgbaImage::from_fn(3456, 2234, |x, y| {
            image::Rgba([(x / 7) as u8, (y / 5) as u8, ((x * y) >> 9) as u8, 255])
        });
        let mut bytes = Cursor::new(Vec::new());
        img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let mut ms: Vec<f64> = (0..7)
            .map(|_| {
                let start = std::time::Instant::now();
                generate_thumbnail(bytes.get_ref()).unwrap();
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("THUMBNAIL_COST 3456x2234 median {:.1}ms", ms[3]);
    }

    #[test]
    fn test_compute_hash() {
        let hash1 = compute_hash(b"hello");
        let hash2 = compute_hash(b"hello");
        let hash3 = compute_hash(b"world");

        assert_eq!(hash1, hash2);
        assert_ne!(hash1, hash3);
        assert_eq!(hash1.len(), 64); // SHA-256 hex length
        assert_eq!(
            hash1,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn test_exceeds_size_limit() {
        let limit_mb = DEFAULT_MAX_ITEM_SIZE_MB;
        let max_bytes = limit_mb * 1024 * 1024;
        assert!(!exceeds_size_limit(1024, limit_mb));
        assert!(!exceeds_size_limit(max_bytes, limit_mb));
        assert!(exceeds_size_limit(max_bytes + 1, limit_mb));
        // Custom limit
        assert!(!exceeds_size_limit(20 * 1024 * 1024, 20));
        assert!(exceeds_size_limit(20 * 1024 * 1024 + 1, 20));
    }

    #[test]
    fn test_generate_thumbnail() {
        // Create a simple 800x600 red image
        let img = image::RgbImage::from_fn(800, 600, |_, _| image::Rgb([255u8, 0, 0]));
        let mut buf = Vec::new();
        let dyn_img = image::DynamicImage::ImageRgb8(img);
        dyn_img
            .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();

        let thumb_bytes = generate_thumbnail(&buf).unwrap();
        assert!(!thumb_bytes.is_empty());

        // Verify thumbnail dimensions
        let thumb = image::load_from_memory(&thumb_bytes).unwrap();
        assert_eq!(thumb.width(), 400);
        assert_eq!(thumb.height(), 300); // 400/800 * 600 = 300
    }

    #[test]
    fn test_thumbnail_small_image_no_resize() {
        // Create a 200x100 image (smaller than THUMBNAIL_EDGE)
        let img = image::RgbImage::from_fn(200, 100, |_, _| image::Rgb([0u8, 255, 0]));
        let mut buf = Vec::new();
        let dyn_img = image::DynamicImage::ImageRgb8(img);
        dyn_img
            .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();

        let thumb_bytes = generate_thumbnail(&buf).unwrap();
        let thumb = image::load_from_memory(&thumb_bytes).unwrap();
        // Should not be resized since it's smaller than 400px
        assert_eq!(thumb.width(), 200);
        assert_eq!(thumb.height(), 100);
    }

    #[test]
    fn test_save_original_image() {
        let temp_dir =
            std::env::temp_dir().join(format!("recopy-test-images-{}", uuid::Uuid::new_v4()));

        let image_data = vec![0u8; 100];
        let path = save_original_image(&temp_dir, &image_data, "png").unwrap();

        let path = std::path::Path::new(&path);
        assert!(path.is_file());
        assert_eq!(path.extension(), Some(std::ffi::OsStr::new("png")));
        // Compare path components, not a Unix-only separator in the string.
        assert!(path.starts_with(temp_dir.join("images")));
        assert_eq!(std::fs::read(path).unwrap(), image_data);

        // Cleanup
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_generate_thumbnail_invalid_data() {
        let invalid_bytes = b"this is not an image";
        let result = generate_thumbnail(invalid_bytes);
        assert!(result.is_err());
    }

    #[test]
    fn test_generate_thumbnail_empty_data() {
        let empty_bytes: &[u8] = b"";
        let result = generate_thumbnail(empty_bytes);
        assert!(result.is_err());
    }

    #[test]
    fn test_compute_hash_empty() {
        let hash1 = compute_hash(b"");
        let hash2 = compute_hash(b"");
        assert_eq!(hash1, hash2);
        assert_eq!(hash1.len(), 64);
        assert_eq!(
            hash1,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn test_compute_hash_large_input() {
        let large_data = vec![0xABu8; 10 * 1024 * 1024];
        let hash1 = compute_hash(&large_data);
        let hash2 = compute_hash(&large_data);
        assert_eq!(hash1, hash2);
        assert_eq!(hash1.len(), 64);
    }

    #[test]
    fn test_exceeds_size_limit_boundary() {
        let limit_mb = 10;
        let exact_boundary = limit_mb * 1024 * 1024;
        assert!(!exceeds_size_limit(exact_boundary, limit_mb));
        assert!(exceeds_size_limit(exact_boundary + 1, limit_mb));
        assert!(!exceeds_size_limit(exact_boundary - 1, limit_mb));

        let limit_mb_1 = 1;
        let boundary_1 = limit_mb_1 * 1024 * 1024;
        assert!(!exceeds_size_limit(boundary_1, limit_mb_1));
        assert!(exceeds_size_limit(boundary_1 + 1, limit_mb_1));
    }
}
