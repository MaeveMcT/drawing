use std::path::PathBuf;

use raylib::math::Rectangle;
use serde::{Deserialize, Serialize};
use url::Url;

/// The canvas stores the target and its geometry, not an open browser or player.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Card {
    pub rect: Rectangle,
    pub target: CardTarget,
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
            _ => "LINKED FILE",
        }
    }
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
