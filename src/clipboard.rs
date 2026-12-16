use std::{
    borrow::Cow,
    hash::{DefaultHasher, Hash, Hasher},
    io::Cursor,
    path::{Path, PathBuf},
};

use arboard::{Clipboard, ImageData};
use image::{DynamicImage, ImageFormat, RgbaImage};
use log::error;

use crate::{
    canvas::{ObjectCopy, Paste},
    card::CardTarget,
    document::Renderable,
};

enum SavedClipboardContents {
    Files(Vec<PathBuf>),
    Image {
        width: usize,
        height: usize,
        bytes: Vec<u8>,
    },
    Text(String),
    Empty,
}

/// Keeps deterministic clipboard setup scoped to a replay test and restores the user's clipboard
/// once the application exits.
pub struct TestClipboardGuard {
    clipboard: Clipboard,
    previous: SavedClipboardContents,
}

impl Drop for TestClipboardGuard {
    fn drop(&mut self) {
        let result = match &self.previous {
            SavedClipboardContents::Files(paths) => self.clipboard.set().file_list(paths),
            SavedClipboardContents::Image {
                width,
                height,
                bytes,
            } => self.clipboard.set_image(ImageData {
                width: *width,
                height: *height,
                bytes: Cow::Borrowed(bytes),
            }),
            SavedClipboardContents::Text(text) => self.clipboard.set_text(text),
            SavedClipboardContents::Empty => self.clipboard.clear(),
        };
        if let Err(error) = result {
            error!("Could not restore clipboard after replay test: {error}");
        }
    }
}

fn test_clipboard_guard() -> Result<TestClipboardGuard, String> {
    let mut clipboard = Clipboard::new().map_err(|error| error.to_string())?;
    let previous = if let Ok(paths) = clipboard.get().file_list() {
        SavedClipboardContents::Files(paths)
    } else {
        match clipboard.get_image() {
            Ok(image) => SavedClipboardContents::Image {
                width: image.width,
                height: image.height,
                bytes: image.bytes.into_owned(),
            },
            Err(_) => match clipboard.get_text() {
                Ok(text) => SavedClipboardContents::Text(text),
                Err(_) => SavedClipboardContents::Empty,
            },
        }
    };
    Ok(TestClipboardGuard {
        clipboard,
        previous,
    })
}

pub fn set_clipboard_image_for_test(path: &Path) -> Result<TestClipboardGuard, String> {
    let mut guard = test_clipboard_guard()?;
    let image = image::ImageReader::open(path)
        .map_err(|error| error.to_string())?
        .decode()
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let (width, height) = image.dimensions();
    guard
        .clipboard
        .set_image(ImageData {
            width: width as usize,
            height: height as usize,
            bytes: Cow::Owned(image.into_raw()),
        })
        .map_err(|error| error.to_string())?;
    Ok(guard)
}

pub fn set_clipboard_text_for_test(path: &Path) -> Result<TestClipboardGuard, String> {
    let mut guard = test_clipboard_guard()?;
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    guard
        .clipboard
        .set_text(text)
        .map_err(|error| error.to_string())?;
    Ok(guard)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "temporarily replaces the system clipboard; run serially"]
fn mac_pasteboard_distinguishes_external_text_and_finder_files() {
    use crate::{canvas::Canvas, state::State};
    let mut guard = test_clipboard_guard().unwrap();
    let mut board = BoardClipboard::default();
    let mut state = State::default();
    Canvas::default().paste(
        &mut state,
        raylib::prelude::Vector2::zero(),
        Paste::Text("API".into()),
    );
    board
        .copy(ObjectCopy::from_selection(&state).unwrap(), false)
        .unwrap();
    assert!(matches!(
        board.read().unwrap().items.as_slice(),
        [Paste::Objects(_)]
    ));
    guard.clipboard.set_text("API").unwrap();
    assert!(matches!(board.read().unwrap().items.as_slice(),[Paste::Text(t)] if t=="API"));
    let path = Path::new("tests/clipboard_groups/clipboard.png")
        .canonicalize()
        .unwrap();
    guard.clipboard.set().file_list(&[path]).unwrap();
    assert!(matches!(
        board.read().unwrap().items.as_slice(),
        [Paste::Image {
            width: 64,
            height: 40,
            ..
        }]
    ));
}

