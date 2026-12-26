//! Leaving to another frontend, and going on where one left off.
use super::Services;
use crate::handover;
use std::sync::Arc;

impl Services {
    /// Starts another installed frontend, by the name of its program, to go on
    /// with what is playing. Quit after this, with `shutdown`: the other one
    /// waits for that. If this fails, playback goes on here.
    pub async fn switch_to(self: &Arc<Self>, program: &str) -> Result<(), String> {
        let name = program.to_owned();
        let installed =
            crate::tasks::spawn_blocking(move || handover::installed_frontend(&name).is_some());
        if !installed.await.map_err(|error| error.to_string())? {
            return Err(format!("{program} is not installed next to this program."));
        }
        let client = self.provider().ok();
        let session = self.playback.hand_over(client.as_deref()).await?;
        let folder = self.app_data_dir.clone();
        let name = program.to_owned();
        let started =
            crate::tasks::spawn_blocking(move || handover::leave(&folder, &name, session))
                .await
                .map_err(|error| error.to_string())
                .and_then(|started| started);
        if started.is_err() {
            self.playback.keep();
            self.take_over().await;
        }
        started
    }

    /// Makes this the frontend that opens next time. Call it once the window
    /// is there, so that one which cannot open is never chosen.
    pub async fn remember_frontend(&self) -> Result<(), String> {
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
            self.notify_error(format!("Could not go on with what was playing: {error}"));
        }
    }
}
