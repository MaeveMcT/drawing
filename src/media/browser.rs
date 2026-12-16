use super::{card, State, ThingKey};
use raylib::prelude::*;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
#[path = "browser_mac.rs"]
mod native;
#[cfg(target_os = "windows")]
#[path = "browser_windows.rs"]
mod native;

pub(super) enum Source<'a> {
    Web(&'a str),
    Html(&'a Path),
}

struct Page {
    key: ThingKey,
    browser: native::Browser,
    approved_file: Option<PathBuf>,
    visible: bool,
}

#[derive(Default)]
pub(super) struct Browsers(Vec<Page>);

impl Browsers {
    pub fn visible(&self) -> bool {
        self.0.iter().any(|page| page.visible)
    }

    pub fn contains(&self, key: ThingKey) -> bool {
        self.0.iter().any(|page| page.key == key)
    }

    pub fn close(&mut self, key: ThingKey) -> bool {
        let len = self.0.len();
        self.0.retain(|p| p.key != key);
        self.0.len() != len
    }

    pub fn open(
        &mut self,
        key: ThingKey,
        source: Source<'_>,
        rl: &mut RaylibHandle,
    ) -> Result<(), &'static str> {
        let approved_file = match source {
            Source::Html(path) => Some(path.to_owned()),
            Source::Web(_) => None,
        };
        let browser = native::Browser::open(source, rl)?;
        self.0.push(Page {
            key,
            browser,
            approved_file,
            visible: false,
        });
        Ok(())
    }

    pub fn take_escape(&mut self, key: ThingKey) -> bool {
        self.0
            .iter_mut()
            .find(|p| p.key == key)
            .is_some_and(|p| p.browser.take_escape())
    }

    pub fn reload(&mut self, key: ThingKey, path: &Path) -> Result<(), &'static str> {
        let page = self
            .0
            .iter_mut()
            .find(|p| p.key == key)
            .ok_or("Double-click the HTML card to open its preview first")?;
        if page.approved_file.as_deref() != Some(crate::card::resolve_html(path)?.as_path()) {
            return Err("The HTML link changed. Close and reopen the preview to approve it again");
        }
        page.browser.reload()
    }

    pub fn position(
        &mut self,
        state: &State,
        rl: &mut RaylibHandle,
        hidden: bool,
        moving: Option<Vector2>,
        fullscreen: Option<ThingKey>,
    ) {
        let screen = Vector2::new(rl.get_screen_width() as f32, rl.get_screen_height() as f32);
        self.0.retain_mut(|page| {
            let Some(card) = card(state, page.key) else {
                return false;
            };
            let offset = moving
                .filter(|_| state.selected_things.contains(&page.key))
                .unwrap_or_default();
            let screen_at =
                |x, y| rl.get_world_to_screen2D(Vector2::new(x, y) + offset, state.camera);
            let width = card.rect.width * state.camera.zoom;
            let (bounds, scale) = if hidden || fullscreen.is_some_and(|key| key != page.key) {
                (None, 1.)
            } else if fullscreen.is_some() {
                (
                    Some(Rectangle::new(
                        0.,
                        super::RETURN_BAR,
                        screen.x,
                        (screen.y - super::RETURN_BAR).max(1.),
                    )),
                    1.,
                )
            } else if state.camera.rotation != 0. {
                (None, 1.)
            } else if let Some(body) = card.preview_rect() {
                let scale = width / crate::card::Card::PREVIEW_WIDTH;
                let origin = screen_at(body.x, body.y);
                let bounds = inline_frame(
                    origin,
                    body.width * state.camera.zoom,
                    body.height * state.camera.zoom,
                    screen,
                );
                (bounds, scale.clamp(0.25, 5.))
            } else {
                let r = card.rect;
                (frame(screen_at(r.x, r.y + r.height), width, screen), 1.)
            };
            page.visible = bounds.is_some();
            let fit = page.approved_file.is_some()
                && fullscreen.is_none()
                && card.preview_rect().is_some();
            page.browser.position(rl, bounds, scale, fit, fullscreen == Some(page.key))
        });
    }
}

// Let the parent window clip partial views. Clamping the origin or width would
// detach a page from its notes or change its responsive layout while panning.
fn inline_frame(at: Vector2, w: f32, h: f32, screen: Vector2) -> Option<Rectangle> {
    ((96.0..=8192.).contains(&w)
        && (60.0..=8192.).contains(&h)
        && at.x + w > 0.
        && at.y + h > 0.
        && at.x < screen.x
        && at.y < screen.y)
        .then(|| Rectangle::new(at.x.round(), at.y.round(), w.round(), h.round()))
}

#[test]
fn inline_views_stay_attached_and_do_not_reflow_at_window_edges() {
    let screen = Vector2::new(900., 700.);
    let at = Vector2::new(-200., 600.);
    assert_eq!(
        inline_frame(at, 632., 400., screen),
        Some(Rectangle::new(-200., 600., 632., 400.))
    );
    assert!(inline_frame(at, 120., 80., screen).is_none());
    assert!(inline_frame(Vector2::zero(), 40., 30., screen).is_none());
}

// Leave the card itself exposed for dragging, resizing and toggling the view.
fn frame(anchor: Vector2, width: f32, screen: Vector2) -> Option<Rectangle> {
    if width < 64.
        || anchor.x + width <= 0.
        || anchor.x >= screen.x
        || anchor.y < 0.
        || anchor.y >= screen.y
    {
        return None;
    }
    let w = width.clamp(460., 1000.).min(screen.x - 16.);
    let h = (w * 0.7).min(screen.y - anchor.y - 12.);
    if w < 240. || h < 140. {
        return None;
    }
    Some(Rectangle::new(
        anchor.x.clamp(8., screen.x - w - 8.).floor(),
        anchor.y.floor() + 4.,
        w.floor(),
        h.floor(),
    ))
}

#[test]
fn panels_follow_visible_cards_without_spilling_outside_the_window() {
    let screen = Vector2::new(900., 700.);
    assert!(frame(Vector2::new(901., 10.), 200., screen).is_none());
    assert!(frame(Vector2::new(40., 10.), 30., screen).is_none());
    let r = frame(Vector2::new(700., 400.), 250., screen).unwrap();
    assert!(r.x + r.width <= screen.x && r.y + r.height <= screen.y && r.y > 400.);
}
