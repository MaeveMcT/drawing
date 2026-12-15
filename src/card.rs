use std::path::{Path, PathBuf};

use raylib::math::Rectangle;
use serde::{Deserialize, Serialize};
use url::Url;

/// The canvas stores the target and its geometry, not an open browser or player.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Card {
    pub rect: Rectangle,
    pub target: CardTarget,
}

impl Card {
    pub const PREVIEW_WIDTH: f32 = 640.;
    pub const PREVIEW_HEIGHT: f32 = 480.;

    pub fn fullscreen_button(&self) -> Option<Rectangle> {
        self.preview_rect()?;
        let s = self.rect.width / Self::PREVIEW_WIDTH;
        Some(Rectangle::new(self.rect.x + self.rect.width - 128. * s,
            self.rect.y + 12. * s, 116. * s, 40. * s))
    }

    // Old file cards and pasted bookmarks are short. Keep their compact geometry
    // and below-card preview; full-size cards reserve space for notes around them.
    pub fn preview_rect(&self) -> Option<Rectangle> {
        let r = self.rect;
        if !(matches!(self.target, CardTarget::Web(_)) || self.target.html_path().is_some())
            || r.height < r.width * 0.5
        {
            return None;
        }
        let unit = r.width / Self::PREVIEW_WIDTH;
        Some(Rectangle::new(r.x + 4. * unit, r.y + 64. * unit,
            r.width - 8. * unit, r.height - 80. * unit))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) enum CardTarget {
    Web(String),
    File(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaKind {
    Audio,
    Video,
}

impl CardTarget {
    pub fn from_text(text: &str) -> Option<Self> {
        let text = text.trim();
        Self::web_url(text)?;
        Some(Self::Web(text.into()))
    }

    /// Re-check even for saved cards: a document can be edited by hand.
    pub fn web_url(text: &str) -> Option<Url> {
        let (scheme, address) = text.split_once("://")?;
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            || address.is_empty()
            || address.starts_with(['/', '\\'])
            || text.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return None;
        }
        let url = Url::parse(text).ok()?;
        url.host_str()?;
        Some(url)
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Web(url) => url,
            Self::File(path) => path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Linked file"),
        }
    }

    pub fn plain_text(&self) -> Option<&str> {
        match self {
            Self::Web(url) => Some(url),
            Self::File(path) => path.to_str(),
        }
    }

    pub fn html_path(&self) -> Option<&Path> {
        let Self::File(path) = self else { return None };
        is_html(path).then_some(path)
    }

    pub fn media_kind(&self) -> Option<MediaKind> {
        let Self::File(path) = self else { return None };
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "aiff" | "aif" => {
                Some(MediaKind::Audio)
            }
            "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" | "mpeg" | "mpg" => {
                Some(MediaKind::Video)
            }
            _ => None,
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match (self, self.media_kind()) {
            (_, Some(MediaKind::Audio)) => "AUDIO",
            (_, Some(MediaKind::Video)) => "VIDEO",
            (Self::Web(_), _) => "WEB LINK",
            (Self::File(path), _)
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) =>
            {
                "PDF"
            }
            _ if self.html_path().is_some() => "HTML FILE",
            _ => "LINKED FILE",
        }
    }
}

fn is_html(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

/// Check again at activation; a saved path is not proof that a file still exists.
pub(crate) fn resolve_html(path: &Path) -> Result<PathBuf, &'static str> {
    if !path.is_absolute() || !is_html(path) {
        return Err("HTML previews require an absolute .html or .htm path");
    }
    let path = path.canonicalize().map_err(|_| "Linked HTML file could not be found")?;
    if !path.is_file() || !is_html(&path) {
        return Err("The link must point to an HTML file");
    }
    if path.parent().and_then(Path::parent).is_none() {
        return Err("Move the HTML file into a folder before previewing it");
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_standalone_web_urls_become_links() {
        assert_eq!(
            CardTarget::from_text(" https://example.org/a?q=b\n"),
            Some(CardTarget::Web("https://example.org/a?q=b".into()))
        );
        for text in [
            "See https://example.org",
            "https://example.org a",
            "https://",
            "https:///wrong",
            "file:///tmp/a",
            "javascript:alert(1)",
        ] {
            assert!(CardTarget::from_text(text).is_none(), "{text}");
        }
    }
}
