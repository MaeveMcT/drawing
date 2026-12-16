//! Session-only player. A media card's saved geometry and source stay in the drawing.
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod browser;
mod native;
#[cfg(any(target_os = "windows", test))]
mod preview_files;

use std::time::{Duration, Instant};

use raylib::prelude::*;

use crate::geometry::rrect;
#[cfg(test)]
use crate::geometry::rvec2;

use crate::{
    canvas::thing_at,
    card::{Card, CardTarget, MediaKind},
    document::{Renderable, Text, ThingKey},
    state::State,
};
use native::{Clock, Player, Status};

pub(crate) const AVAILABLE: bool = native::AVAILABLE;
pub(crate) const RETURN_BAR: f32 = 40.;
pub(crate) const HTML_PREVIEW_AVAILABLE: bool =
    cfg!(any(target_os = "macos", target_os = "windows"));
const FRAME_BYTES: usize = 1280 * 720 * 4;

pub(crate) struct Controls {
    pub play: Rectangle,
    pub seek: Rectangle,
    pub picture: Rectangle,
    pub scale: f32,
}

impl Controls {
    pub fn new(rect: Rectangle) -> Self {
        let s = (rect.width / 320.).min(rect.height / 93.);
        let left = rect.x + 12. * s;
        let top = rect.y + rect.height - 34. * s;
        Self {
            play: rrect(left, top, 46. * s, 24. * s),
            seek: rrect(left + 54. * s, top, rect.width - 78. * s, 24. * s),
            picture: rrect(
                left,
                rect.y + 54. * s,
                rect.width - 24. * s,
                (top - rect.y - 59. * s).max(0.),
            ),
            scale: s,
        }
    }

    fn seek_fraction(&self, position: Vector2) -> f64 {
        f64::from(((position.x - self.seek.x) / self.seek.width).clamp(0., 1.))
    }
}

pub(crate) struct MediaView<'a> {
    pub key: ThingKey,
    pub texture: Option<&'a Texture2D>,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub message: Option<&'static str>,
}

struct Session {
    key: ThingKey,
    player: Player,
    texture: Option<Texture2D>,
    pixels: Vec<u8>,
    clock: Clock,
    playing: bool,
    seek_target: Option<f64>,
    refresh_until: Instant,
}

impl Session {
    fn play(&mut self, playing: bool) {
        self.playing = playing;
        self.player.play(playing);
    }

    fn seek(&mut self, position: f64) {
        self.clock.position = position;
        self.seek_target = Some(position);
        self.player.seek(position);
        self.refresh_until = Instant::now() + Duration::from_secs(1);
    }

    fn toggle(&mut self) {
        if !self.playing && self.clock.duration > 0. && self.clock.position >= self.clock.duration {
            self.seek(0.);
        }
        self.play(!self.playing);
    }
}

enum Gesture {
    Fullscreen(ThingKey),
    Play(ThingKey),
    Seek {
        key: ThingKey,
        fraction: f64,
        resume: bool,
    },
}

#[derive(Default)]
pub(crate) struct Media {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    browsers: browser::Browsers,
    session: Option<Session>,
    gesture: Option<Gesture>,
    expand_request: Option<ThingKey>,
    fullscreen: Option<ThingKey>,
}

fn card(state: &State, key: ThingKey) -> Option<&Card> {
    match &state.drawing.thing(key)?.kind {
        Renderable::Card(card) => Some(card),
        _ => None,
    }
}

impl Media {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// True when the target is handled inline on this platform.
    pub fn activate(
        &mut self,
        state: &State,
        key: ThingKey,
        _rl: &mut RaylibHandle,
    ) -> Result<bool, &'static str> {
        let Some(card) = card(state, key) else {
            return Ok(false);
        };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let CardTarget::Web(url) = &card.target {
            if !self.browsers.close(key) {
                self.browsers.open(key, browser::Source::Web(url), _rl)?;
            }
            return Ok(true);
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(path) = card.target.html_path() {
            if !self.browsers.close(key) {
                let file = crate::card::resolve_html(path)?;
                let root = file.parent().ok_or("Invalid HTML folder")?;
                let confirmed = rfd::MessageDialog::new()
                    .set_title("Open HTML preview?")
                    .set_description(format!(
                        "This runs scripts and grants access to the folder below. While open, Live Board can reload the page including updated scripts. Only approve trusted projects.\n\nPage: {}\nFolder: {}",
                        path.display(), root.display(),
                    ))
                    .set_buttons(rfd::MessageButtons::OkCancel)
                    .show();
                if confirmed == rfd::MessageDialogResult::Ok {
                    self.browsers.open(key, browser::Source::Html(&file), _rl)?;
                }
            }
            return Ok(true);
        }
        self.activate_player(card, key)
    }

