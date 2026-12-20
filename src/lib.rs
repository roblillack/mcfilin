//! McFilin — a file viewer with Miller columns, after NeXTSTEP's File Viewer,
//! built on the Saudade GUI toolkit.

pub mod browser;
pub mod clipboard;
pub mod fsops;
pub mod info;
pub mod mime;
pub mod quicklook;
pub mod settings;
pub mod shelf;
pub mod thumbs;
pub mod trash;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use saudade::{
    Accel, Column, Dialog, Event, EventCtx, Key, Menu, MenuBar, MenuItem, NamedKey, Painter,
    PopupKind, PopupRequest, Rect, SvgImage, Theme, Widget, WindowConfig, include_svg,
};

use browser::{Browser, MIN_COLUMN_WIDTH};
use settings::{Settings, WindowState};

const WINDOW_W: i32 = 760;
const WINDOW_H: i32 = 480;
const MENU_BAR_H: i32 = 20;
const MIN_W: i32 = MIN_COLUMN_WIDTH * 2 + 40;
const MIN_H: i32 = 280;

/// The program's icon, for the title bar, the taskbar and the dock.
const ICON: SvgImage = include_svg!("assets/icons/mcfilin.svg");

/// The main window and its widget tree, opened at `start` the way `settings`
/// and `state` have it — along with a function that tells the settings and
/// state the window has now, to be saved once it has closed.
pub fn window(
    start: PathBuf,
    settings: &Settings,
    state: &WindowState,
) -> (
    WindowConfig,
    impl Widget + use<>,
    impl Fn() -> (Settings, WindowState) + use<>,
) {
    let root = Root::new(&start, settings);
    let browser = root.browser.clone();
    let root = Rc::new(RefCell::new(root));

    let (w, h) = state.size.unwrap_or((WINDOW_W, WINDOW_H));
    let config = WindowConfig::new("McFilin", w.max(MIN_W), h.max(MIN_H))
        .icon(ICON)
        .resizable(true)
        .min_size(MIN_W, MIN_H);

    // The root is laid out at the window's size, so its bounds are that size.
    let current = {
        let root = root.clone();
        let saved = state.size;
        move || {
            let b = root.borrow().bounds();
            let browser = browser.borrow();
            let settings = Settings {
                shelf: browser.shelf_view(),
                path_view: browser.path_view(),
            };
            let size = if b.w > 0 && b.h > 0 {
                Some((b.w, b.h))
            } else {
                saved
            };
            (settings, WindowState { size })
        }
    };
    (config, Shared(root), current)
}

/// The window's content, and the Quick Look panel floating over it.
///
/// The panel is asked for as a popup, as a menu is: a window that may hang off
/// the edges of this one and leaves the keyboard with it. What the pointer does
/// there arrives here like everything else, at positions that may lie outside
/// the window, so it is handed to the panel before the column can pass it to
/// what lies beneath.
struct Root {
    column: Column,
    browser: Rc<RefCell<Browser>>,
}

impl Root {
    fn new(start: &Path, settings: &Settings) -> Self {
        let dialog = Rc::new(RefCell::new(Dialog::new()));
        let browser =
            Rc::new_cyclic(|this| RefCell::new(Browser::new(start, dialog.clone(), this.clone())));
        browser.borrow_mut().set_shelf_view(settings.shelf);
        browser.borrow_mut().set_path_view(settings.path_view);
        let menu_bar = Menus::new(browser.clone());
        Self {
            column: Column::new()
                .add_fixed(menu_bar, MENU_BAR_H)
                .add_fill(Shared(browser.clone()))
                .add_overlay(Shared(dialog)),
            browser,
        }
    }

    /// The panel's window. An open menu or dialog takes its place for as long
    /// as it is up.
    fn quick_look(&self) -> Option<Rect> {
        let mut others = Vec::new();
        self.column.collect_popups(&mut others);
        if others.is_empty() {
            self.browser.borrow().quick_look_window()
        } else {
            None
        }
    }
}

