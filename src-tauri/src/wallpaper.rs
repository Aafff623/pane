//! One app-owned wallpaper shared by every Pane window.
//!
//! The source file is copied into Pane's config directory; the frontend never
//! receives or persists an original filesystem path. The encoded image is
//! bounded and checked by signature plus dimensions before it is written.
//! `wallpaper-updated` tells other windows to pull the new state.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::Emitter;

pub const WALLPAPER_EVENT: &str = "wallpaper-updated";
pub const MAX_WALLPAPER_BYTES: u64 = 16 * 1024 * 1024;
const MAX_WALLPAPER_SIDE: u32 = 8192;
const MAX_WALLPAPER_PIXELS: u64 = 40_000_000;
const IMAGE_FILE: &str = "wallpaper.img";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl WallpaperFormat {
    fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperInfo {
    pub format: WallpaperFormat,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub updated_at: u64,
    pub data_url: String,
}

struct ImageMeta {
    format: WallpaperFormat,
    width: u32,
    height: u32,
}

fn wallpaper_dir() -> PathBuf {
    crate::providers::config_dir().join("wallpaper")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    // This helper is also used for the user's chosen source file. Keep its
    // diagnostics path-free because command errors cross the IPC boundary.
    let file = std::fs::File::open(path).map_err(|error| format!("open image: {error}"))?;
    let declared = file
        .metadata()
        .map_err(|error| format!("inspect image: {error}"))?
        .len();
    if declared > MAX_WALLPAPER_BYTES {
        return Err(format!(
            "image is too large ({} bytes; limit {})",
            declared, MAX_WALLPAPER_BYTES
        ));
    }
    let mut bytes = Vec::with_capacity(declared as usize);
    file.take(MAX_WALLPAPER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read image: {error}"))?;
    if bytes.len() as u64 > MAX_WALLPAPER_BYTES {
        return Err(format!(
            "image is too large (limit {} bytes)",
            MAX_WALLPAPER_BYTES
        ));
    }
    Ok(bytes)
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u24_le(bytes: &[u8], at: usize) -> Option<u32> {
    let value = bytes.get(at..at + 3)?;
    Some(u32::from(value[0]) | (u32::from(value[1]) << 8) | (u32::from(value[2]) << 16))
}

fn checked_meta(format: WallpaperFormat, width: u32, height: u32) -> Result<ImageMeta, String> {
    if width == 0 || height == 0 {
        return Err("image has an empty canvas".into());
    }
    if width > MAX_WALLPAPER_SIDE || height > MAX_WALLPAPER_SIDE {
        return Err(format!(
            "image dimensions exceed {MAX_WALLPAPER_SIDE}px per side"
        ));
    }
    if u64::from(width) * u64::from(height) > MAX_WALLPAPER_PIXELS {
        return Err(format!(
            "image exceeds {} megapixels",
            MAX_WALLPAPER_PIXELS / 1_000_000
        ));
    }
    Ok(ImageMeta {
        format,
        width,
        height,
    })
}

fn validate_png(bytes: &[u8]) -> Result<ImageMeta, String> {
    if bytes.len() < 45 {
        return Err("PNG file is truncated".into());
    }
    if bytes.get(12..16) != Some(b"IHDR".as_slice()) {
        return Err("PNG is missing its IHDR header".into());
    }
    if u32::from_be_bytes(bytes[8..12].try_into().unwrap()) != 13 {
        return Err("PNG has an invalid IHDR length".into());
    }
    let tail = &bytes[bytes.len() - 12..];
    if tail.get(0..4) != Some([0, 0, 0, 0].as_slice()) || tail.get(4..8) != Some(b"IEND".as_slice())
    {
        return Err("PNG is missing its IEND trailer".into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    checked_meta(WallpaperFormat::Png, width, height)
}

fn is_jpeg_sof(marker: u8) -> bool {
    matches!(
        marker,
        0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
    )
}

fn validate_jpeg(bytes: &[u8]) -> Result<ImageMeta, String> {
    if bytes.len() < 4 || !bytes.ends_with(&[0xFF, 0xD9]) {
        return Err("JPEG is missing its EOI trailer".into());
    }
    let mut cursor = 2usize;
    while cursor < bytes.len() {
        while cursor < bytes.len() && bytes[cursor] == 0xFF {
            cursor += 1;
        }
        let Some(&marker) = bytes.get(cursor) else {
            break;
        };
        cursor += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x00 || marker == 0x01 || marker == 0xD8 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        let Some(segment_len) = bytes
            .get(cursor..cursor + 2)
            .and_then(|value| Some(u16::from_be_bytes(value.try_into().ok()?) as usize))
        else {
            return Err("JPEG segment length is truncated".into());
        };
        if segment_len < 2 || cursor + segment_len > bytes.len() {
            return Err("JPEG segment length is invalid".into());
        }
        if is_jpeg_sof(marker) {
            if segment_len < 7 {
                return Err("JPEG frame header is truncated".into());
            }
            let height = u16::from_be_bytes(
                bytes[cursor + 3..cursor + 5]
                    .try_into()
                    .map_err(|_| "JPEG height is truncated")?,
            ) as u32;
            let width = u16::from_be_bytes(
                bytes[cursor + 5..cursor + 7]
                    .try_into()
                    .map_err(|_| "JPEG width is truncated")?,
            ) as u32;
            return checked_meta(WallpaperFormat::Jpeg, width, height);
        }
        cursor += segment_len;
    }
    Err("JPEG is missing a frame header".into())
}

fn validate_gif(bytes: &[u8]) -> Result<ImageMeta, String> {
    if bytes.len() < 14 || !bytes.ends_with(&[0x3B]) {
        return Err("GIF is missing its trailer".into());
    }
    let width = u16::from_le_bytes(
        bytes[6..8]
            .try_into()
            .map_err(|_| "GIF width is truncated")?,
    ) as u32;
    let height = u16::from_le_bytes(
        bytes[8..10]
            .try_into()
            .map_err(|_| "GIF height is truncated")?,
    ) as u32;
    checked_meta(WallpaperFormat::Gif, width, height)
}

fn validate_webp(bytes: &[u8]) -> Result<ImageMeta, String> {
    if bytes.len() < 20 {
        return Err("WebP file is truncated".into());
    }
    let riff_len = u32_le(bytes, 4).ok_or("WebP RIFF length is truncated")? as usize;
    if riff_len.checked_add(8) != Some(bytes.len()) {
        return Err("WebP RIFF length does not match the file".into());
    }
    let chunk = bytes.get(12..16).ok_or("WebP chunk is truncated")?;
    let chunk_len = u32_le(bytes, 16).ok_or("WebP chunk length is truncated")? as usize;
    let data = bytes
        .get(20..20usize.saturating_add(chunk_len))
        .ok_or("WebP chunk data is truncated")?;
    match chunk {
        value if value == b"VP8 ".as_slice() => {
            if data.len() < 10 || data.get(3..6) != Some([0x9D, 0x01, 0x2A].as_slice()) {
                return Err("WebP VP8 frame header is invalid".into());
            }
            let width = (u16::from_le_bytes([data[6], data[7]]) & 0x3FFF) as u32;
            let height = (u16::from_le_bytes([data[8], data[9]]) & 0x3FFF) as u32;
            checked_meta(WallpaperFormat::Webp, width, height)
        }
        value if value == b"VP8L".as_slice() => {
            if data.len() < 5 || data[0] != 0x2F {
                return Err("WebP VP8L frame header is invalid".into());
            }
            let width = 1 + ((u32::from(data[1]) | (u32::from(data[2]) << 8)) & 0x3FFF);
            let height = 1
                + (((u32::from(data[2]) >> 6)
                    | (u32::from(data[3]) << 2)
                    | (u32::from(data[4]) << 10))
                    & 0x3FFF);
            checked_meta(WallpaperFormat::Webp, width, height)
        }
        value if value == b"VP8X".as_slice() => {
            if data.len() < 10 {
                return Err("WebP VP8X frame header is invalid".into());
            }
            let width = 1 + u24_le(data, 4).ok_or("WebP canvas width is truncated")?;
            let height = 1 + u24_le(data, 7).ok_or("WebP canvas height is truncated")?;
            checked_meta(WallpaperFormat::Webp, width, height)
        }
        _ => Err("WebP image chunk is not VP8, VP8L or VP8X".into()),
    }
}

fn validate_image(bytes: &[u8]) -> Result<ImageMeta, String> {
    if bytes.is_empty() {
        return Err("image file is empty".into());
    }
    if bytes.len() as u64 > MAX_WALLPAPER_BYTES {
        return Err("image file is too large".into());
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        validate_png(bytes)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        validate_jpeg(bytes)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        validate_gif(bytes)
    } else if bytes.len() >= 12
        && bytes.starts_with(b"RIFF")
        && bytes.get(8..12) == Some(b"WEBP".as_slice())
    {
        validate_webp(bytes)
    } else {
        Err("unsupported image format; use PNG, JPEG, WebP or GIF".into())
    }
}

fn info_from_bytes(meta: ImageMeta, bytes: &[u8], updated_at: u64) -> WallpaperInfo {
    WallpaperInfo {
        format: meta.format,
        width: meta.width,
        height: meta.height,
        bytes: bytes.len() as u64,
        updated_at,
        data_url: format!(
            "data:{};base64,{}",
            meta.format.mime(),
            STANDARD.encode(bytes)
        ),
    }
}

fn load_from(dir: &Path) -> Option<WallpaperInfo> {
    let path = dir.join(IMAGE_FILE);
    let bytes = read_limited(&path).ok()?;
    let meta = validate_image(&bytes).ok()?;
    let updated_at = path
        .metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_millis() as u64);
    Some(info_from_bytes(meta, &bytes, updated_at))
}

fn save_from_path(dir: &Path, source: &Path) -> Result<WallpaperInfo, String> {
    let bytes = read_limited(source)?;
    let meta = validate_image(&bytes)?;
    std::fs::create_dir_all(dir).map_err(|error| format!("create wallpaper directory: {error}"))?;

    crate::state_file::write_bytes_atomic(&dir.join(IMAGE_FILE), &bytes)?;
    Ok(info_from_bytes(meta, &bytes, now_ms()))
}

fn remove_from(dir: &Path) -> Result<(), String> {
    match std::fs::remove_file(dir.join(IMAGE_FILE)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("remove wallpaper: {error}")),
    }
}

#[tauri::command]
pub async fn wallpaper_get() -> Result<Option<WallpaperInfo>, String> {
    let dir = wallpaper_dir();
    tauri::async_runtime::spawn_blocking(move || load_from(&dir))
        .await
        .map_err(|error| format!("read wallpaper task: {error}"))
}

#[tauri::command]
pub async fn wallpaper_set(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Result<Option<WallpaperInfo>, String> {
    let dialog_app = app.clone();
    let picked =
        tauri::async_runtime::spawn_blocking(move || -> Result<Option<PathBuf>, String> {
            use tauri_plugin_dialog::DialogExt;
            let picked = dialog_app
                .dialog()
                .file()
                .set_parent(&window)
                .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
                .blocking_pick_file();
            let Some(picked) = picked else {
                return Ok(None);
            };
            picked
                .into_path()
                .map(Some)
                .map_err(|_| "wallpaper picker returned an invalid path".to_string())
        })
        .await
        .map_err(|error| format!("wallpaper dialog task: {error}"))??;
    let Some(source) = picked else {
        return Ok(None);
    };

    let dir = wallpaper_dir();
    let info = tauri::async_runtime::spawn_blocking(move || save_from_path(&dir, &source))
        .await
        .map_err(|error| format!("save wallpaper task: {error}"))??;
    let _ = app.emit(WALLPAPER_EVENT, ());
    Ok(Some(info))
}

#[tauri::command]
pub async fn wallpaper_remove(app: tauri::AppHandle) -> Result<(), String> {
    let dir = wallpaper_dir();
    tauri::async_runtime::spawn_blocking(move || remove_from(&dir))
        .await
        .map_err(|error| format!("remove wallpaper task: {error}"))??;
    let _ = app.emit(WALLPAPER_EVENT, ());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_1x1() -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(b"\0\0\0\0IEND");
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        bytes
    }

    fn jpeg_1x1() -> Vec<u8> {
        vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 0, 1, 0, 1, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0,
            0xFF, 0xD9,
        ]
    }

    fn gif_1x1() -> Vec<u8> {
        b"GIF89a\x01\0\x01\0\0\0\0;".to_vec()
    }

    fn webp_1x1() -> Vec<u8> {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&18u32.to_le_bytes());
        bytes.extend_from_slice(b"WEBPVP8L");
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(&[0x2F, 0, 0, 0, 0, 0]);
        bytes
    }

    #[test]
    fn accepts_supported_headers_and_dimensions() {
        assert_eq!(
            validate_image(&png_1x1()).unwrap().format,
            WallpaperFormat::Png
        );
        assert_eq!(
            validate_image(&jpeg_1x1()).unwrap().format,
            WallpaperFormat::Jpeg
        );
        assert_eq!(
            validate_image(&gif_1x1()).unwrap().format,
            WallpaperFormat::Gif
        );
        assert_eq!(
            validate_image(&webp_1x1()).unwrap().format,
            WallpaperFormat::Webp
        );
    }

    #[test]
    fn rejects_unbounded_or_unknown_images() {
        let mut oversized = png_1x1();
        oversized[16..20].copy_from_slice(&9000u32.to_be_bytes());
        assert!(validate_image(&oversized).is_err());
        assert!(validate_image(b"not an image").is_err());
    }

    #[test]
    fn round_trips_one_active_wallpaper_and_removes_it() {
        let dir = std::env::temp_dir().join(format!(
            "pane-wallpaper-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let source = dir.join("source.png");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&source, png_1x1()).unwrap();

        let saved = save_from_path(&dir, &source).unwrap();
        assert_eq!(saved.width, 1);
        assert!(saved.data_url.starts_with("data:image/png;base64,"));
        let loaded = load_from(&dir).unwrap();
        assert_eq!(loaded.data_url, saved.data_url);

        remove_from(&dir).unwrap();
        assert!(load_from(&dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