#[test]
fn isolated_clipboard_preserves_objects_until_replaced_with_text() {
    use crate::{canvas::Canvas, state::State};
    use raylib::prelude::Vector2;

    let mut board = BoardClipboard::isolated(None);
    assert!(board.read().is_err());
    let mut state = State::default();
    Canvas::default().paste(&mut state, Vector2::zero(), Paste::Text("label".into()));
    board
        .copy(ObjectCopy::from_selection(&state).unwrap(), true)
        .unwrap();
    assert!(matches!(
        board.read().unwrap().items.as_slice(),
        [Paste::Objects(_)]
    ));
    assert_eq!(board.text().unwrap(), "label");
    board.copy_text("new\0 text", true).unwrap();
    assert!(
        matches!(board.read().unwrap().items.as_slice(), [Paste::Text(text)] if text == "new text")
    );
    assert!(board.native.is_none() && board.replay_guard.is_none());
}

#[test]
fn file_list_keeps_images_and_linked_files_in_order_and_reports_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let paths =
        ["first.png", "voice.MP3", "missing.txt", "last.jpg"].map(|name| dir.path().join(name));
    DynamicImage::new_rgb8(12, 9).save(&paths[0]).unwrap();
    std::fs::write(&paths[1], b"linked, not decoded").unwrap();
    DynamicImage::new_rgb8(15, 10).save(&paths[3]).unwrap();
    let batch = ClipboardItems::files(paths);
    assert_eq!(batch.skipped, 1);
    assert!(matches!(
        batch.items.as_slice(),
        [
            Paste::Image { width: 12, .. },
            Paste::Card(target @ CardTarget::File(path)),
            Paste::Image { width: 15, .. }
        ] if target.kind_label() == "AUDIO" && path.is_absolute()
    ));
}

#[test]
fn dropped_html_is_a_linked_card_at_the_pointer() {
    use crate::{canvas::Canvas, document::Renderable, state::State};
    use raylib::prelude::Vector2;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my page.HtM");
    std::fs::write(&path, "<!doctype html><script>window.loaded = true</script>").unwrap();
    let batch = ClipboardItems::files([path.clone()]);
    assert_eq!(batch.skipped, 0);
    let mut state = State::default();
    Canvas::default().paste_many(&mut state, Vector2::new(12., 34.), batch.items);
    let [key] = state.selected_things.as_slice() else {
        panic!("dropped card should be selected");
    };
    let Renderable::Card(card) = &state.drawing.thing(*key).unwrap().kind else {
        panic!("expected an HTML card");
    };
    assert_eq!((card.rect.x, card.rect.y), (12., 34.));
    assert_eq!(card.target.html_path(), Some(path.as_path()));
    assert_eq!(card.target.kind_label(), "HTML FILE");
    state.drawing.undo();
    assert_eq!(state.drawing.things().count(), 0);
}

#[test]
fn dropped_jpeg_becomes_a_portable_png() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("label.jpg");
    DynamicImage::new_rgb8(12, 9).save(&path).unwrap();
    let Paste::Image {
        width,
        height,
        png_data,
    } = dropped_image(&path).unwrap()
    else {
        panic!("expected image")
    };
    assert_eq!((width, height), (12, 9));
    assert_eq!(image::guess_format(&png_data).unwrap(), ImageFormat::Png);
}

pub(crate) fn embedded_image(image: DynamicImage) -> image::ImageResult<Paste> {
    let mut png_data = Vec::new();
    image.write_to(&mut Cursor::new(&mut png_data), ImageFormat::Png)?;
    Ok(Paste::Image {
        width: image.width(),
        height: image.height(),
        png_data,
    })
}

