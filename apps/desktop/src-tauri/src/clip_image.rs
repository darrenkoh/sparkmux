//! Clipboard and mobile attached image storage. A terminal cannot carry pixels,
//! so images are written under the sparkmux cache directory and their paths are
//! pasted or sent at the prompt, the same way a dropped file is.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// Refuse clipboard images larger than this many pixels (about 256 MB of RGBA).
const MAX_PIXELS: usize = 64 * 1024 * 1024;
/// Maximum raw size accepted for mobile/web image uploads (20 MiB).
pub const MAX_UPLOAD_BYTES: usize = 20 * 1024 * 1024;
/// Saved images older than this are removed on the next save.
const KEEP_FOR: Duration = Duration::from_secs(24 * 60 * 60);

const MANAGED_EXTENSIONS: &[&str] = &[".png", ".jpg", ".gif", ".webp"];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SavedImage {
    pub path: String,
    pub quoted_path: String,
    pub bytes: usize,
    pub ext: String,
}

fn paste_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "sparkmux")
        .map(|dirs| dirs.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("sparkmux"))
        .join("pasted-images")
}

/// Detect supported raster image format from file header magic bytes.
pub fn detect_image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("jpg");
    }
    if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Some("gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    None
}

/// Validates and stores an uploaded image in the sparkmux cache directory.
pub fn save_uploaded_image(bytes: &[u8]) -> Result<SavedImage, String> {
    let dir = paste_dir();
    save_uploaded_image_in(&dir, bytes)
}

fn save_uploaded_image_in(dir: &Path, bytes: &[u8]) -> Result<SavedImage, String> {
    if bytes.is_empty() {
        return Err("image is empty".into());
    }
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err(format!(
            "image exceeds {} MB limit",
            MAX_UPLOAD_BYTES / (1024 * 1024)
        ));
    }
    let Some(ext) = detect_image_extension(bytes) else {
        return Err("unsupported image format; expected PNG, JPEG, WebP, or GIF".into());
    };
    let path = write_raw_image(dir, ext, bytes)?;
    prune(dir, &path);
    let path_str = path
        .to_str()
        .ok_or_else(|| "saved image path is not valid UTF-8".to_string())?
        .to_string();
    Ok(SavedImage {
        quoted_path: quote_path(&path_str),
        path: path_str,
        bytes: bytes.len(),
        ext: ext.to_string(),
    })
}

/// Saves the clipboard image, if there is one, and returns the text to paste:
/// the file's path, shell-quoted when needed, with a trailing space.
pub fn save_clipboard_image() -> Result<Option<String>, String> {
    let image = match arboard::Clipboard::new().and_then(|mut c| c.get_image()) {
        Ok(image) => image,
        Err(_) => return Ok(None),
    };
    let dir = paste_dir();
    let path = write_png(&dir, image.width, image.height, &image.bytes)?;
    prune(&dir, &path);
    Ok(path.to_str().map(|p| format!("{} ", quote_path(p))))
}

fn open_unique_image_file(dir: &Path, ext: &str) -> Result<(PathBuf, fs::File), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!(
        "paste-{millis}-{:08x}.{ext}",
        rand::random::<u32>()
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).map_err(|e| e.to_string())?;
    Ok((path, file))
}

fn write_raw_image(dir: &Path, ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let (path, mut file) = open_unique_image_file(dir, ext)?;
    if let Err(e) = file.write_all(bytes) {
        let _ = fs::remove_file(&path);
        return Err(e.to_string());
    }
    Ok(path)
}

fn write_png(dir: &Path, width: usize, height: usize, rgba: &[u8]) -> Result<PathBuf, String> {
    let pixels = width
        .checked_mul(height)
        .filter(|n| *n > 0 && *n <= MAX_PIXELS);
    let Some(pixels) = pixels else {
        return Err("clipboard image is empty or too large".into());
    };
    if rgba.len() != pixels * 4 {
        return Err("clipboard image has an unexpected format".into());
    }
    let (w, h) = (
        u32::try_from(width).map_err(|e| e.to_string())?,
        u32::try_from(height).map_err(|e| e.to_string())?,
    );
    let (path, file) = open_unique_image_file(dir, "png")?;
    let encode = || -> Result<(), png::EncodingError> {
        let mut encoder = png::Encoder::new(BufWriter::new(file), w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgba)?;
        writer.finish()
    };
    if let Err(e) = encode() {
        let _ = fs::remove_file(&path);
        return Err(e.to_string());
    }
    Ok(path)
}

