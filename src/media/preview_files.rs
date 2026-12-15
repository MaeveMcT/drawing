use percent_encoding::percent_decode_str;
use std::path::{Path, PathBuf};

/// Resolve a URL path inside the preview directory. Decode one segment at a
/// time so encoded separators, Windows drive names and alternate streams
/// cannot change how the path is rooted. Resolve links before reading.
pub(super) fn asset_path(root: &Path, path: &str) -> Option<PathBuf> {
    let mut file = root.to_path_buf();
    for segment in path.strip_prefix('/')?.split('/') {
        let segment = percent_decode_str(segment).decode_utf8().ok()?;
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains(['/', '\\', ':', '\0'])
        {
            return None;
        }
        file.push(segment.as_ref());
    }
    let file = file.canonicalize().ok()?;
    (file.starts_with(root) && file.is_file()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn resolves_encoded_assets_only_inside_the_preview_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("page");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let css = root.join("site style.css");
        fs::write(&css, "body {}").unwrap();
        fs::write(dir.path().join("outside.txt"), "private").unwrap();
        assert_eq!(asset_path(&root, "/site%20style.css"), Some(css));
        for denied in [
            "/../outside.txt",
            "/%2e%2e/outside.txt",
            "/..%5coutside.txt",
            "/..%2foutside.txt",
            "/C%3A/file",
            "/site%20style.css:stream",
            "/missing",
            "/",
        ] {
            assert_eq!(asset_path(&root, denied), None, "{denied}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("outside.txt"), root.join("link")).unwrap();
            assert_eq!(asset_path(&root, "/link"), None);
        }
    }
}
