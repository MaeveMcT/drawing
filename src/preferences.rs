use std::path::PathBuf;

/// Personal settings live outside the drawing and its project directory.
pub(crate) fn user_file(name: &str) -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(name))
}
