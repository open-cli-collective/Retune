//! A small window of its own that opens on top of the player, and stays where
//! it is put. Only one of each kind is open.
use crate::{
    art,
    dock::into_view,
    places,
    player::{button, lettering, place, text, Area, Player, SCALE},
};
use gpui::{
    prelude::*, px, size, App, Bounds, Context, Div, FocusHandle, KeyDownEvent, MouseButton,
    Pixels, SharedString, Size, Stateful, Task, Window, WindowHandle,
};

pub struct Side<T> {
    pub window: Option<WindowHandle<T>>,
    opening: Option<Task<()>>,
}

impl<T> Default for Side<T> {
    fn default() -> Self {
        Self {
            window: None,
            opening: None,
        }
    }
}

impl Player {
    /// Shows the window that is open, or opens one.
    pub fn open_side<T: Render>(
        &mut self,
        side: fn(&mut Self) -> &mut Side<T>,
        (title, width, height): (&'static str, f32, f32),
        new: impl FnOnce(&mut Window, &mut Context<T>) -> T + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(window) = side(self).window {
            let shown = window.update(cx, |_, window, _| window.activate_window());
            if shown.is_ok() {
                return;
            }
        }
        if side(self).opening.is_some() {
            return;
        }
        let size = size(px(width * SCALE), px(height * SCALE));
        let mut options = crate::window_options(title, self.over(size, cx));
        options.display_id = self.display_id();
        let opened = cx.open_window(options, move |window, cx| cx.new(|cx| new(window, cx)));
        side(self).opening = Some(cx.spawn(async move |this, cx| {
            let opened = opened.await;
            let _ = this.update(cx, |this, cx| {
                side(this).opening = None;
                match opened {
                    Ok(window) => side(this).window = Some(window),
                    Err(error) => this.say(error.to_string(), cx),
                }
            });
        }));
    }

    /// In the middle of the player, as far as the screen allows.
    fn over(&self, size: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
        let player = self.windows(cx).player;
        let screens = places::screens(cx);
        let screen = places::screen_of(player, &screens);
        let mut place = Bounds::centered_at(player.center(), size);
        // With their title bars in view, they can still be told apart.
        place.origin.y = player.origin.y + px(20. * SCALE);
        if let Some(screen) = screen {
            place.origin += into_view(place, screen.free);
            // GPUI counts from the display.
            place.origin -= screen.frame.origin;
        }
        place
    }
}

/// The empty window: its frame, name and close button. Escape closes it too.
pub fn frame(
    title: &'static str,
    (width, height): (f32, f32),
    focus: &FocusHandle,
) -> Stateful<Div> {
    let name = title.chars().count() as f32 * 4.4 + 4.;
    let left = ((width - name) / 2.).floor();
    gpui::div()
        .id(title)
        .size_full()
        .relative()
        .track_focus(focus)
        .on_key_down(|event: &KeyDownEvent, window, _| {
            if event.keystroke.key == "escape" {
                window.remove_window();
            }
        })
        .child(place((0., 0., width, height)).child(art::bevel(true, art::PANEL)))
        .child(
            // Not behind the button, which would move the window too.
            place((0., 0., width - 20., 15.))
                .child(place((7., 5., left - 10., 6.)).child(art::stripes()))
                .child(text((left, 1., name, 13.), 7., 0xe8eaf5, title))
                .child(
                    place((left + name, 5., width - 23. - left - name, 6.)).child(art::stripes()),
                )
                .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
        )
        .child(
            button("close", (width - 18., 3., 11., 10.))
                .child(art::icon(art::CLOSE, art::BRIGHT))
                .on_click(|_, window, _| window.remove_window()),
        )
}

/// How wide a button with this name is.
pub fn width_of(name: &str) -> f32 {
    name.chars().count() as f32 * 3.7 + 10.
}

/// A button with its name in the middle.
pub fn named(
    id: (&'static str, usize),
    area: Area,
    name: impl Into<SharedString>,
) -> Stateful<Div> {
    place(area)
        .id(id)
        .child(art::bevel(true, art::PANEL))
        .active(|pressed| pressed.opacity(0.6))
        .child(
            lettering((0., 0., area.2, area.3), 6., art::BRIGHT)
                .text_center()
                .child(name.into()),
        )
}