pub(crate) fn dropped_image(path: &Path) -> image::ImageResult<Paste> {
    let image = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?;
    embedded_image(image)
}

const UNAVAILABLE: &str = "Clipboard unavailable";
const UNSUPPORTED: &str = "No supported clipboard content";

/// Keep native data interoperable with other applications. Rich objects (style,
/// layout, strokes) live only in this session while the native content matches.
#[derive(PartialEq)]
enum Stamp {
    Text(String),
    Image(u64),
}
impl Stamp {
    fn image(image: &ImageData<'_>) -> Self {
        let mut h = DefaultHasher::new();
        (image.width, image.height, &image.bytes).hash(&mut h);
        Self::Image(h.finish())
    }
}

#[derive(Default)]
pub(crate) struct BoardClipboard {
    // Keep ownership alive on platforms where the clipboard is served by the app.
    native: Option<Clipboard>,
    local: Option<(Stamp, ObjectCopy)>,
    #[cfg(target_os = "macos")]
    generation: isize,
    replay_guard: Option<TestClipboardGuard>,
    // Some(None) means an isolated clipboard with no contents yet.
    memory: Option<Option<Paste>>,
}

pub(crate) struct ClipboardItems {
    pub items: Vec<Paste>,
    pub skipped: usize,
}
impl ClipboardItems {
    fn single(item: Paste) -> Self {
        Self {
            items: vec![item],
            skipped: 0,
        }
    }
    pub fn files(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut result = Self {
            items: Vec::new(),
            skipped: 0,
        };
        for path in paths {
            if path.is_file() {
                if let Ok(image) = dropped_image(&path) {
                    result.items.push(image);
                    continue;
                }
            }
            match std::path::absolute(path) {
                Ok(path) if path.to_str().is_some() && (path.is_file() || path.is_dir()) => {
                    result.items.push(Paste::Card(CardTarget::File(path)));
                }
                _ => result.skipped += 1,
            }
        }
        result
    }
}