    pub fn reload_html(&mut self, state: &State) -> Result<(), &'static str> {
        let &[key] = state.selected_things.as_slice() else {
            return Err("Select one HTML card to reload");
        };
        self.reload_html_card(state, key)
    }

    pub fn reload_html_card(&mut self, state: &State, key: ThingKey) -> Result<(), &'static str> {
        let _path = state.card_target(key).and_then(CardTarget::html_path)
            .ok_or("Select one HTML card to reload")?;
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        return self.browsers.reload(key, _path);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        Err("HTML previews are available on macOS and Windows")
    }

    fn activate_player(&mut self, card: &Card, key: ThingKey) -> Result<bool, &'static str> {
        let (Some(kind), CardTarget::File(path)) = (card.target.media_kind(), &card.target) else {
            return Ok(false);
        };
        if !AVAILABLE {
            return Ok(false);
        }
        if let Some(session) = self
            .session
            .as_mut()
            .filter(|session| session.key == key && session.clock.status != Status::Failed)
        {
            session.toggle();
            return Ok(true);
        }
        if !path.is_absolute() || !path.is_file() {
            return Err("Linked media could not be found");
        }
        let video = kind == MediaKind::Video;
        let player = Player::open(path, video).ok_or("Could not start the inline player")?;
        let clock = player.clock();
        // Stop any other player before this one can produce audio.
        self.session = None;
        self.gesture = None;
        player.play(true);
        self.session = Some(Session {
            key,
            player,
            clock,
            texture: None,
            pixels: if video {
                vec![0; FRAME_BYTES]
            } else {
                Vec::new()
            },
            playing: true,
            seek_target: None,
            refresh_until: Instant::now() + Duration::from_secs(1),
        });
        Ok(true)
    }

    pub fn fullscreen(&self) -> bool {
        self.fullscreen.is_some()
    }

    pub fn preview_status(&self, key: ThingKey) -> &'static str {
        if self.fullscreen == Some(key) {
            return "fullscreen";
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if self.browsers.contains(key) {
            return "open";
        }
        "closed"
    }

    pub fn take_preview_escape(&mut self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(key) = self.fullscreen {
            return self.browsers.take_escape(key);
        }
        false
    }

    pub fn restore(&mut self) {
        self.fullscreen = None;
    }

    pub fn expand_requested(&mut self, state: &State, rl: &mut RaylibHandle) -> Result<(), &'static str> {
        let Some(key) = self.expand_request.take() else { return Ok(()) };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            if !self.browsers.contains(key) {
                self.activate(state, key, rl)?;
            }
            if self.browsers.contains(key) {
                self.fullscreen = Some(key);
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = (state, rl, key);
        Ok(())
    }

    pub fn pointer(
        &mut self,
        state: &State,
        position: Vector2,
        canvas_press: bool,
        held: bool,
        measure_text: &impl Fn(&Text) -> Vector2,
    ) -> (bool, Result<(), &'static str>) {
        if let Some(gesture) = self.gesture.take() {
            let result = match gesture {
                Gesture::Fullscreen(key) => {
                    if held {
                        self.gesture = Some(Gesture::Fullscreen(key));
                    } else if card(state, key).and_then(Card::fullscreen_button)
                        .is_some_and(|button| button.check_collision_point_rec(position)) {
                        self.expand_request = Some(key);
                    }
                    Ok(())
                }
                Gesture::Play(key) if held => {
                    self.gesture = Some(Gesture::Play(key));
                    Ok(())
                }
                Gesture::Play(key) => {
                    if let Some(card) = card(state, key).filter(|card| {
                        Controls::new(card.rect)
                            .play
                            .check_collision_point_rec(position)
                    }) {
                        self.activate_player(card, key).map(|_| ())
                    } else {
                        Ok(())
                    }
                }
                Gesture::Seek { key, resume, .. } => {
                    if let (Some(card), Some(session)) = (card(state, key), &mut self.session) {
                        let fraction = Controls::new(card.rect).seek_fraction(position);
                        if held {
                            self.gesture = Some(Gesture::Seek {
                                key,
                                fraction,
                                resume,
                            });
                        } else {
                            session.seek(fraction * session.clock.duration);
                            session.play(resume && fraction < 1.);
                        }
                    }
                    Ok(())
                }
            };
            return (true, result);
        }
        if !canvas_press {
            return (false, Ok(()));
        }

        let in_controls = |key| {
            card(state, key).is_some_and(|card| {
                let controls = Controls::new(card.rect);
                controls.play.check_collision_point_rec(position)
                    || controls.seek.check_collision_point_rec(position)
            })
        };
        let key = self
            .session
            .as_ref()
            .map(|session| session.key)
            .filter(|&key| in_controls(key))
            .or_else(|| thing_at(state, position, measure_text).map(|(key, _)| key));
        let Some((key, card)) = key.and_then(|key| Some((key, card(state, key)?))) else {
            return (false, Ok(()));
        };
        if HTML_PREVIEW_AVAILABLE && !state.is_recording_inputs && card.fullscreen_button()
            .is_some_and(|button| button.check_collision_point_rec(position)) {
            self.gesture = Some(Gesture::Fullscreen(key));
            return (true, Ok(()));
        }
        if !AVAILABLE || card.target.media_kind().is_none() {
            return (false, Ok(()));
        }

        let controls = Controls::new(card.rect);
        if controls.play.check_collision_point_rec(position) {
            self.gesture = Some(Gesture::Play(key));
        } else if controls.seek.check_collision_point_rec(position) {
            let Some(session) = self
                .session
                .as_mut()
                .filter(|session| session.key == key && session.clock.duration > 0.)
            else {
                return (false, Ok(()));
            };
            let resume = session.playing;
            session.play(false);
            self.gesture = Some(Gesture::Seek {
                key,
                fraction: controls.seek_fraction(position),
                resume,
            });
        }
        (self.gesture.is_some(), Ok(()))
    }

    pub fn tick(
        &mut self,
        state: &State,
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
        _hide_web: bool,
        _moving: Option<Vector2>,
    ) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            self.browsers.position(state, rl, _hide_web || rl.is_window_minimized(), _moving, self.fullscreen);
            self.fullscreen = self.fullscreen.filter(|&key| self.browsers.contains(key));
        }
        let Some(session) = &mut self.session else {
            return;
        };
        if card(state, session.key).is_none() {
            self.session = None;
            self.gesture = None;
            return;
        }
        session.clock = session.player.clock();
        if let Some(position) = session.seek_target {
            if (session.clock.position - position).abs() < 0.07
                || Instant::now() >= session.refresh_until
            {
                session.seek_target = None;
            } else {
                session.clock.position = position;
            }
        }
        let ended = session.seek_target.is_none()
            && session.clock.duration > 0.
            && session.clock.position >= session.clock.duration;
        if session.playing && (session.clock.status == Status::Failed || ended) {
            session.play(false);
        }
        if session.pixels.is_empty() {
            return;
        }
        if let Some((w, h)) = session.player.copy_frame(&mut session.pixels) {
            if session
                .texture
                .as_ref()
                .is_none_or(|texture| (texture.width(), texture.height()) != (w, h))
            {
                let image = Image::gen_image_color(w, h, Color::BLACK);
                session.texture = rl.load_texture_from_image(thread, &image).ok();
                if let Some(texture) = &session.texture {
                    texture.set_texture_filter(thread, TextureFilter::TEXTURE_FILTER_BILINEAR);
                }
            }
            if let Some(texture) = &mut session.texture {
                let _ = texture.update_texture(&session.pixels[..(w as usize * h as usize * 4)]);
            }
        }
    }

    pub fn visible_preview(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        return self.browsers.visible();
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        false
    }

    pub fn needs_frames(&self) -> bool {
        self.visible_preview() || self.session
            .as_ref()
            .is_some_and(|session| session.playing || Instant::now() < session.refresh_until)
    }

    pub fn view(&self) -> Option<MediaView<'_>> {
        let session = self.session.as_ref()?;
        let position = match self.gesture {
            Some(Gesture::Seek { fraction, .. }) => fraction * session.clock.duration,
            _ => session.clock.position,
        };
        let message = match session.clock.status {
            Status::Loading => Some("Loading media…"),
            Status::Failed => Some("Cannot play inline; try Open Link or File"),
            Status::Ready => None,
        };
        Some(MediaView {
            key: session.key,
            texture: session.texture.as_ref(),
            playing: session.playing,
            position,
            duration: session.clock.duration,
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn fullscreen_requires_a_complete_header_click_and_preserves_card_geometry() {
        let mut state = State::default();
        let card = crate::canvas::preview_at(&state, rvec2(10., 20.), CardTarget::File("page.html".into()));
        let button = card.fullscreen_button().unwrap();
        let at = rvec2(button.x + 2., button.y + 2.);
        let key = state.drawing.add_thing_with_undo(crate::document::Thing {
            kind: Renderable::Card(card.clone()),
        });
        let mut media = Media::default();
        let measure = |_: &Text| Vector2::zero();
        assert!(media.pointer(&state, at, true, true, &measure).0);
        assert!(media.pointer(&state, Vector2::zero(), false, false, &measure).0);
        assert!(media.expand_request.is_none());
        assert!(media.pointer(&state, at, true, true, &measure).0);
        assert!(media.pointer(&state, at, false, false, &measure).0);
        assert_eq!(media.expand_request, Some(key));
        assert_eq!(media.preview_status(key), "closed");
        media.fullscreen = media.expand_request.take();
        assert_eq!(media.preview_status(key), "fullscreen");
        media.restore();
        assert!(!media.fullscreen());
        assert_eq!(super::card(&state, key), Some(&card));
    }

    #[test]
    fn media_controls_share_the_card_geometry_and_clamp_seeks() {
        let rect = rrect(10., 20., 160., 121.);
        let controls = Controls::new(rect);
        assert!(rect.check_collision_recs(controls.picture));
        assert!(!controls.play.check_collision_recs(controls.seek));
        assert_eq!(controls.seek_fraction(rvec2(-100., 0.)), 0.);
        assert_eq!(controls.seek_fraction(rvec2(1000., 0.)), 1.);
        assert_eq!(
            controls.seek_fraction(rvec2(controls.seek.x + controls.seek.width / 2., 0.)),
            0.5
        );
    }
}