impl Widget for Root {
    fn bounds(&self) -> Rect {
        self.column.bounds()
    }
    fn paint(&mut self, painter: &mut Painter, theme: &Theme) {
        self.column.paint(painter, theme);
        self.browser.borrow_mut().paint_quick_look(painter, theme);
    }
    fn paint_overlay(&mut self, painter: &mut Painter, theme: &Theme) {
        self.column.paint_overlay(painter, theme);
        self.browser.borrow_mut().paint_quick_look(painter, theme);
    }
    fn event(&mut self, event: &Event, ctx: &mut EventCtx) {
        if event.position().is_some()
            && !self.column.captures_pointer()
            && self.quick_look().is_some()
            && self.browser.borrow_mut().quick_look_event(event, ctx)
        {
            return;
        }
        self.column.event(event, ctx);
    }
    fn on_cancel(&mut self, ctx: &mut EventCtx) {
        self.column.on_cancel(ctx);
    }
    fn captures_pointer(&self) -> bool {
        self.column.captures_pointer()
    }
    fn focusable(&self) -> bool {
        self.column.focusable()
    }
    fn focus_first(&mut self) -> bool {
        self.column.focus_first()
    }
    fn set_focused(&mut self, focused: bool) {
        self.column.set_focused(focused);
    }
    fn accepts_accelerators(&self) -> bool {
        self.column.accepts_accelerators()
    }
    fn layout(&mut self, bounds: Rect) {
        self.column.layout(bounds);
    }
    fn popup_request(&self) -> Option<PopupRequest> {
        self.column.popup_request().or_else(|| {
            Some(PopupRequest {
                rect: self.quick_look()?,
                kind: PopupKind::Popup,
                title: None,
            })
        })
    }
    fn collect_popups(&self, out: &mut Vec<PopupRequest>) {
        self.column.collect_popups(out);
        if out.is_empty() {
            out.extend(self.popup_request());
        }
    }
    fn wants_ticks(&self) -> bool {
        self.column.wants_ticks()
    }
}

/// The menu bar, built anew whenever the places on the shelf change so the Go
/// menu lists them.
struct Menus {
    bar: MenuBar,
    browser: Rc<RefCell<Browser>>,
    /// The labels of the bookmarks the Go menu lists now.
    bookmarks: Vec<String>,
}

impl Menus {
    fn new(browser: Rc<RefCell<Browser>>) -> Self {
        let bookmarks = browser.borrow_mut().bookmark_labels();
        let bar = menu_bar(&browser, &bookmarks);
        Self {
            bar,
            browser,
            bookmarks,
        }
    }

    /// Rebuilds the bar if the shelf changed — but not while a menu is open.
    fn sync(&mut self) {
        if self.bar.captures_pointer() {
            return;
        }
        let bookmarks = self.browser.borrow_mut().bookmark_labels();
        if bookmarks != self.bookmarks {
            let bounds = self.bar.bounds();
            self.bar = menu_bar(&self.browser, &bookmarks);
            self.bar.layout(bounds);
            self.bookmarks = bookmarks;
        }
    }
}

impl Widget for Menus {
    fn bounds(&self) -> Rect {
        self.bar.bounds()
    }
    fn paint(&mut self, painter: &mut Painter, theme: &Theme) {
        self.sync();
        self.bar.paint(painter, theme);
    }
    fn paint_overlay(&mut self, painter: &mut Painter, theme: &Theme) {
        self.bar.paint_overlay(painter, theme);
    }
    fn event(&mut self, event: &Event, ctx: &mut EventCtx) {
        if let Event::KeyDown { .. } | Event::PointerDown { .. } = event {
            self.sync();
        }
        // A space in a name being typed belongs to that name, not to Quick
        // Look: past the bar, it reaches the columns.
        if let Event::KeyDown {
            key: Key::Named(NamedKey::Space),
            ..
        } = event
            && !self.bar.captures_pointer()
            && self.browser.borrow().space_continues_search()
        {
            return;
        }
        self.bar.event(event, ctx);
    }
    fn on_cancel(&mut self, ctx: &mut EventCtx) {
        self.bar.on_cancel(ctx);
    }
    fn captures_pointer(&self) -> bool {
        self.bar.captures_pointer()
    }
    fn accepts_accelerators(&self) -> bool {
        self.bar.accepts_accelerators()
    }
    fn layout(&mut self, bounds: Rect) {
        self.bar.layout(bounds);
    }
    fn popup_request(&self) -> Option<PopupRequest> {
        self.bar.popup_request()
    }
}

