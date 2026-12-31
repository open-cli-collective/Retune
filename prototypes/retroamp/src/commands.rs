//! What the menus ask of the player. Each says how it ended.
use crate::{browser::Tab, language::t, menus::RETUNE, player::Player, words::words};
use gpui::{Context, PathPromptOptions, PromptLevel, Window};
use retune_app::api::{BackupImport, Services, UserMessage};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

impl Player {
    pub fn play_or_pause(&mut self, cx: &mut Context<Self>) {
        match self.state.is_playing {
            true => self.pause(cx),
            false => self.play(cx),
        }
    }

    fn is_connected(&self) -> bool {
        self.connection.as_ref().is_some_and(|to| to.connected)
    }

    pub fn connect_spotify(&mut self, cx: &mut Context<Self>) {
        if self.settings.spotify_client_id.trim().is_empty() {
            // The steps are there.
            return self.show_library(Some(Tab::Spotify), cx);
        }
        self.say(t!("says-continue-in-browser"), cx);
        self.ask(
            |on| async move { on.connect_spotify().await },
            |this, (), cx| this.say(t!("says-spotify-connected"), cx),
            cx,
        );
    }

    pub fn disconnect_spotify(&mut self, cx: &mut Context<Self>) {
        self.ask(
            |on| async move { on.disconnect_spotify().await },
            |this, (), cx| this.say(t!("says-spotify-disconnected"), cx),
            cx,
        );
    }

    /// Retune's own, which works on what is open here.
    pub fn open_importer(&mut self, cx: &mut Context<Self>) {
        self.say(t!("says-opening-importer"), cx);
        self.ask(
            |on| async move { on.open_importer(RETUNE).await },
            |this, (), cx| this.say(t!("says-importer-open"), cx),
            cx,
        );
    }

    pub fn sync_spotify(&mut self, cx: &mut Context<Self>) {
        if !self.is_connected() {
            self.say(t!("says-connect-spotify-first"), cx);
            return self.show_library(Some(Tab::Spotify), cx);
        }
        self.syncing = true;
        self.say(t!("says-syncing"), cx);
        // What went wrong is the answer, too.
        let sync = |on: Arc<Services>| async move { Ok(sync(&on).await) };
        let done = |this: &mut Self, synced: Result<_, _>, cx: &mut Context<Self>| {
            this.syncing = false;
            let how = match synced {
                Ok(Synced::Already) => t!("says-syncing-already").into(),
                Ok(Synced::Later) => t!("says-sync-waits").into(),
                Ok(Synced::Now) => t!("says-synced").into(),
                Err(error) => words(error),
            };
            this.say(how, cx);
        };
        self.ask(sync, done, cx);
    }

