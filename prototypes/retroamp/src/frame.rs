//! A small window of its own that opens on top of the player, and stays where
//! it is put. Only one of each kind is open.
use crate::{
    art,
    dock::into_view,
    label::width,
    language::letters,
    places,
    player::{button, place, text, Player, SCALE},
};
use gpui::{
    prelude::*, px, size, App, Bounds, Context, Decorations, Div, FocusHandle, KeyDownEvent,
    MouseButton, Pixels, SharedString, Size, Stateful, Task, Window, WindowHandle,
};
use std::time::Duration;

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

/// Whether the window fills the screen or a side of it, so that the system
/// decides how large it is. On macOS that is never asked.
pub fn fills(window: &Window) -> bool {
    let tiled = || match window.window_decorations() {
        Decorations::Client { tiling } => tiling.is_tiled(),
        Decorations::Server => false,
    };
    !cfg!(target_os = "macos") && (window.is_maximized() || window.is_fullscreen() || tiled())
}

/// Whether the window filled the screen until now. Wayland then gives it the size
/// that it opened with, and not the one that it chose since.
pub fn restored(filled: &mut bool, window: &Window) -> bool {
    let fills = fills(window);
    std::mem::replace(filled, fills) && !fills
}

/// Gives a restored window its own size. Not during the call that tells the
/// size, which would miss the new one, and then once more: Sway asks for the
/// earlier size twice.
pub fn resize_restored<T: 'static>(
    window: &Window,
    cx: &mut Context<T>,
    resize: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) {
    cx.spawn_in(window, async move |this, cx| {
        for wait in [Duration::ZERO, Duration::from_millis(200)] {
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !fills(window) {
                    resize(this, window, cx);
                }
            });
        }
    })
    .detach();
}

impl Player {
    /// Shows the window that is open, or opens one.
    pub fn open_side<T: Render>(
        &mut self,
        side: fn(&mut Self) -> &mut Side<T>,
        (title, width, height): (SharedString, f32, f32),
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
    title: impl Into<SharedString>,
    (wide, height): (f32, f32),
    focus: &FocusHandle,
    window: &Window,
) -> Stateful<Div> {
    const LETTERS: f32 = 7.;
    let title = title.into();
    let name = width(&title, LETTERS, window) + 4.;
    let left = ((wide - name) / 2.).floor();
    gpui::div()
        .id("window")
        .when(!cfg!(target_os = "macos"), art::behind)
        .font(letters())
        .size_full()
        .relative()
        .track_focus(focus)
        .on_key_down(|event: &KeyDownEvent, window, _| {
            if event.keystroke.key == "escape" {
                window.remove_window();
            }
        })
        .child(place((0., 0., wide, height)).child(art::bevel(true, art::PANEL)))
        .child(
            // Not behind the button, which would move the window too.
            place((0., 0., wide - 20., 15.))
                .child(place((7., 5., left - 10., 6.)).child(art::stripes()))
                .child(text((left, 1., name, 13.), LETTERS, 0xe8eaf5, title))
                .child(place((left + name, 5., wide - 23. - left - name, 6.)).child(art::stripes()))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
        )
        .child(
            button("close", (wide - 18., 3., 11., 10.))
                .child(art::icon(art::CLOSE, art::BRIGHT))
                .on_click(|_, window, _| window.remove_window()),
        )
}