/// A menu item's callback: borrows the shared browser, does its thing, and
/// repaints. A name being edited is settled first, as a click elsewhere would.
fn on_browser(
    browser: &Rc<RefCell<Browser>>,
    f: impl Fn(&mut Browser) + 'static,
) -> impl FnMut(&mut EventCtx) + 'static {
    let browser = browser.clone();
    move |cx| {
        let mut browser = browser.borrow_mut();
        browser.finish_rename();
        f(&mut browser);
        browser.refresh_preview();
        cx.request_paint();
    }
}

/// The menu bar. The Go menu lists the places on the shelf — home, then the
/// `bookmarks` by their labels — the first ten by Ctrl+1 … Ctrl+0, the one
/// the viewer is in checked.
fn menu_bar(browser: &Rc<RefCell<Browser>>, bookmarks: &[String]) -> MenuBar {
    let act = |f: fn(&mut Browser)| on_browser(browser, f);

    let mut go = vec![
        MenuItem::action("&Enclosing Folder", act(Browser::go_parent))
            .with_accel(Accel::primary(NamedKey::Up)),
        MenuItem::action("&Root", act(|b| b.go_to(Path::new("/")))),
        MenuItem::separator(),
    ];
    let escaped = bookmarks.iter().map(|b| b.replace('&', "&&"));
    for (place, label) in std::iter::once("&Home".to_string())
        .chain(escaped)
        .enumerate()
    {
        let mut item = MenuItem::action(label, on_browser(browser, move |b| b.go_to_place(place)))
            .with_checked({
                let browser = browser.clone();
                move || browser.borrow().is_current_place(place)
            });
        if place < 10 {
            let digit = char::from(b'0' + ((place + 1) % 10) as u8);
            item = item.with_accel(Accel::primary(digit));
        }
        go.push(item);
    }
    go.extend([
        MenuItem::separator(),
        MenuItem::action("&Add to Shelf", act(Browser::add_to_shelf)),
        MenuItem::action("Re&move from Shelf", act(Browser::remove_from_shelf)),
    ]);

    MenuBar::new(Rect::new(0, 0, WINDOW_W, MENU_BAR_H))
        .add_menu(Menu::new(
            "&File",
            vec![
                MenuItem::action("&Open", act(Browser::open_selection))
                    .with_accel(Accel::primary('o')),
                MenuItem::action("Quick &Look", act(Browser::toggle_quick_look))
                    .with_accel(Accel::new(NamedKey::Space))
                    .with_checked({
                        let browser = browser.clone();
                        move || browser.borrow().quick_look()
                    }),
                MenuItem::action("&New Folder", act(Browser::new_folder))
                    .with_accel(Accel::primary('n').shift()),
                MenuItem::action("Re&name", act(Browser::start_rename))
                    .with_accel(Accel::new(NamedKey::F2)),
                MenuItem::action("&Duplicate", act(Browser::duplicate))
                    .with_accel(Accel::primary('d')),
                MenuItem::separator(),
                MenuItem::action("Move to &Trash", act(Browser::move_to_trash))
                    .with_accel(Accel::new(NamedKey::Delete)),
                MenuItem::action("&Delete Immediately…", act(Browser::delete_immediately))
                    .with_accel(Accel::new(NamedKey::Delete).shift()),
                MenuItem::separator(),
                MenuItem::action("&Quit", |cx| cx.close()).with_accel(Accel::primary('q')),
            ],
        ))
        .add_menu(Menu::new(
            "&Edit",
            vec![
                MenuItem::action("Cu&t", act(Browser::cut)).with_accel(Accel::primary('x')),
                MenuItem::action("&Copy", act(Browser::copy)).with_accel(Accel::primary('c')),
                MenuItem::action("&Paste", act(Browser::paste)).with_accel(Accel::primary('v')),
                MenuItem::separator(),
                MenuItem::action("Select &All", act(Browser::select_all))
                    .with_accel(Accel::primary('a')),
                MenuItem::action("&Deselect All", act(Browser::deselect_all))
                    .with_accel(Accel::primary('a').shift()),
            ],
        ))
        .add_menu(Menu::new(
            "&View",
            vec![
                MenuItem::action("Show &Shelf", act(Browser::toggle_shelf_view)).with_checked({
                    let browser = browser.clone();
                    move || browser.borrow().shelf_view()
                }),
                MenuItem::action("Show &Path", act(Browser::toggle_path_view)).with_checked({
                    let browser = browser.clone();
                    move || browser.borrow().path_view()
                }),
                MenuItem::action("Show &Hidden Files", act(Browser::toggle_hidden))
                    .with_accel(Accel::primary('h'))
                    .with_checked({
                        let browser = browser.clone();
                        move || browser.borrow().show_hidden()
                    }),
                MenuItem::action("&Reload", act(Browser::reload)).with_accel(Accel::primary('r')),
            ],
        ))
        .add_menu(Menu::new("&Go", go))
}