    pub fn offer_relink(&self, window: &mut Window, cx: &mut Context<Self>) {
        let answers = [t!("relink-action"), t!("cancel-button")];
        let choice = window.prompt(
            PromptLevel::Info,
            &t!("relink-question"),
            None,
            &answers.each_ref().map(String::as_str),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if choice.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| this.relink_music(window, cx));
            }
        })
        .detach();
    }

    pub fn relink_music(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("relink-action").into()),
        });
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.ask(
                    move |on| async move { on.locate_music_folder(path).await },
                    move |_, plan, cx| {
                        let detail = t!(
                            "relink-detail",
                            matched = plan.matched(),
                            missing = plan.missing(),
                            conflicts = plan.conflicts()
                        );
                        let detail = format!("{detail}\n\n{}", plan.example());
                        let mut answers = vec![t!("cancel-button")];
                        if plan.matched() > 0 {
                            answers.insert(0, t!("relink-action"));
                        }
                        let Ok(answer) = window.update(cx, |_, w, cx| {
                            w.prompt(
                                PromptLevel::Info,
                                &t!("relink-folder"),
                                Some(&detail),
                                &answers.iter().map(String::as_str).collect::<Vec<_>>(),
                                cx,
                            )
                        }) else {
                            return;
                        };
                        cx.spawn(async move |this, cx| {
                            if answer.await == Ok(0) && plan.matched() > 0 {
                                let _ = this.update(cx, |this, cx| {
                                    this.ask(
                                        move |on| async move { on.relink_music(plan).await },
                                        |this, count, cx| {
                                            this.say(t!("relink-done", count = count), cx)
                                        },
                                        cx,
                                    )
                                });
                            }
                        })
                        .detach();
                    },
                    cx,
                )
            });
        })
        .detach();
    }

    pub fn back_up_retune(&mut self, cx: &mut Context<Self>) {
        let folder = std::env::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some("Retune Backup.zip"));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                let _ = this.update(cx, |this, cx| {
                    this.ask(
                        move |on| async move { on.back_up_retune(path).await },
                        |this, (), cx| this.say(t!("backup-saved"), cx),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    pub fn restore_retune(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("restore-button").into()),
        });
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.ask(
                    move |on| async move { on.inspect_retune_backup(path).await },
                    move |_, backup, cx| {
                        let detail = t!(
                            "restore-detail",
                            date = backup.date.clone(),
                            count = backup.tracks,
                            account = backup.account_label()
                        );
                        let answers = [t!("replace-button"), t!("cancel-button")];
                        let Ok(answer) = window.update(cx, |_, w, cx| {
                            w.prompt(
                                PromptLevel::Warning,
                                &t!("backup-label"),
                                Some(&detail),
                                &answers.each_ref().map(String::as_str),
                                cx,
                            )
                        }) else {
                            return;
                        };
                        cx.spawn(async move |this, cx| {
                            if answer.await == Ok(0) {
                                let _ = this.update(cx, |this, cx| {
                                    this.ask(
                                            move |on| async move {
                                                on.stage_retune_restore(backup).await
                                            },
                                            |_, (), cx| cx.quit(),
                                            cx,
                                        )
                                });
                            }
                        })
                        .detach();
                    },
                    cx,
                )
            });
        })
        .detach();
    }

    pub fn export_library(&mut self, cx: &mut Context<Self>) {
        let home = std::env::home_dir().unwrap_or_default();
        let documents = Some(home.join("Documents")).filter(|folder| folder.is_dir());
        let folder = documents.unwrap_or(home);
        let chosen = cx.prompt_for_new_path(&folder, Some(&t!("export-file-name")));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(file))) = chosen.await {
                let _ = this.update(cx, |this, cx| this.export_to(file, cx));
            }
        })
        .detach();
    }

    pub fn export_to(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let name = name(&file);
        self.ask(
            move |on| async move { on.export_backup(file).await },
            move |this, (), cx| this.say(t!("says-exported", file = name), cx),
            cx,
        );
    }

    /// Either adds a backup to the library, or replaces everything with it.
    pub fn import_library(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(match replace {
                true => t!("restore-button").into(),
                false => t!("merge-button").into(),
            }),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(files))) = chosen.await else {
                return;
            };
            let Some(file) = files.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.import_from(file, replace, window, cx);
            });
        })
        .detach();
    }

    pub fn import_from(
        &mut self,
        file: PathBuf,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let window = window.window_handle();
        let read = move |on: Arc<Services>| async move { on.read_backup(file, replace).await };
        let ask_first = move |this: &mut Self, backup: BackupImport, cx: &mut Context<Self>| {
            let tracks = backup.track_count();
            let sure = backup.replaces_library().then(|| {
                let title = t!("replace-question");
                let detail = t!("replace-detail", count = tracks);
                let answers = [t!("replace-button"), t!("cancel-button")];
                window.update(cx, |_, window, cx| {
                    window.prompt(
                        PromptLevel::Warning,
                        &title,
                        Some(&detail),
                        &answers.each_ref().map(String::as_str),
                        cx,
                    )
                })
            });
            this.asking = sure.is_some();
            cx.spawn(async move |this, cx| {
                let sure = match sure {
                    None => true,
                    Some(Ok(answer)) => answer.await == Ok(0),
                    Some(Err(_)) => false,
                };
                let _ = this.update(cx, |this, cx| {
                    this.asking = false;
                    if sure {
                        this.apply_backup(backup, cx);
                    }
                });
            })
            .detach();
        };
        self.ask(read, ask_first, cx);
    }

    pub fn apply_backup(&mut self, backup: BackupImport, cx: &mut Context<Self>) {
        let tracks = backup.track_count();
        let done = match backup.replaces_library() {
            true => t!("says-restored", count = tracks),
            false => t!("says-merged", count = tracks),
        };
        self.ask(
            move |on| async move { on.apply_backup(backup).await },
            move |this, (), cx| this.say(done, cx),
            cx,
        );
    }
}

