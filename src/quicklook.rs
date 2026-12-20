//! Quick Look, after the Mac's: a panel with a closer look at what is
//! selected, opened and closed with the space bar.
//!
//! The panel floats in a window of its own, which never takes the keyboard:
//! that stays with the columns, so the arrow keys go on moving the selection,
//! and the panel follows it. It opens in the middle of the screen, or over
//! the window where the screen isn't known (see [`place`]).
//!
//! It shows a picture of the file, as large as fits — a thumbnail of the
//! largest size (see [`crate::thumbs`]) — or the text in it, to be scrolled
//! with the wheel or the scroll bar. Of a folder, several items, or a file
//! there is no looking into, it shows the facts the info column has.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use saudade::{
    Color, Event, EventCtx, FontFamily, FontStyle, Merged, MouseButton, Painter, Point, Rect,
    SCROLLBAR_THICKNESS, ScrollBar, Size, SvgImage, Theme, Widget,
};

use crate::browser::{FILE_LARGE, FILES_LARGE, FOLDER_LARGE, fit_text, flatten, paint_facts};
use crate::fsops::human_size;
use crate::info::{self, FileInfo};
use crate::mime;
use crate::thumbs::{self, Thumb, Thumbnails};

const TITLE_H: i32 = 20;
const CAPTION_H: i32 = 18;
const PAD: i32 = 6;
/// The box in the title's corner that closes the panel.
const CLOSE_BOX: i32 = 12;
/// How far the panel's shadow reaches, to the right and below: as a menu's.
const SHADOW: i32 = 2;
/// The least distance kept from the edges of the screen.
const GAP: i32 = 6;
/// The panel is this wide and tall at least.
const MIN_SIZE: Size = Size { w: 360, h: 300 };
/// And at most as wide and tall as the largest picture needs (see
/// [`QuickLook::paint`]) …
const MAX_SIZE: Size = Size {
    w: PICTURE + 4 * PAD,
    h: PICTURE + TITLE_H + CAPTION_H + 2 * PAD,
};
/// … but for so many percent of the screen.
const MAX_SHARE: i32 = 80;
const PICTURE: i32 = thumbs::Size::XXLarge.pixels() as i32;
const ICON: i32 = 64;
/// How wide the facts are set in the middle of the panel.
const FACTS_W: i32 = 300;
/// How much of a text is read.
const TEXT_MAX: u64 = 64 * 1024;
const TAB: usize = 4;

pub struct QuickLook {
    /// What the panel is about: one file or folder, or several.
    subject: Vec<PathBuf>,
    /// The facts about a single file or folder.
    info: Option<FileInfo>,
    title: String,
    /// A line on the file below the picture or text.
    caption: String,
    icon: SvgImage,
    rows: Vec<(&'static str, String)>,
    body: Body,
    /// Scrolls the text, by lines.
    bar: ScrollBar,
    /// The close box is being pressed.
    closing: bool,
}

enum Body {
    Facts,
    /// A picture of the file, made by [`Thumbnails`].
    Picture,
    Text(Text),
}

struct Text {
    text: String,
    /// The text broken into lines to fit a width, and that width.
    lines: Vec<String>,
    width: i32,
}

/// What became of an event handed to the panel.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It wasn't for the panel.
    Elsewhere,
    Handled,
    /// The panel is to be closed.
    Close,
}

