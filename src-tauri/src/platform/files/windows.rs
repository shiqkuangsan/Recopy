use crate::clipboard::file_kind::FileKind;
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::{
    ITEMIDLIST, PERCEIVED, PERCEIVED_TYPE_AUDIO, PERCEIVED_TYPE_COMPRESSED, PERCEIVED_TYPE_IMAGE,
    PERCEIVED_TYPE_TEXT, PERCEIVED_TYPE_VIDEO,
};
use windows::Win32::UI::Shell::{
    AssocGetPerceivedType, IShellItemImageFactory, SHCreateItemFromParsingName,
    SHOpenFolderAndSelectItems, SHParseDisplayName, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR};

/// COM for the duration of one call on a borrowed worker thread.
struct Com(bool);

impl Com {
    fn enter() -> Self {
        // Fails only if the thread already runs COM in another mode, which works as well.
        let result =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self(result.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

pub fn system_kind(extension: &str) -> Option<FileKind> {
    let mut perceived = PERCEIVED::default();
    let mut flags = 0;
    unsafe {
        AssocGetPerceivedType(
            &HSTRING::from(format!(".{extension}")),
            &mut perceived,
            &mut flags,
            None,
        )
    }
    .ok()?;
    match perceived {
        PERCEIVED_TYPE_TEXT => Some(FileKind::Text),
        PERCEIVED_TYPE_IMAGE => Some(FileKind::Image),
        PERCEIVED_TYPE_AUDIO => Some(FileKind::Audio),
        PERCEIVED_TYPE_VIDEO => Some(FileKind::Video),
        PERCEIVED_TYPE_COMPRESSED => Some(FileKind::Archive),
        _ => None,
    }
}

pub fn system_thumbnail(path: &Path, edge: u32, icon: bool) -> Result<Vec<u8>, String> {
    let _com = Com::enter();
    let size = SIZE {
        cx: edge as i32,
        cy: edge as i32,
    };
    // Without THUMBNAILONLY the shell answers with a generic icon, which says less than
    // the card's own.
    let flags = if icon {
        SIIGBF_ICONONLY
    } else {
        SIIGBF_THUMBNAILONLY
    };
    let bitmap = unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)
                .map_err(|e| e.message())?;
        Bitmap(factory.GetImage(size, flags).map_err(|e| e.message())?)
    };
    encode(&bitmap)
}

fn encode(bitmap: &Bitmap) -> Result<Vec<u8>, String> {
    let mut info = BITMAP::default();
    let read = unsafe {
        GetObjectW(
            bitmap.0.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast::<c_void>()),
        )
    };
    let (width, height) = (info.bmWidth, info.bmHeight.abs());
    if read == 0 || width <= 0 || height <= 0 {
        return Err("The system returned an unreadable thumbnail".into());
    }
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // Negative: rows from top to bottom.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let lines = unsafe {
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(
            dc,
            bitmap.0,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast::<c_void>()),
            &mut header,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        lines
    };
    if lines != height {
        return Err("Failed to read the system thumbnail".into());
    }
    super::super::bgra_to_rgba(&mut pixels);
    let image = image::RgbaImage::from_raw(width as u32, height as u32, pixels)
        .ok_or("Failed to read the system thumbnail")?;
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png.into_inner())
}

pub fn open(path: &Path) -> Result<(), String> {
    let _com = Com::enter();
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            &HSTRING::from(path.as_os_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Documented quirk: values above 32 mean success.
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread().message())
    }
}

pub fn reveal(path: &Path) -> Result<(), String> {
    let _com = Com::enter();
    let mut item: *mut ITEMIDLIST = std::ptr::null_mut();
    unsafe {
        SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut item, 0, None)
            .map_err(|e| e.message())?;
        // Given an item and no children, this selects the item in its parent folder.
        let result = SHOpenFolderAndSelectItems(item, None, 0).map_err(|e| e.message());
        CoTaskMemFree(Some(item.cast::<c_void>()));
        result
    }
}
