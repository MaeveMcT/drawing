use std::{borrow::Cow, io::Cursor, path::Path};

use arboard::{Clipboard, ImageData};
use image::{DynamicImage, ImageFormat, RgbaImage};
use log::{debug, error};

use crate::canvas::Paste;

enum SavedClipboardContents {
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
    let previous = match clipboard.get_image() {
        Ok(image) => SavedClipboardContents::Image {
            width: image.width,
            height: image.height,
            bytes: image.bytes.into_owned(),
        },
        Err(_) => match clipboard.get_text() {
            Ok(text) => SavedClipboardContents::Text(text),
            Err(_) => SavedClipboardContents::Empty,
        },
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

fn embedded_image(image: DynamicImage) -> image::ImageResult<Paste> {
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

pub(crate) fn read_clipboard(text_only: bool) -> Option<Paste> {
    let mut clipboard = match Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(err) => {
            error!("Could not open clipboard: {err}");
            return None;
        }
    };
    if !text_only {
        if let Ok(image) = clipboard.get_image() {
            let width = image.width as u32;
            let height = image.height as u32;
            let Some(rgba) = RgbaImage::from_raw(width, height, image.bytes.into_owned()) else {
                error!("Clipboard returned invalid RGBA image data");
                return None;
            };
            return embedded_image(DynamicImage::ImageRgba8(rgba))
                .map_err(|err| error!("Could not encode clipboard image: {err}"))
                .ok();
        }
    }
    match clipboard.get_text() {
        Ok(content) => Some(Paste::Text(content)),
        Err(err) => {
            debug!("Could not read clipboard text: {err}");
            None
        }
    }
}
