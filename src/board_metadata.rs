use raylib::math::Rectangle;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BoardMetadata {
    pub title: String,
    pub purpose: String,
    pub links: Vec<BoardLink>,
    pub regions: Vec<Region>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BoardLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region {
    pub name: String,
    #[serde(default)]
    pub summary: String,
    pub bounds: Rectangle,
}

impl BoardMetadata {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        let valid = |s: &str, max| s.len() <= max && !s.contains('\0');
        if !valid(&self.title, 256) || !valid(&self.purpose, 2048) {
            return Err("title and purpose must be at most 256 and 2048 bytes, with no NUL".into());
        }
        if self.links.len() > 16 || self.regions.len() > 32 {
            return Err("use at most 16 links and 32 regions".into());
        }
        for link in &self.links {
            if link.label.trim().is_empty()
                || !valid(&link.label, 128)
                || link.url.len() > 2048
                || crate::card::CardTarget::web_url(&link.url).is_none()
            {
                return Err("each link needs a label (up to 128 bytes) and an HTTP(S) URL (up to 2048 bytes)".into());
            }
        }
        let mut names = HashSet::new();
        for region in &self.regions {
            let Rectangle {
                x,
                y,
                width,
                height,
            } = region.bounds;
            if region.name.trim().is_empty()
                || !valid(&region.name, 128)
                || !names.insert(&region.name)
                || !valid(&region.summary, 512)
                || !(width > 0. && height > 0.)
                || ![x, y, x + width, y + height]
                    .into_iter()
                    .all(|v| v.abs() <= 1.0e7)
            {
                return Err("regions need unique names (up to 128 bytes), summaries up to 512 bytes, and positive bounds within ±10,000,000".into());
            }
        }
        Ok(())
    }
}
