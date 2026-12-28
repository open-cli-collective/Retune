//! Leaving to another frontend, and going on where one left off.
use super::Services;
use crate::{
    handover,
    message::{MessageCode, UserMessage},
};
use std::sync::Arc;

impl Services {
    /// Starts another installed frontend, by the name of its program, to go on
    /// with what is playing. Quit after this, with `shutdown`: the other one
    /// waits for that. If this fails, playback goes on here.
    pub async fn switch_to(self: &Arc<Self>, program: &str) -> Result<(), UserMessage> {
        let switching = self.switching.try_lock();
        let Ok(switching) = switching else {
            return Err(MessageCode::PlayerAlreadyOpening.into());
        };
        let name = program.to_owned();
        let installed =
            crate::tasks::spawn_blocking(move || handover::installed_frontend(&name).is_some());
        if !installed.await.map_err(|error| error.to_string())? {
            return Err(MessageCode::PlayerNotInstalled {
                program: program.to_owned(),
            }
            .into());
        }
        let client = self.provider().ok();
        let session = self.playback.hand_over(client.as_deref()).await?;
        let folder = self.app_data_dir.clone();
        let name = program.to_owned();
        let started =
            crate::tasks::spawn_blocking(move || handover::leave(&folder, &name, session))
                .await
                .map_err(|error| error.to_string().into())
                .and_then(|started| started);
        if started.is_err() {
            self.playback.keep();
            self.take_over().await;
        } else {
            std::mem::forget(switching);
        }
        started
    }

    /// Makes this the frontend that opens next time. Call it once the window
    /// is there, so that one which cannot open is never chosen.
    pub async fn remember_frontend(&self) -> Result<(), UserMessage> {
        let folder = self.app_data_dir.clone();
        let _ = crate::tasks::spawn_blocking(move || handover::opened(&folder)).await;
        let name = handover::own_name().ok_or("This program has no name.")?;
        if self.settings.shared().frontend == name {
            return Ok(());
        }
        self.settings
            .mutate(
                |settings| {
                    settings.frontend = name;
                    Ok(())
                },
                |_, _| Ok(()),
            )
            .await?;
        Ok(())
    }

    pub(super) async fn take_over(self: &Arc<Self>) {
        let done = self
            .requests()
            .take_over(|effect| self.handle_playback(effect))
            .await;
        if let Err(error) = done {
            let cause = error.into();
            self.notify_error(MessageCode::PlaybackNotResumed { cause });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lastfm::{connection, importer},
        playback::SnapshotTrack,
    };

    #[tokio::test]
    async fn only_one_switch_runs_at_a_time() {
        let data = tempfile::tempdir().unwrap();
        let services = Arc::new(Services::for_test(
            data.path(),
            Default::default(),
            Default::default(),
            connection::Service::new_for_test(data.path(), true, false),
            importer::Service::new(data.path()),
        ));
        let track = SnapshotTrack {
            id: 1,
            uri: "spotify:track:one".into(),
            name: "One".into(),
            art: String::new(),
            alb: String::new(),
            duration_secs: 60,
        };
        services.playback.set_test_queue(vec![track].into()).await;
        services.playback.stop(None).await.unwrap();

        // An empty file next to this program is there, but does not start.
        let own = std::env::current_exe().unwrap().canonicalize().unwrap();
        let broken = tempfile::Builder::new()
            .suffix(std::env::consts::EXE_SUFFIX)
            .tempfile_in(own.parent().unwrap())
            .unwrap();
        let name = broken.path().file_stem().unwrap().to_str().unwrap();
        let (first, second) = tokio::join!(services.switch_to(name), services.switch_to(name));
        let not_started = MessageCode::PlayerNotStarted {
            program: name.into(),
        };
        assert_eq!(first.unwrap_err().reason, not_started);
        assert_eq!(
            second.unwrap_err().reason,
            MessageCode::PlayerAlreadyOpening
        );
        assert_eq!(services.playback.queue().await.len(), 1, "it goes on here");
        assert!(!data.path().join("handover.json").exists());
        let again = services.switch_to(name).await;
        assert_eq!(again.unwrap_err().reason, not_started);
    }
}
