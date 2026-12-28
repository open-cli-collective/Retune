//! The Last.fm strip, and the light that shows the account while it is closed.
use crate::{
    art,
    label::{labelled, switch, width_of, width_of_lit},
    language::t,
    player::{place, text, Player, HEIGHT, WIDTH},
    words::words,
};
use gpui::{div, prelude::*, Context, Div, Task, Window};
use retune_app::{
    api::{LastFmState, SettingsPatch},
    tasks,
};
use std::sync::Arc;

pub const STRIP_HEIGHT: f32 = 38.;

#[derive(Default)]
pub struct Lastfm {
    pub open: bool,
    /// Unknown until it has been read from disk.
    pub state: Option<LastFmState>,
    finishing: bool,
    reading: Option<Task<()>>,
}

impl Lastfm {
    pub fn new(open: bool) -> Self {
        Self {
            open,
            ..Default::default()
        }
    }
}

impl Player {
    pub fn toggle_lastfm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lastfm.open = !self.lastfm.open;
        self.fit(window, cx);
        self.save_layout();
        cx.notify();
    }

    pub fn read_lastfm(&mut self, cx: &mut Context<Self>) {
        let services = Arc::clone(&self.services);
        let state = tasks::spawn(async move { services.lastfm().await });
        // Replaces a read that is still going, so an older answer never wins.
        self.lastfm.reading = Some(cx.spawn(async move |this, cx| {
            if let Ok(state) = state.await {
                let _ = this.update(cx, |this, cx| {
                    this.lastfm.state = Some(state);
                    cx.notify();
                });
            }
        }));
    }

    /// Coming back from the browser is the sign that Retune was allowed.
    pub fn finish_lastfm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let waiting = self.lastfm.state.as_ref().is_some_and(|fm| fm.pending);
        if !window.is_window_active() || !waiting || self.lastfm.finishing {
            return;
        }
        self.lastfm.finishing = true;
        let services = Arc::clone(&self.services);
        let finished = tasks::spawn(async move { services.finish_lastfm().await });
        cx.spawn(async move |this, cx| {
            let result = finished
                .await
                .unwrap_or_else(|error| Err(error.to_string().into()));
            let _ = this.update(cx, |this, cx| {
                this.lastfm.finishing = false;
                match result {
                    Ok(_) => this.say(t!("says-lastfm-connected"), cx),
                    // Someone who closed the strip has moved on.
                    Err(error) if this.lastfm.open => this.say(words(error), cx),
                    Err(_) => {}
                }
                this.read_lastfm(cx);
            });
        })
        .detach();
    }

    fn connected(&self) -> bool {
        self.lastfm.state.as_ref().is_some_and(|fm| fm.connected)
    }

    fn change_account(&mut self, cx: &mut Context<Self>) {
        if self.connected() {
            self.run(
                |on| async move { on.disconnect_lastfm().await.map(drop) },
                cx,
            );
        } else {
            self.run(|on| async move { on.connect_lastfm().await.map(drop) }, cx);
        }
    }

    fn toggle_scrobbling(&mut self, cx: &mut Context<Self>) {
        if !self.connected() {
            return self.say(t!("says-connect-lastfm-first"), cx);
        }
        let patch = SettingsPatch {
            lastfm_scrobbling: Some(!self.settings.lastfm_scrobbling),
            ..Default::default()
        };
        self.run(|on| async move { on.update_settings(patch).await }, cx);
    }

    /// Green when connected, fainter when it is not scrobbling, and gold when
    /// it needs something.
    pub fn lastfm_light(&self) -> u32 {
        match &self.lastfm.state {
            Some(fm) if fm.pending || fm.reconnect_required => art::GOLD,
            Some(fm) if fm.connected && self.settings.lastfm_scrobbling => art::GREEN,
            Some(fm) if fm.connected => art::FAINT,
            _ => art::DIM,
        }
    }

    pub fn lastfm_line(&self) -> String {
        let Some(fm) = &self.lastfm.state else {
            return t!("lastfm-loading");
        };
        let name = fm.username.as_deref().unwrap_or("Last.fm");
        match fm {
            _ if fm.pending => t!("lastfm-allow"),
            _ if fm.reconnect_required => t!("lastfm-signed-out"),
            _ if !fm.available => match &fm.problem {
                Some(problem) => words(problem.clone()).into(),
                None => t!("lastfm-not-available"),
            },
            _ if !fm.connected => t!("lastfm-not-connected"),
            _ if self.settings.lastfm_scrobbling => t!("lastfm-scrobbling", name = name),
            _ => t!("lastfm-connected", name = name),
        }
    }

    pub fn lastfm_strip(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let top = HEIGHT + self.playlist.height();
        let connected = self.connected();
        let name = t!("scrobble-switch");
        let account = match connected {
            true => t!("disconnect-button"),
            false => t!("connect-button"),
        };
        let scrobble = width_of_lit(&name, window).max(52.);
        let wide = width_of(&account, window).max(60.);
        div()
            .child(place((0., top, WIDTH, STRIP_HEIGHT)).child(art::bevel(true, art::PANEL)))
            .child(place((7., top + 6., 259., 13.)).child(art::bevel(false, art::LCD)))
            .child(text(
                (11., top + 6., 251., 13.),
                6.5,
                art::GREEN,
                self.lastfm_line(),
            ))
            .child(
                switch(
                    "scrobble",
                    (7., top + 21., scrobble, 13.),
                    name,
                    connected && self.settings.lastfm_scrobbling,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_scrobbling(cx))),
            )
            .child(
                labelled("account", (266. - wide, top + 21., wide, 13.), account)
                    .on_click(cx.listener(|this, _, _, cx| this.change_account(cx))),
            )
    }
}