impl QuickLook {
    /// A panel about `subject`; `items` is how many items are in it, if it is
    /// a folder the viewer has listed.
    pub fn new(subject: Vec<PathBuf>, items: Option<usize>) -> Self {
        let info = match &subject[..] {
            [one] => FileInfo::gather(one),
            _ => None,
        };
        let mut me = Self {
            title: match &subject[..] {
                [one] => crate::fsops::display_name(one),
                many => format!("{} items", many.len()),
            },
            caption: String::new(),
            icon: if subject.len() == 1 {
                FILE_LARGE
            } else {
                FILES_LARGE
            },
            rows: Vec::new(),
            body: Body::Facts,
            bar: ScrollBar::vertical(Rect::new(0, 0, 0, 0)),
            closing: false,
            subject,
            info: None,
        };
        let Some(info) = info else {
            if me.subject.len() > 1 {
                me.rows = info::summarize(&me.subject);
            }
            return me;
        };
        let mut caption = vec![info.kind.clone().unwrap_or_else(|| info.mime.clone())];
        me.rows = info.rows.clone();
        if info.is_dir {
            me.icon = FOLDER_LARGE;
            if let Some(n) = items {
                let items = if n == 1 { "item" } else { "items" };
                me.rows.insert(0, ("Contains", format!("{n} {items}")));
            }
        } else {
            caption.push(human_size(info.size));
            // Not devices, pipes and the like, which there is no reading.
            if !info.mime.starts_with("inode/") && info.size > 0 {
                me.body = Body::Picture;
                if !is_picture(&info)
                    && let Some(text) = Text::read(&info.path)
                {
                    me.body = Body::Text(text);
                }
            }
        }
        if let Some((_, modified)) = info.rows.iter().find(|(k, _)| *k == "Modified") {
            caption.push(modified.clone());
        }
        me.caption = caption.join(" — ");
        me.info = Some(info);
        me
    }

    /// Whether the panel is about `subject` already.
    pub fn is_about(&self, subject: &[PathBuf]) -> bool {
        self.subject == subject
    }

    /// Asks for the picture to show. Where none can be made, the text in the
    /// file will do, or the facts.
    pub fn refresh(&mut self, thumbs: &mut Thumbnails) {
        if let (Body::Picture, Some(info)) = (&self.body, &self.info)
            && let Thumb::None = picture(info, thumbs)
        {
            self.body = match Text::read(&info.path) {
                Some(text) => Body::Text(text),
                None => Body::Facts,
            };
        }
    }

    /// Handles what the pointer does over the panel at `rect`.
    pub fn event(&mut self, event: &Event, rect: Rect, ctx: &mut EventCtx) -> Outcome {
        let over = |pos: &Point| with_shadow(rect).contains(*pos);
        match event {
            Event::PointerDown { pos, button, .. } if over(pos) => {
                if *button == MouseButton::Left {
                    if close_box(rect).contains(*pos) {
                        self.closing = true;
                    } else if self.bar.rect().contains(*pos) {
                        self.bar.event(event, ctx);
                    }
                }
            }
            Event::PointerMove { .. } if self.bar.captures_pointer() => self.bar.event(event, ctx),
            Event::PointerMove { pos } if self.closing || over(pos) => return Outcome::Handled,
            Event::PointerUp {
                pos,
                button: MouseButton::Left,
                ..
            } if self.closing => {
                self.closing = false;
                ctx.request_paint();
                if close_box(rect).contains(*pos) {
                    return Outcome::Close;
                }
            }
            Event::PointerUp { .. } if self.bar.captures_pointer() => self.bar.event(event, ctx),
            Event::PointerUp { pos, .. } if over(pos) => {}
            Event::Scroll { pos, .. } if over(pos) => self.bar.event(event, ctx),
            _ => return Outcome::Elsewhere,
        }
        ctx.request_paint();
        Outcome::Handled
    }

    /// Keeps the scroll bar going while one of its arrows is held.
    pub fn tick(&mut self, ctx: &mut EventCtx) {
        self.bar.event(&Event::Tick, ctx);
    }