enum Synced {
    Now,
    Later,
    /// By itself, before someone asked.
    Already,
}

async fn sync(on: &Arc<Services>) -> Result<Synced, UserMessage> {
    // A second one would answer at once.
    if on.sync_status().await?.running {
        return Ok(Synced::Already);
    }
    on.sync_spotify().await?;
    // Spotify can refuse without an error.
    let refused = on.sync_status().await?.cooldown.is_some();
    Ok(match refused {
        true => Synced::Later,
        false => Synced::Now,
    })
}

fn name(file: &Path) -> String {
    let name = file.file_name().unwrap_or(file.as_os_str());
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        menus,
        player::tests::{songs, Rig},
    };
    use retune_app::tasks;

    fn import(rig: &mut Rig, file: &Path, replace: bool) {
        let file = file.to_owned();
        rig.with(|this, window, cx| this.import_from(file, replace, window, cx));
    }

    #[test]
    fn a_library_can_be_exported_merged_and_restored() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("Mine.json");
        let mut rig = Rig::open();
        let music = songs([1, 1]);
        let added = rig.services.import_local_files(vec![music.path().into()]);
        assert_eq!(tasks::block_on(added).unwrap().added.len(), 2);
        let to = file.clone();
        rig.with(|this, _, cx| this.export_to(to, cx));
        rig.wait_to_say("Library exported to Mine.json");

        let mut other = Rig::open();
        import(&mut other, &file, false);
        other.wait_to_say("Merged a library of 2 tracks");
        assert!(other.services.has_music());

        // Nothing changes before the user agrees.
        let mut third = Rig::open();
        import(&mut third, &file, true);
        third.wait("the question", |player| player.asking);
        assert!(!third.services.has_music());
        let backup = third.services.read_backup(file.clone(), true);
        let backup = tasks::block_on(backup).unwrap();
        third.with(|this, _, cx| this.apply_backup(backup, cx));
        third.wait_to_say("Library restored: 2 tracks");
        assert!(third.services.has_music());

        std::fs::write(&file, "no library").unwrap();
        import(&mut third, &file, true);
        third.wait("why not", |player| {
            let said = player.message.as_ref();
            said.is_some_and(|text| !text.starts_with("Library"))
        });
    }

    #[test]
    fn the_menus_play_and_pause() {
        let mut rig = Rig::open();
        let music = songs([60]);
        let added = rig.services.import_local_files(vec![music.path().into()]);
        tasks::block_on(added).unwrap();
        rig.menu(menus::PlayPause);
        rig.wait("music", |player| player.state.is_playing);
        rig.menu(menus::PlayPause);
        rig.wait("silence", |player| !player.state.is_playing);
        assert!(rig.read(|player| player.state.uri.is_some()));
    }

    #[test]
    fn without_an_account_the_menus_lead_to_spotify() {
        let mut rig = Rig::open();
        rig.wait("the account", |player| player.connection.is_some());
        rig.menu(menus::SyncSpotify);
        rig.wait_to_say("Connect Spotify first");
        rig.wait("the steps", |player| player.library.is_some());
        let library = rig.read(|player| player.library).unwrap();
        let tab = rig
            .cx
            .update(|cx| library.read_with(cx, |library, _| library.tab));
        assert_eq!(tab.unwrap(), Tab::Spotify);
    }
}
