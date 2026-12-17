//! Shared measurement and drawing for lines that mix the primary face and emoji.
use std::borrow::Cow;

use raylib::{color::Color, drawing::RaylibDraw, ffi, math::Vector2, text::RaylibFont};

pub(crate) const EMOJI_FONT: &[u8] = include_bytes!("../../assets/noto-emoji.ttf");

pub(crate) trait TextFace: AsRef<ffi::Font> {
    fn supports(&self, ch: char) -> bool;
    fn display<'a>(&self, text: &'a str) -> Cow<'a, str>;
    fn advance(&self, text: &str, size: f32, spacing: f32) -> f32;
}

impl<T: RaylibFont> TextFace for T {
    fn supports(&self, ch: char) -> bool {
        self.get_glyph_info(ch).value == ch as i32
    }

    fn display<'a>(&self, text: &'a str) -> Cow<'a, str> {
        super::font_text(self, text)
    }

    fn advance(&self, text: &str, size: f32, spacing: f32) -> f32 {
        self.measure_text(text, size, spacing).x
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TextFonts<'a> {
    pub primary: &'a dyn TextFace,
    pub emoji: Option<&'a dyn TextFace>,
}

impl TextFonts<'_> {
    fn layout(
        self,
        text: &str,
        size: f32,
        spacing: f32,
        mut run: impl FnMut(&dyn TextFace, &str, f32),
    ) -> f32 {
        let mut x = 0.;
        let mut has_run = false;
        let mut append = |font: &dyn TextFace, raw: &str| {
            let display = font.display(raw);
            if !display.is_empty() {
                if has_run {
                    x += spacing;
                }
                run(font, &display, x);
                x += font.advance(&display, size, spacing);
                has_run = true;
            }
        };
        if let Some(emoji) = self.emoji.filter(|_| !text.is_ascii()) {
            let (mut start, mut using_emoji) = (0, false);
            for (index, ch) in text.char_indices() {
                let fallback = !ch.is_ascii() && !self.primary.supports(ch) && emoji.supports(ch);
                if fallback != using_emoji {
                    append(
                        if using_emoji { emoji } else { self.primary },
                        &text[start..index],
                    );
                    start = index;
                    using_emoji = fallback;
                }
            }
            append(
                if using_emoji { emoji } else { self.primary },
                &text[start..],
            );
        } else {
            append(self.primary, text);
        }
        x
    }

    pub fn width(self, text: &str, size: f32, spacing: f32) -> f32 {
        self.layout(text, size, spacing, |_, _, _| {})
    }

    pub fn draw(
        self,
        drawing: &mut impl RaylibDraw,
        text: &str,
        pos: Vector2,
        size: f32,
        spacing: f32,
        color: Color,
    ) {
        if text.is_ascii() {
            drawing.draw_text_ex(
                self.primary,
                &self.primary.display(text),
                pos,
                size,
                spacing,
                color,
            );
        } else {
            self.layout(text, size, spacing, |face, text, x| {
                drawing.draw_text_ex(
                    face,
                    text,
                    Vector2::new(pos.x + x, pos.y),
                    size,
                    spacing,
                    color,
                );
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestFace {
        emoji: bool,
    }

    impl AsRef<ffi::Font> for TestFace {
        fn as_ref(&self) -> &ffi::Font {
            unreachable!("layout uses no GPU")
        }
    }

    impl TextFace for TestFace {
        fn supports(&self, ch: char) -> bool {
            self.emoji == (ch == '🙂')
        }
        fn display<'a>(&self, text: &'a str) -> Cow<'a, str> {
            Cow::Borrowed(text)
        }
        fn advance(&self, text: &str, _: f32, spacing: f32) -> f32 {
            let count = text.chars().count();
            count as f32 * if self.emoji { 12. } else { 8. }
                + count.saturating_sub(1) as f32 * spacing
        }
    }

    #[test]
    fn bundled_font_has_common_emoji_outlines() {
        let font = ttf_parser::Face::parse(EMOJI_FONT, 0).unwrap();
        for ch in ['🙂', '🦀', '🎉', '🚀', '👍'] {
            let glyph = font.glyph_index(ch).unwrap();
            assert!(font.glyph_bounding_box(glyph).is_some(), "{ch}");
        }
    }

    #[test]
    fn emoji_uses_fallback_without_changing_source_or_spacing() {
        let fonts = TextFonts {
            primary: &TestFace { emoji: false },
            emoji: Some(&TestFace { emoji: true }),
        };
        let mut runs = Vec::new();
        let width = fonts.layout("a🙂b", 15., 1., |face, text, x| {
            runs.push((face.supports('🙂'), text.to_owned(), x));
        });
        assert_eq!(
            runs,
            [
                (false, "a".into(), 0.),
                (true, "🙂".into(), 9.),
                (false, "b".into(), 22.)
            ]
        );
        assert_eq!(width, 30.);
        assert_eq!(fonts.width("a🙂b", 15., 1.), width);
    }
}