    pub fn paint(&mut self, p: &mut Painter, theme: &Theme, rect: Rect, thumbs: &mut Thumbnails) {
        let shadow = theme.background.mix(Color::BLACK, 0.75);
        p.fill_rect(
            Rect::new(rect.x + SHADOW, rect.bottom(), rect.w, SHADOW),
            shadow,
        );
        p.fill_rect(
            Rect::new(rect.right(), rect.y + SHADOW, SHADOW, rect.h),
            shadow,
        );
        p.fill_rect(rect, theme.face);
        p.raised_bevel(rect, theme.highlight, theme.shadow);
        p.stroke_rect(rect, theme.border);
        self.paint_title(p, theme, rect);

        // The facts have all the caption would say.
        let caption_h = if let Body::Facts = self.body {
            PAD
        } else {
            let font = theme.font_size;
            let caption = fit_text(p, &self.caption, font, rect.w - 2 * PAD);
            let x = rect.x + (rect.w - p.measure_text(&caption, font).w) / 2;
            let y = rect.bottom() - CAPTION_H + (CAPTION_H - font as i32) / 2 - 2;
            p.text(x, y, &caption, font, theme.text);
            CAPTION_H
        };

        let field = Rect::new(
            rect.x + PAD,
            rect.y + TITLE_H,
            rect.w - 2 * PAD,
            rect.h - TITLE_H - caption_h,
        );
        self.bar.set_rect(Rect::new(0, 0, 0, 0));
        if let Body::Text(text) = &mut self.body {
            text.paint(p, theme, field, &mut self.bar);
            return;
        }
        p.fill_rect(field, theme.background);
        p.sunken_bevel(field, theme.highlight, theme.shadow);
        p.stroke_rect(field, theme.border);
        let saved = p.push_clip_frame(field, 1, Merged::NONE);
        match (&self.body, &self.info) {
            (Body::Picture, Some(info)) => match picture(info, thumbs) {
                Thumb::Ready(img) => paint_picture(p, theme, field.inset(PAD), img),
                // Nothing but the icon while there may be a picture yet.
                _ => p.draw_svg(&self.icon, centered(field, ICON, ICON)),
            },
            _ => {
                let y = field.y + (field.h / 6).min(40);
                let x = field.x + (field.w - ICON) / 2;
                p.draw_svg(&self.icon, Rect::new(x, y, ICON, ICON));
                let w = field.w.min(FACTS_W);
                let column = Rect::new(field.x + (field.w - w) / 2, field.y, w, field.h);
                paint_facts(p, theme, column, y + ICON + 8, &self.title, &self.rows);
            }
        }
        p.restore_clip(saved);
    }

    fn paint_title(&self, p: &mut Painter, theme: &Theme, rect: Rect) {
        let close = close_box(rect);
        p.light_button(close, theme, self.closing);
        let (cx, cy) = (close.x + close.w / 2, close.y + close.h / 2);
        p.fill_rect(Rect::new(cx - 3, cy - 1, 5, 1), theme.text);

        // Centered, clear of the close box on one side and as much on the
        // other.
        let font = theme.font_size;
        let room = rect.w - 2 * (close.right() - rect.x + PAD);
        let (family, style) = (FontFamily::Sans, FontStyle::Bold);
        let mut title = fit_text(p, &self.title, font, room);
        // Bold runs a little wider than what it was fitted as.
        while p.measure_text_styled(&title, font, family, style).w > room
            && title.chars().count() > 2
        {
            title = title.chars().take(title.chars().count() - 2).collect();
            title.push('…');
        }
        let w = p.measure_text_styled(&title, font, family, style).w;
        let (x, y) = (
            rect.x + (rect.w - w) / 2,
            rect.y + (TITLE_H - font as i32) / 2 - 1,
        );
        p.text_styled(x, y, &title, font, theme.text, family, style);
    }
}

impl Text {
    /// The text at the start of the file at `path`, if there is text in it.
    fn read(path: &Path) -> Option<Text> {
        let mut buf = Vec::new();
        let file = fs::File::open(path).ok()?;
        file.take(TEXT_MAX + 1).read_to_end(&mut buf).ok()?;
        let more = buf.len() as u64 > TEXT_MAX;
        buf.truncate(TEXT_MAX as usize);
        if !mime::is_text(&buf) {
            return None;
        }
        let mut text = tidy(String::from_utf8_lossy(&buf).trim_end_matches('\u{fffd}'));
        if more {
            text.push_str("\n…");
        }
        Some(Text {
            text,
            lines: Vec::new(),
            width: -1,
        })
    }

