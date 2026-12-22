//! Open a recorded agent path in the default editor.
//!
//! The path is one argument to `/usr/bin/open` or `xdg-open`. Nothing is sent
//! to a tmux pane.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_PATH: usize = 4096;
const MAX_EXISTING_BATCH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorOpen {
    pub path: String,
    /// Always false. Opening a file must not write into the terminal.
    pub pane_write: bool,
}

pub fn editor_open_request(raw: &str, cwd: &str) -> Result<EditorOpen, String> {
    editor_open_request_with_home(raw, cwd, home_dir().as_deref(), true)
}

fn editor_open_request_with_home(
    raw: &str,
    cwd: &str,
    home: Option<&Path>,
    strip_location: bool,
) -> Result<EditorOpen, String> {
    if raw.chars().any(|ch| ch.is_control()) {
        return Err("path contains a control character".into());
    }
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("path is empty".into());
    }
    if raw.len() > MAX_PATH {
        return Err("path is too long".into());
    }

    let absolute = if is_file_uri(raw) {
        parse_file_uri(raw, strip_location)?
    } else {
        let candidate = if strip_location {
            strip_location_suffix(raw)
        } else {
            raw
        };
        if candidate.is_empty() {
            return Err("path is empty".into());
        }
        resolve_local_path(candidate, cwd, home)?
    };

    let cleaned = normalize(&absolute);
    let text = cleaned.to_string_lossy().into_owned();
    if text.is_empty() || text.len() > MAX_PATH || text.chars().any(|ch| ch.is_control()) {
        return Err("path is not usable".into());
    }
    Ok(EditorOpen {
        path: text,
        pane_write: false,
    })
}

fn is_file_uri(raw: &str) -> bool {
    raw.as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"file://"))
}

fn parse_file_uri(raw: &str, strip_location: bool) -> Result<PathBuf, String> {
    let parsed = url::Url::parse(raw).map_err(|_| "invalid file url".to_string())?;
    if parsed.scheme() != "file" {
        return Err("unsupported url scheme".into());
    }
    if let Some(host) = parsed.host_str() {
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return Err("remote file urls cannot be opened".into());
        }
    }
    let path = parsed
        .to_file_path()
        .map_err(|_| "file url is not a local path".to_string())?;
    if !strip_location {
        return Ok(path);
    }
    let text = path.to_string_lossy();
    let stripped = strip_location_suffix(&text);
    if stripped.is_empty() {
        return Err("path is empty".into());
    }
    Ok(PathBuf::from(stripped))
}