/// A widget shared with the menu callbacks: the column owns this handle, the
/// callbacks hold clones of the `Rc`.
struct Shared<W: Widget>(Rc<RefCell<W>>);

impl<W: Widget> Widget for Shared<W> {
    fn bounds(&self) -> Rect {
        self.0.borrow().bounds()
    }
    fn paint(&mut self, painter: &mut Painter, theme: &Theme) {
        self.0.borrow_mut().paint(painter, theme);
    }
    fn paint_overlay(&mut self, painter: &mut Painter, theme: &Theme) {
        self.0.borrow_mut().paint_overlay(painter, theme);
    }
    fn event(&mut self, event: &Event, ctx: &mut EventCtx) {
        self.0.borrow_mut().event(event, ctx);
    }
    fn on_cancel(&mut self, ctx: &mut EventCtx) {
        self.0.borrow_mut().on_cancel(ctx);
    }
    fn captures_pointer(&self) -> bool {
        self.0.borrow().captures_pointer()
    }
    fn focusable(&self) -> bool {
        self.0.borrow().focusable()
    }
    fn focus_first(&mut self) -> bool {
        self.0.borrow_mut().focus_first()
    }
    fn set_focused(&mut self, focused: bool) {
        self.0.borrow_mut().set_focused(focused);
    }
    fn accepts_accelerators(&self) -> bool {
        self.0.borrow().accepts_accelerators()
    }
    fn layout(&mut self, bounds: Rect) {
        self.0.borrow_mut().layout(bounds);
    }
    fn popup_request(&self) -> Option<PopupRequest> {
        self.0.borrow().popup_request()
    }
    fn collect_popups(&self, out: &mut Vec<PopupRequest>) {
        self.0.borrow().collect_popups(out);
    }
    fn wants_ticks(&self) -> bool {
        self.0.borrow().wants_ticks()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use saudade::mock::MockBackend;
    use saudade::{Modifiers, MouseButton, Point};
    use std::fs;

    /// A window on a folder of its own, removed again with it, in the middle
    /// of a large screen.
    struct Fixture {
        dir: PathBuf,
        root: Root,
        backend: MockBackend,
    }

    impl Fixture {
        /// Opens the window on the first of the `files` made, each with many
        /// lines of text.
        fn new(name: &str, files: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("mcfilin-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
            for file in files {
                fs::write(dir.join(file), &text).unwrap();
            }
            let dir = dunce::canonicalize(dir).unwrap();
            let mut root = Root::new(&dir.join(files[0]), &Settings::default());
            let backend = MockBackend::new(WINDOW_W, WINDOW_H)
                .with_screen_area(Rect::new(-400, -200, 2000, 1000));
            backend.render(&mut root);
            root.focus_first();
            Self { dir, root, backend }
        }

        fn send(&mut self, event: Event) {
            self.backend.dispatch(&mut self.root, &event);
            self.backend.render(&mut self.root);
        }

        fn key(&mut self, key: impl Into<Key>) {
            self.send(Event::KeyDown {
                key: key.into(),
                modifiers: Modifiers::default(),
            });
        }

        /// A key press and the character it types, as the runtime sends them.
        fn type_char(&mut self, ch: char) {
            self.key(match ch {
                ' ' => Key::Named(NamedKey::Space),
                ch => Key::Char(ch),
            });
            self.send(Event::Char {
                ch,
                modifiers: Modifiers::default(),
            });
        }

        fn click(&mut self, pos: Point) {
            let (button, modifiers) = (MouseButton::Left, Modifiers::default());
            self.send(Event::PointerDown {
                pos,
                button,
                modifiers,
            });
            self.send(Event::PointerUp {
                pos,
                button,
                modifiers,
            });
        }

        fn popups(&self) -> Vec<Rect> {
            let mut popups = Vec::new();
            self.root.collect_popups(&mut popups);
            popups.into_iter().map(|p| p.rect).collect()
        }

        /// The name of what is selected, where the keyboard is.
        fn selected(&self) -> String {
            let subject = self.root.browser.borrow().quick_look_subject();
            fsops::display_name(&subject[0])
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn space_opens_quick_look_and_the_keyboard_stays_with_the_columns() {
        let mut w = Fixture::new("keys", &["a", "b", "c"]);
        assert!(w.popups().is_empty());
        w.key(NamedKey::Space);
        let panel = w.popups();
        assert_eq!(panel.len(), 1);

        w.key(NamedKey::Down);
        assert_eq!(w.selected(), "b");
        assert_eq!(w.popups(), panel, "it stays put");
        w.key(NamedKey::Space);
        assert!(w.popups().is_empty());

        w.key(NamedKey::Space);
        w.key(NamedKey::Escape);
        assert!(w.popups().is_empty());
        assert_eq!(w.selected(), "b");
    }

    #[test]
    fn a_space_in_a_name_being_typed_is_part_of_it() {
        let mut w = Fixture::new("typing", &["a", "my", "my file"]);
        for ch in "my f".chars() {
            w.type_char(ch);
        }
        assert_eq!(w.selected(), "my file");
        assert!(w.popups().is_empty());
        // No name goes on like that.
        w.type_char(' ');
        assert_eq!(w.popups().len(), 1);
    }

    #[test]
    fn the_pointer_over_the_panel_leaves_the_columns_alone() {
        let mut w = Fixture::new("pointer", &["a", "b", "c"]);
        let picture = |w: &mut Fixture| w.backend.render(&mut w.root).pixels().to_vec();
        let before = picture(&mut w);
        w.key(NamedKey::Space);
        let panel = w.popups()[0];
        assert!(panel.right() > WINDOW_W, "it hangs off the window");

        // Inside the window, over the columns, and outside of it.
        for x in [panel.x + 30, panel.right() - 30] {
            let pos = Point::new(x, panel.y + panel.h / 2);
            w.click(pos);
            w.send(Event::Scroll {
                pos,
                delta_x: 0.0,
                delta_y: 3.0,
            });
            assert_eq!(w.selected(), "a");
            assert_eq!(w.popups(), [panel]);
        }

        // Its close box.
        w.click(Point::new(panel.x + 12, panel.y + 10));
        assert!(w.popups().is_empty());
        assert!(picture(&mut w) == before, "nothing beneath it changed");
    }

    #[test]
    fn the_wheel_scrolls_the_text_in_the_panel() {
        let mut w = Fixture::new("wheel", &["a"]);
        // On an unknown screen the panel is over the middle of the window —
        // of the columns below the menu bar — and no smaller for a small one.
        w.backend = MockBackend::new(WINDOW_W, WINDOW_H);
        w.backend.render(&mut w.root);
        w.key(NamedKey::Space);
        let panel = w.popups()[0];
        assert!((panel.x + panel.w / 2 - WINDOW_W / 2).abs() <= 1);
        assert!(panel.contains(Point::new(WINDOW_W / 2, WINDOW_H / 2)));
        assert!(panel.w > WINDOW_W && panel.h > WINDOW_H);

        // In a window large enough to see all of it, scroll bar included.
        let (big_w, big_h) = (panel.w + 100, panel.h + 100);
        w.backend = MockBackend::new(big_w, big_h);
        w.backend.render(&mut w.root);
        let panel = w.popups()[0];
        assert!(panel.x >= 0 && panel.right() <= big_w);
        assert!(panel.y >= 0 && panel.bottom() <= big_h);

        let before = w.backend.render(&mut w.root).pixels().to_vec();
        w.send(Event::Scroll {
            pos: Point::new(panel.x + 30, panel.y + panel.h / 2),
            delta_x: 0.0,
            delta_y: 60.0,
        });
        assert!(w.backend.render(&mut w.root).pixels() != before);
    }

    #[test]
    fn the_panel_makes_way_for_renaming_and_menus() {
        let mut w = Fixture::new("way", &["a", "b"]);
        w.key(NamedKey::Space);
        let panel = w.popups();
        w.key(NamedKey::F2);
        assert!(w.popups().is_empty());
        w.key(NamedKey::Escape);
        assert_eq!(w.popups(), panel);

        w.click(Point::new(20, 10)); // the File menu
        assert_eq!(w.popups().len(), 1);
        assert_ne!(w.popups(), panel);
        w.key(NamedKey::Escape);
        assert_eq!(w.popups(), panel);
    }
}
