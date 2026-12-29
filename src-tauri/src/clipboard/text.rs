//! Decoding text files whose encoding nobody declared.

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

/// UTF-16 without a byte order mark: every ASCII character leaves one byte of its pair
/// zero, always on the same side.
fn utf16_without_bom(bytes: &[u8]) -> Option<&'static Encoding> {
    let units: Vec<_> = bytes[..bytes.len().min(4096)]
        .as_chunks::<2>()
        .0
        .iter()
        .collect();
    let ascii = |zero: usize| {
        let halves = units.iter().filter(|unit| unit[zero] == 0);
        let characters: Vec<u8> = halves.map(|unit| unit[1 - zero]).collect();
        // Binary data has zeros too, but not next to nothing else than printable bytes.
        let printable = |&byte: &u8| matches!(byte, b'\t' | b'\n' | b'\r' | 0x20..=0x7e);
        characters.iter().all(printable).then_some(characters.len())
    };
    let mostly = |count: usize| count > 0 && count * 5 >= units.len() * 2;
    match (ascii(1), ascii(0)) {
        (Some(little), Some(0)) if mostly(little) => Some(UTF_16LE),
        (Some(0), Some(big)) if mostly(big) => Some(UTF_16BE),
        _ => None,
    }
}

/// Valid UTF-8, allowing a character cut off at the end of a bounded read.
fn is_utf8_prefix(bytes: &[u8]) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none(),
    }
}

/// Whether the first bytes of a file read as text rather than binary data.
pub fn looks_like_text(head: &[u8]) -> bool {
    if head.is_empty() || Encoding::for_bom(head).is_some() || utf16_without_bom(head).is_some() {
        return true;
    }
    let control = head
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c | 0x1b))
        .count();
    if head.contains(&0) || control * 50 > head.len() {
        return false;
    }
    // Legacy encodings (GBK, Shift-JIS, Latin-1) have no invalid UTF-8 to go by; the
    // decoder's own replacement characters tell them from noise.
    is_utf8_prefix(head) || {
        let (text, encoding) = decode(head);
        encoding != UTF_8.name() && !text.trim_end_matches('\u{fffd}').contains('\u{fffd}')
    }
}

/// The most likely encoding. `decode` of the result still follows a byte order mark.
pub fn detect(bytes: &[u8]) -> &'static Encoding {
    if Encoding::for_bom(bytes).is_some() {
        UTF_8 // Decoding switches to whatever the byte order mark says.
    } else if let Some(utf16) = utf16_without_bom(bytes) {
        utf16 // Before UTF-8, which accepts the zero bytes as characters.
    } else if is_utf8_prefix(bytes) {
        UTF_8
    } else {
        let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
        detector.feed(bytes, true);
        detector.guess(None, chardetng::Utf8Detection::Allow)
    }
}

/// Decode to a string plus the name of the encoding that was used.
pub fn decode(bytes: &[u8]) -> (String, &'static str) {
    let (text, used, _) = detect(bytes).decode(bytes);
    (text.into_owned(), used.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_encodings_are_decoded() {
        let text = "第一行：中文编码测试\n第二行：剪贴板历史记录\n";
        assert_eq!(decode(text.as_bytes()), (text.into(), "UTF-8"));

        let (gbk, _, _) = encoding_rs::GBK.encode(text);
        assert_eq!(decode(&gbk).0, text);
        assert!(looks_like_text(&gbk));

        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let with_bom = [&[0xff, 0xfe][..], &units].concat();
        assert_eq!(decode(&with_bom), (text.into(), "UTF-16LE"));
        assert!(looks_like_text(&with_bom));

        let ascii: Vec<u8> = "name,city\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode(&ascii), ("name,city\r\n".into(), "UTF-16LE"));

        let bom8 = [&[0xef, 0xbb, 0xbf][..], b"x"].concat();
        assert_eq!(decode(&bom8).0, "x");
        let (japanese, _, _) = encoding_rs::SHIFT_JIS.encode("これは日本語のテキストです。");
        assert_eq!(decode(&japanese).0, "これは日本語のテキストです。");
    }

    #[test]
    fn a_character_cut_by_a_bounded_read_is_still_utf8() {
        let bytes = "剪贴板".as_bytes();
        let (text, encoding) = decode(&bytes[..bytes.len() - 1]);
        assert_eq!(encoding, "UTF-8");
        assert!(text.starts_with("剪贴"));
        assert!(looks_like_text(&bytes[..bytes.len() - 1]));
    }

    #[test]
    fn binary_data_is_not_text() {
        assert!(!looks_like_text(&[
            0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0
        ]));
        assert!(!looks_like_text(&(0..=255).collect::<Vec<u8>>()));
        assert!(looks_like_text(b""));
    }
}