fn resolve_local_path(raw: &str, cwd: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    if raw == "~" {
        let home = home.ok_or_else(|| "home directory is not set".to_string())?;
        if !home.is_absolute() {
            return Err("home directory must be absolute".into());
        }
        return Ok(home.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        let home = home.ok_or_else(|| "home directory is not set".to_string())?;
        if !home.is_absolute() {
            return Err("home directory must be absolute".into());
        }
        return Ok(home.join(rest));
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        let cwd = Path::new(cwd.trim());
        if !cwd.is_absolute() {
            return Err("relative path needs an absolute cwd".into());
        }
        Ok(cwd.join(path))
    }
}

fn strip_location_suffix(raw: &str) -> &str {
    let last_slash = raw.rfind('/');
    let mut s = raw;

    // Strip `#L10`, `#L10-L20`, `#L10C5-L20C10`, `#10`.
    if let Some(hash) = s.rfind('#') {
        if last_slash.is_none_or(|slash| hash > slash) && is_line_anchor(&s[hash + 1..]) {
            s = &s[..hash];
        }
    }

    // Strip `(42)` or `(42,10)`.
    if let Some(without_close) = s.strip_suffix(')') {
        if let Some(open) = without_close.rfind('(') {
            if last_slash.is_none_or(|slash| open > slash)
                && is_paren_location(&without_close[open + 1..])
            {
                let stem = &without_close[..open];
                if !stem.is_empty() {
                    s = stem;
                }
            }
        }
    }

    // Strip `:42` or `:42:10` (with optional trailing `:`).
    let trimmed = s.strip_suffix(':').unwrap_or(s);
    if let Some(stripped) = strip_colon_numbers(trimmed, last_slash) {
        s = stripped;
    }

    s
}

fn is_line_anchor(anchor: &str) -> bool {
    if anchor.is_empty() {
        return false;
    }
    let mut parts = anchor.split('-');
    let Some(first) = parts.next() else {
        return false;
    };
    let second = parts.next();
    if parts.next().is_some() {
        return false;
    }
    is_line_col_token(first) && second.is_none_or(is_line_col_token)
}

fn is_line_col_token(token: &str) -> bool {
    let token = token
        .strip_prefix('L')
        .or_else(|| token.strip_prefix('l'))
        .unwrap_or(token);
    if token.is_empty() {
        return false;
    }
    if let Some((line, col)) = token.split_once(['C', 'c']) {
        !line.is_empty()
            && line.bytes().all(|b| b.is_ascii_digit())
            && !col.is_empty()
            && col.bytes().all(|b| b.is_ascii_digit())
    } else {
        token.bytes().all(|b| b.is_ascii_digit())
    }
}

fn is_paren_location(inner: &str) -> bool {
    if inner.is_empty() {
        return false;
    }
    if let Some((line, col)) = inner.split_once(',') {
        let line = line.trim();
        let col = col.trim();
        !line.is_empty()
            && line.bytes().all(|b| b.is_ascii_digit())
            && !col.is_empty()
            && col.bytes().all(|b| b.is_ascii_digit())
    } else {
        inner.bytes().all(|b| b.is_ascii_digit())
    }
}

fn strip_colon_numbers(s: &str, last_slash: Option<usize>) -> Option<&str> {
    let mut current = s;
    let mut stripped_any = false;
    for _ in 0..2 {
        let Some(colon) = current.rfind(':') else {
            break;
        };
        if last_slash.is_some_and(|slash| colon <= slash) {
            break;
        }
        let num = &current[colon + 1..];
        if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
            break;
        }
        let stem = &current[..colon];
        if stem.is_empty() || stem == "/" || stem == "~" {
            break;
        }
        current = stem;
        stripped_any = true;
    }
    stripped_any.then_some(current)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn resolve_existing_with_home(raw: &str, cwd: &str, home: Option<&Path>) -> Option<String> {
    if let Ok(exact) = editor_open_request_with_home(raw, cwd, home, false) {
        if std::fs::metadata(&exact.path).is_ok() {
            return Some(exact.path);
        }
    }
    let stripped = editor_open_request_with_home(raw, cwd, home, true).ok()?;
    std::fs::metadata(&stripped.path)
        .is_ok()
        .then_some(stripped.path)
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[tauri::command]
pub fn resolve_existing_paths(paths: Vec<String>, cwd: String) -> Vec<Option<String>> {
    let home = home_dir();
    paths
        .into_iter()
        .take(MAX_EXISTING_BATCH)
        .map(|raw| resolve_existing_with_home(&raw, &cwd, home.as_deref()))
        .collect()
}

#[tauri::command]
pub fn open_editor_path(path: String, cwd: String) -> Result<(), String> {
    let request = match editor_open_request_with_home(&path, &cwd, home_dir().as_deref(), false) {
        Ok(exact) if std::fs::metadata(&exact.path).is_ok() => exact,
        _ => editor_open_request(&path, &cwd)?,
    };
    debug_assert!(!request.pane_write);
    let mut child = opener_command()?
        .arg(&request.path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("could not open file: {err}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(target_os = "macos")]
fn opener_command() -> Result<Command, String> {
    Ok(Command::new("/usr/bin/open"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn opener_command() -> Result<Command, String> {
    Ok(Command::new("xdg-open"))
}

#[cfg(not(unix))]
fn opener_command() -> Result<Command, String> {
    Err("opening files is not supported on this platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_open_carries_the_recorded_path_and_does_not_write_the_pane() {
        let opened = editor_open_request("/Users/darrenkoh/github/sparkmux/src/App.tsx", "/tmp")
            .expect("absolute path");
        assert_eq!(opened.path, "/Users/darrenkoh/github/sparkmux/src/App.tsx");
        assert!(!opened.pane_write);
        assert!(!opened.path.contains("pane_write"));
        assert!(!opened.path.contains('\n'));

        let relative = editor_open_request("src/App.tsx", "/Users/darrenkoh/github/sparkmux")
            .expect("relative path");
        assert_eq!(
            relative.path,
            "/Users/darrenkoh/github/sparkmux/src/App.tsx"
        );
        assert!(!relative.pane_write);
    }

    #[test]
    fn editor_open_rejects_empty_and_control_characters() {
        assert!(editor_open_request("", "/tmp").is_err());
        assert!(editor_open_request("src/App.tsx\n", "/tmp").is_err());
        assert!(editor_open_request("src/App.tsx", "relative").is_err());
    }

    #[test]
    fn editor_open_expands_tilde_and_file_urls_and_strips_locations() {
        let home = Path::new("/Users/tester");

        let tilde = editor_open_request_with_home("~/Documents/file.md", "/tmp", Some(home), true)
            .expect("tilde path");
        assert_eq!(tilde.path, "/Users/tester/Documents/file.md");

        let home_only =
            editor_open_request_with_home("~", "/tmp", Some(home), true).expect("home only");
        assert_eq!(home_only.path, "/Users/tester");

        let with_line_col =
            editor_open_request_with_home("~/Documents/file.md:42:10", "/tmp", Some(home), true)
                .expect("line:col path");
        assert_eq!(with_line_col.path, "/Users/tester/Documents/file.md");

        let with_anchor = editor_open_request_with_home(
            "docs/guide.md#L10-L20",
            "/Users/tester/repo",
            Some(home),
            true,
        )
        .expect("anchor path");
        assert_eq!(with_anchor.path, "/Users/tester/repo/docs/guide.md");

        let with_parens = editor_open_request_with_home(
            "src/App.tsx(12,4)",
            "/Users/tester/repo",
            Some(home),
            true,
        )
        .expect("paren location");
        assert_eq!(with_parens.path, "/Users/tester/repo/src/App.tsx");

        let keep_mid_parens =
            editor_open_request_with_home("~/Desktop/Screenshot (1).png", "/tmp", Some(home), true)
                .expect("filename with parens");
        assert_eq!(
            keep_mid_parens.path,
            "/Users/tester/Desktop/Screenshot (1).png"
        );

        let file_uri = editor_open_request_with_home(
            "file:///Users/tester/Documents/my%20file.md#L10-L20",
            "/tmp",
            Some(home),
            true,
        )
        .expect("file uri");
        assert_eq!(file_uri.path, "/Users/tester/Documents/my file.md");

        assert!(editor_open_request_with_home(
            "file://remote.example/etc/passwd",
            "/tmp",
            Some(home),
            true
        )
        .is_err());
    }

    #[test]
    fn resolve_existing_checks_disk_and_handles_tilde_and_locations() {
        let dir =
            std::env::temp_dir().join(format!("sparkmux-open-path-test-{}", std::process::id()));
        let docs = dir.join("Documents");
        std::fs::create_dir_all(&docs).expect("create temp docs");
        let file = docs.join("file.md");
        std::fs::write(&file, "# hi\n").expect("write temp file");

        let cwd = dir.to_string_lossy().into_owned();
        assert_eq!(
            resolve_existing_with_home("~/Documents/file.md", &cwd, Some(&dir)),
            Some(file.to_string_lossy().into_owned())
        );
        assert_eq!(
            resolve_existing_with_home("~/Documents/file.md:12:3", &cwd, Some(&dir)),
            Some(file.to_string_lossy().into_owned())
        );
        assert_eq!(
            resolve_existing_with_home("Documents/file.md#L1-L5", &cwd, Some(&dir)),
            Some(file.to_string_lossy().into_owned())
        );
        assert_eq!(
            resolve_existing_with_home("~/Documents/missing.md", &cwd, Some(&dir)),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_ascii_utf8_paths_near_byte_7_do_not_panic() {
        let home = Path::new("/Users/tester");

        // Multi-byte UTF-8 characters spanning byte index 7 used to panic in `is_file_uri`
        // when slicing `&raw[..7]` across a non-char boundary (issue #67).
        for candidate in [
            "~/foo/─bar.md",
            "docs/日本語.md",
            "src/a/é.ts",
            "📁/notes/todo.md",
            "a/b/c/🚀/file.txt:12:4",
            "file://localhost/tmp/日本語.md",
            "FILE:///tmp/test.md",
        ] {
            let res = editor_open_request_with_home(candidate, "/tmp", Some(home), true);
            assert!(res.is_ok(), "unexpected error for {candidate:?}: {res:?}");
        }

        let dir =
            std::env::temp_dir().join(format!("sparkmux-open-path-utf8-{}", std::process::id()));
        let sub = dir.join("foo");
        std::fs::create_dir_all(&sub).expect("create temp dir");
        let unicode_file = sub.join("─bar.md");
        std::fs::write(&unicode_file, "ok\n").expect("write unicode file");

        let cwd = dir.to_string_lossy().into_owned();
        let resolved = resolve_existing_paths(
            vec!["foo/─bar.md".to_string(), "docs/日本語.md".to_string()],
            cwd,
        );
        assert_eq!(
            resolved[0],
            Some(unicode_file.to_string_lossy().into_owned())
        );
        assert_eq!(resolved[1], None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