/// Removes old saved images. Only `paste-*.{png,jpg,gif,webp}` files in our own directory.
fn prune(dir: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let managed =
            name.starts_with("paste-") && MANAGED_EXTENSIONS.iter().any(|ext| name.ends_with(ext));
        if path == keep || !managed {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > KEEP_FOR);
        if old {
            let _ = fs::remove_file(&path);
        }
    }
}

fn quote_path(path: &str) -> String {
    let plain = path.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '/' | '.' | '_' | '-' | '+' | ',' | ':' | '@' | '%')
    });
    if plain {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("sparkmux-clip-{tag}-{:08x}", rand::random::<u32>()))
    }

    #[test]
    fn writes_a_decodable_png() {
        let dir = temp_dir("png");
        let rgba = [255u8, 0, 0, 255, 0, 255, 0, 255];
        let path = write_png(&dir, 2, 1, &rgba).unwrap();
        let decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(&path).unwrap()));
        let reader = decoder.read_info().unwrap();
        assert_eq!((reader.info().width, reader.info().height), (2, 1));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_bad_dimensions() {
        let dir = temp_dir("bad");
        assert!(write_png(&dir, 0, 4, &[]).is_err());
        assert!(write_png(&dir, 2, 2, &[0; 4]).is_err());
        assert!(write_png(&dir, usize::MAX, 2, &[0; 4]).is_err());
        assert!(!dir.exists());
    }

    #[test]
    fn prune_keeps_fresh_and_foreign_files() {
        let dir = temp_dir("prune");
        let keep = write_png(&dir, 1, 1, &[0; 4]).unwrap();
        let other = write_png(&dir, 1, 1, &[0; 4]).unwrap();
        let foreign = dir.join("notes.txt");
        fs::write(&foreign, "x").unwrap();
        prune(&dir, &keep);
        assert!(keep.exists() && other.exists() && foreign.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(quote_path("/tmp/a-b_1.png"), "/tmp/a-b_1.png");
        assert_eq!(quote_path("/tmp/my pics/a.png"), "'/tmp/my pics/a.png'");
        assert_eq!(quote_path("/tmp/it's.png"), "'/tmp/it'\\''s.png'");
    }

    #[test]
    fn detects_supported_image_magic_bytes() {
        assert_eq!(
            detect_image_extension(b"\x89PNG\r\n\x1a\nrest"),
            Some("png")
        );
        assert_eq!(
            detect_image_extension(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("jpg")
        );
        assert_eq!(detect_image_extension(b"GIF89a..."), Some("gif"));
        assert_eq!(detect_image_extension(b"GIF87a..."), Some("gif"));
        assert_eq!(
            detect_image_extension(b"RIFF\x00\x00\x00\x00WEBP"),
            Some("webp")
        );
        assert_eq!(detect_image_extension(b"RIFF\x00\x00\x00\x00WAVE"), None);
        assert_eq!(detect_image_extension(b"<svg></svg>"), None);
        assert_eq!(detect_image_extension(b"plain text"), None);
    }

    #[test]
    fn saves_uploaded_image_and_rejects_invalid_or_empty() {
        let dir = temp_dir("upload");
        assert!(save_uploaded_image_in(&dir, &[]).is_err());
        assert!(save_uploaded_image_in(&dir, b"not an image").is_err());
        assert!(!dir.exists());

        let jpg = [0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let saved = save_uploaded_image_in(&dir, &jpg).unwrap();
        assert_eq!(saved.ext, "jpg");
        assert_eq!(saved.bytes, jpg.len());
        assert!(saved.path.ends_with(".jpg"));
        assert_eq!(fs::read(&saved.path).unwrap(), jpg);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&saved.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