    fn paint(&mut self, p: &mut Painter, theme: &Theme, area: Rect, bar: &mut ScrollBar) {
        // The scroll bar shares its left border with the text's right one.
        let field = Rect::new(area.x, area.y, area.w - SCROLLBAR_THICKNESS + 1, area.h);
        p.fill_rect(field, theme.background);
        p.sunken_bevel_merged(field, Merged::RIGHT, theme.highlight, theme.shadow);
        p.stroke_rect_merged(field, Merged::RIGHT, theme.border);

        let (font, style) = (theme.font_size, FontStyle::Regular);
        let family = match p.mono_font() {
            Some(_) => FontFamily::Mono,
            None => FontFamily::Sans,
        };
        let width = field.w - 2 * PAD;
        if self.width != width {
            self.width = width;
            self.lines = p
                .wrap_text_styled(&self.text, font, width, family, style)
                .into_iter()
                .map(str::to_string)
                .collect();
        }
        let line_h = (font * 1.35).round() as i32;
        let rows = ((field.h - PAD) / line_h).max(1) as usize;
        bar.set_rect(Rect::new(
            area.right() - SCROLLBAR_THICKNESS,
            area.y,
            SCROLLBAR_THICKNESS,
            area.h,
        ));
        bar.set_range(rows as i32, self.lines.len().saturating_sub(rows) as i32);

        let saved = p.push_clip_frame(field, 1, Merged::RIGHT);
        let top = bar.value().max(0) as usize;
        for (i, line) in self.lines.iter().skip(top).take(rows).enumerate() {
            let y = field.y + PAD / 2 + i as i32 * line_h;
            p.text_styled(field.x + PAD, y, line, font, theme.text, family, style);
        }
        p.restore_clip(saved);
        bar.paint(p, theme);
    }
}

/// Whether the file is to be looked at as a picture even if it is text, as an
/// SVG is.
fn is_picture(info: &FileInfo) -> bool {
    info.mime.starts_with("image/") || thumbs::qlmanage_draws(&info.path)
}

fn picture<'a>(info: &FileInfo, thumbs: &'a mut Thumbnails) -> &'a Thumb {
    thumbs.get(&info.path, &info.mime, info.mtime, thumbs::Size::XXLarge)
}

/// Draws `img` in the middle of `area`, as large as fits but never past its
/// own size.
fn paint_picture(p: &mut Painter, theme: &Theme, area: Rect, img: &thumbs::Image) {
    let (w, h) = (img.width as i32, img.height as i32);
    let f = (area.w as f32 / w as f32)
        .min(area.h as f32 / h as f32)
        .min(1.0);
    let scaled = |n: i32| ((n as f32 * f).round() as i32).max(1);
    let rect = centered(area, scaled(w), scaled(h));
    let flat = flatten(&img.pixels, theme.background);
    p.draw_resampled(rect, Size::new(w, h), 1.0, theme.background, |q| {
        q.blit_argb(0, 0, img.width, img.height, &flat)
    });
    p.stroke_rect(rect.inset(-1), theme.shadow);
}

fn centered(area: Rect, w: i32, h: i32) -> Rect {
    Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h)
}

fn close_box(rect: Rect) -> Rect {
    let d = (TITLE_H - CLOSE_BOX) / 2;
    Rect::new(rect.x + PAD, rect.y + d, CLOSE_BOX, CLOSE_BOX)
}

/// The window the panel at `rect` takes, shadow included.
pub fn with_shadow(rect: Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.w + SHADOW, rect.h + SHADOW)
}

/// `text` without control characters, its tabs turned into spaces.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut col = 0;
    for c in text.chars() {
        match c {
            '\n' => {
                out.push(c);
                col = 0;
            }
            '\t' => {
                let n = TAB - col % TAB;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            '\u{feff}' => {}
            c if c.is_control() => {}
            c => {
                out.push(c);
                col += 1;
            }
        }
    }
    out
}