fn selection_text(copy: &ObjectCopy) -> String {
    let text = copy
        .things
        .iter()
        .filter_map(|thing| match &thing.kind {
            Renderable::Text(text) => Some(text.content.as_str()),
            Renderable::Card(card) => card.target.plain_text(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        format!("Draw selection ({} objects)", copy.things.len())
    } else {
        text
    }
}

impl BoardClipboard {
    pub fn isolated(item: Option<Paste>) -> Self {
        Self {
            memory: Some(item),
            ..Self::default()
        }
    }

    fn open(&mut self) -> Result<&mut Clipboard, &'static str> {
        if self.native.is_none() {
            self.native = Some(Clipboard::new().map_err(|_| UNAVAILABLE)?);
        }
        self.native.as_mut().ok_or(UNAVAILABLE)
    }

    fn guard_replay(&mut self, replay: bool) -> Result<(), &'static str> {
        if replay && self.replay_guard.is_none() {
            self.replay_guard = Some(test_clipboard_guard().map_err(|_| UNAVAILABLE)?);
        }
        Ok(())
    }

    pub fn copy_text(&mut self, text: &str, replay: bool) -> Result<(), &'static str> {
        if let Some(item) = &mut self.memory {
            *item = Some(Paste::Text(text.into()));
            return Ok(());
        }
        self.guard_replay(replay)?;
        self.open()?.set_text(text).map_err(|_| UNAVAILABLE)?;
        self.local = None;
        Ok(())
    }

    pub fn copy(&mut self, copy: ObjectCopy, replay: bool) -> Result<(), &'static str> {
        if let Some(item) = &mut self.memory {
            *item = Some(Paste::Objects(copy));
            return Ok(());
        }
        self.guard_replay(replay)?;
        let clipboard = self.open()?;
        let stamp = if let [crate::document::Thing {
            kind: Renderable::Image(image),
        }] = copy.things.as_slice()
        {
            let rgba = image::load_from_memory_with_format(&image.png_data, ImageFormat::Png)
                .map_err(|_| "Cannot copy this image")?
                .into_rgba8();
            let data = ImageData {
                width: rgba.width() as usize,
                height: rgba.height() as usize,
                bytes: Cow::Owned(rgba.into_raw()),
            };
            let stamp = Stamp::image(&data);
            clipboard.set_image(data).map_err(|_| UNAVAILABLE)?;
            stamp
        } else {
            let text = selection_text(&copy);
            clipboard.set_text(text.as_str()).map_err(|_| UNAVAILABLE)?;
            Stamp::Text(text)
        };
        #[cfg(target_os = "macos")]
        {
            self.generation = objc2_app_kit::NSPasteboard::generalPasteboard().changeCount();
        }
        self.local = Some((stamp, copy));
        Ok(())
    }

    fn matching(&mut self, stamp: &Stamp) -> Option<Paste> {
        if let Some((saved, copy)) = &self.local {
            if saved == stamp {
                return Some(Paste::Objects(copy.clone()));
            }
        }
        self.local = None;
        None
    }

    pub fn text(&mut self) -> Result<String, &'static str> {
        let mut text = match &self.memory {
            Some(Some(Paste::Text(text))) => text.clone(),
            Some(Some(Paste::Objects(copy)))
                if !matches!(
                    copy.things.as_slice(),
                    [crate::document::Thing {
                        kind: Renderable::Image(_)
                    }]
                ) =>
            {
                selection_text(copy)
            }
            Some(_) => return Err("No text on clipboard"),
            None => self
                .open()?
                .get_text()
                .map_err(|_| "No text on clipboard")?,
        };
        text.retain(|c| c != '\0');
        if text.is_empty() {
            return Err("No text on clipboard");
        }
        Ok(text)
    }

    pub fn read(&mut self) -> Result<ClipboardItems, &'static str> {
        if let Some(item) = &self.memory {
            return match item {
                Some(Paste::Text(_)) => self
                    .text()
                    .map(|text| ClipboardItems::single(Paste::Text(text)))
                    .map_err(|_| UNSUPPORTED),
                Some(item) => Ok(ClipboardItems::single(item.clone())),
                None => Err(UNSUPPORTED),
            };
        }
        // Another app can copy identical plain text. On macOS track ownership
        // directly, also avoiding an expensive round trip for large images.
        #[cfg(target_os = "macos")]
        if let Some((_, copy)) = &self.local {
            if self.generation == objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() {
                return Ok(ClipboardItems::single(Paste::Objects(copy.clone())));
            }
            self.local = None;
        }
        let clipboard = self.open()?;
        // Finder can expose a generic icon as well as the actual file URL.
        if let Ok(paths) = clipboard.get().file_list() {
            if !paths.is_empty() {
                self.local = None;
                let batch = ClipboardItems::files(paths);
                return if batch.items.is_empty() {
                    Err("Clipboard files could not be imported")
                } else {
                    Ok(batch)
                };
            }
        }
        if let Ok(image) = clipboard.get_image() {
            if self.local.is_some() {
                if let Some(local) = self.matching(&Stamp::image(&image)) {
                    return Ok(ClipboardItems::single(local));
                }
            }
            let rgba = RgbaImage::from_raw(
                image.width as u32,
                image.height as u32,
                image.bytes.into_owned(),
            )
            .ok_or("Invalid clipboard image")?;
            let paste = embedded_image(DynamicImage::ImageRgba8(rgba))
                .map_err(|_| "Could not paste image")?;
            return Ok(ClipboardItems::single(paste));
        }
        let text = self.text().map_err(|_| UNSUPPORTED)?;
        let item = self
            .matching(&Stamp::Text(text.clone()))
            .unwrap_or(Paste::Text(text));
        Ok(ClipboardItems::single(item))
    }
}
