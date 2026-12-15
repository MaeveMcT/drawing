use super::{card, State, ThingKey};
use raylib::prelude::*;
use std::path::Path;

#[cfg(target_os = "macos")]
#[path = "browser_mac.rs"]
mod native;
#[cfg(target_os = "windows")]
#[path = "browser_windows.rs"]
mod native;

pub(super) enum Source<'a> {
    #[cfg(target_os = "macos")]
    Web(&'a str),
    Html(&'a Path),
}

struct Page {
    key: ThingKey,
    browser: native::Browser,
}

#[derive(Default)]
pub(super) struct Browsers(Vec<Page>);

impl Browsers {
    pub fn close(&mut self, key: ThingKey) -> bool {
        self.0.retain(|p| !p.browser.closed());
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
        let browser = native::Browser::open(source, rl)?;
        self.0.push(Page { key, browser });
        Ok(())
    }

    pub fn reload(&mut self, key: ThingKey) -> Result<(), &'static str> {
        self.0
            .iter_mut()
            .find(|p| p.key == key && !p.browser.closed())
            .ok_or("Double-click the HTML card to open its preview first")?
            .browser
            .reload()
    }

    pub fn position(&mut self, state: &State, rl: &mut RaylibHandle, hidden: bool) {
        let screen = Vector2::new(rl.get_screen_width() as f32, rl.get_screen_height() as f32);
        self.0.retain_mut(|page| {
            let Some(card) = card(state, page.key) else {
                return false;
            };
            let rect = card.rect;
            let anchor =
                rl.get_world_to_screen2D(Vector2::new(rect.x, rect.y + rect.height), state.camera);
            let width = rect.width * state.camera.zoom;
            let frame = (!hidden).then(|| frame(anchor, width, screen)).flatten();
            page.browser.position(rl, frame)
        });
    }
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