/// Where the panel goes: in the middle of `screen`, the area it has to itself,
/// or over the middle of `window` where the screen isn't known.
///
/// It takes as much of the screen as the largest picture needs, up to 80% of
/// it. Its size goes by the screen's alone, not by what is in it, so it stays
/// put while the selection moves. With no screen to go by, it takes all the
/// largest picture needs.
pub fn place(screen: Option<Rect>, window: Rect) -> Rect {
    let Some(screen) = screen else {
        return centered(window, MAX_SIZE.w, MAX_SIZE.h);
    };
    let area = screen.inset(GAP);
    let w = (area.w * MAX_SHARE / 100)
        .clamp(MIN_SIZE.w, MAX_SIZE.w)
        .min(area.w - SHADOW);
    let h = (area.h * MAX_SHARE / 100)
        .clamp(MIN_SIZE.h, MAX_SIZE.h)
        .min(area.h - SHADOW);
    centered(area, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_in_the_middle_of_the_screen() {
        for screen in [
            Rect::new(-300, -150, 1500, 900),
            Rect::new(0, 20, 760, 460),
            Rect::new(0, 20, 380, 260), // too small for the least size
        ] {
            let panel = place(Some(screen), Rect::new(0, 0, 100, 100));
            let (left, right) = (panel.x - screen.x, screen.right() - panel.right());
            let (top, bottom) = (panel.y - screen.y, screen.bottom() - panel.bottom());
            assert!((left - right).abs() <= 1 && (top - bottom).abs() <= 1);
            // On it, with the shadow.
            assert!(left >= SHADOW && top >= SHADOW);
        }
    }

    #[test]
    fn grows_with_the_screen_up_to_what_the_largest_picture_needs() {
        let screen = Rect::new(0, 0, 1280, 800);
        let panel = place(Some(screen), Rect::new(0, 0, 100, 100));
        let share = |n: i32| (n - 2 * GAP) * MAX_SHARE / 100;
        assert_eq!((panel.w, panel.h), (share(1280), share(800)));

        let panel = place(Some(Rect::new(0, 0, 3840, 2160)), screen);
        assert_eq!((panel.w, panel.h), (MAX_SIZE.w, MAX_SIZE.h));

        // Not by the window's size, where the screen isn't known.
        let window = Rect::new(0, 0, 600, 400);
        let panel = place(None, window);
        assert_eq!((panel.w, panel.h), (MAX_SIZE.w, MAX_SIZE.h));
        assert_eq!(panel.x + panel.w / 2, 300);
        assert_eq!(panel.y + panel.h / 2, 200);
    }

    #[test]
    fn tidies_text() {
        assert_eq!(tidy("\u{feff}a\tb\r\n\tc\x1b[0m\n"), "a   b\n    c[0m\n");
    }

    #[test]
    fn reads_the_start_of_a_text_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("mcfilin-quicklook-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, data: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, data).unwrap();
            path
        };
        let text = |path: &Path| Text::read(path).map(|t| t.text);

        assert_eq!(text(&write("a", b"hello\n")).as_deref(), Some("hello\n"));
        assert_eq!(text(&write("b", b"\x00\x01\x02")), None);
        // Cut short in the middle of a character.
        let long = format!("x{}", "ü".repeat(TEXT_MAX as usize));
        let read = text(&write("c", long.as_bytes())).unwrap();
        assert!(read.ends_with("ü\n…"));
        assert!(read.len() < TEXT_MAX as usize + 8);

        let panel = |name: &str| QuickLook::new(vec![dir.join(name)], None);
        assert!(matches!(panel("a").body, Body::Text(_)));
        assert!(matches!(panel("b").body, Body::Picture));
        assert!(matches!(panel("gone").body, Body::Facts));
        let folder = QuickLook::new(vec![dir.clone()], Some(3));
        assert!(matches!(folder.body, Body::Facts));
        assert_eq!(folder.rows[0], ("Contains", "3 items".to_string()));
        fs::remove_dir_all(dir).unwrap();
    }
}
