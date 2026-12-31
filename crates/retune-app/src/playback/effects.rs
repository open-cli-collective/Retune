//! One ordered persistence worker for listening facts and library play counts.
//! The host runs the worker and supplies its durable storage adapters.
use super::ListeningFact;
use crate::message::UserMessage;
use std::{future::Future, sync::Mutex};
use tokio::sync::{mpsc, watch};

#[derive(Clone, Debug)]
pub enum PlaybackDurableEffect {
    RecordPlay(String),
    Listening(ListeningFact),
}

enum Work {
    Effect(PlaybackDurableEffect),
    Barrier(tokio::sync::oneshot::Sender<()>),
}

pub struct PlaybackEffects {
    sender: Mutex<Option<mpsc::Sender<Work>>>,
    drained: watch::Receiver<bool>,
}

pub struct PlaybackWorker {
    receiver: mpsc::Receiver<Work>,
    drained: watch::Sender<bool>,
}

impl PlaybackEffects {
    pub fn channel() -> (Self, PlaybackWorker) {
        let (sender, receiver) = mpsc::channel(64);
        let (done, drained) = watch::channel(false);
        (
            Self {
                sender: Mutex::new(Some(sender)),
                drained,
            },
            PlaybackWorker {
                receiver,
                drained: done,
            },
        )
    }

    pub fn submit(&self, effect: PlaybackDurableEffect) -> Result<(), UserMessage> {
        let unavailable = "Playback persistence is unavailable.";
        self.sender
            .lock()
            .expect("playback effects sender mutex poisoned")
            .as_ref()
            .ok_or(unavailable)?
            .try_send(Work::Effect(effect))
            .map_err(|error| {
                match error {
                    mpsc::error::TrySendError::Full(_) => "Playback persistence queue is full.",
                    mpsc::error::TrySendError::Closed(_) => unavailable,
                }
                .into()
            })
    }

    /// Wait for previously accepted plays without stopping the player.
    pub async fn flush(&self) -> Result<(), UserMessage> {
        let (send, drained) = tokio::sync::oneshot::channel();
        self.sender
            .lock()
            .expect("playback effects sender mutex poisoned")
            .as_ref()
            .ok_or("Playback is shutting down.")?
            .try_send(Work::Barrier(send))
            .map_err(|_| "Could not flush playback. Try again after playback stops.")?;
        drained
            .await
            .map_err(|_| "Playback stopped before flushing.".into())
    }

    /// Closing the sole sender orders all accepted work before completion.
    /// Concurrent callers and callers retrying after a timeout share the result.
    pub async fn shutdown(&self) -> Result<(), UserMessage> {
        self.sender
            .lock()
            .expect("playback effects sender mutex poisoned")
            .take();
        self.drained
            .clone()
            .wait_for(|done| *done)
            .await
            .map(|_| ())
            .map_err(|_| "Playback persistence stopped before draining.".into())
    }
}

impl PlaybackWorker {
    pub async fn run<F: Future<Output = ()>>(
        mut self,
        mut handle: impl FnMut(PlaybackDurableEffect) -> F,
    ) {
        while let Some(effect) = self.receiver.recv().await {
            match effect {
                Work::Effect(effect) => handle(effect).await,
                Work::Barrier(done) => {
                    let _ = done.send(());
                }
            }
        }
        self.drained.send_replace(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    fn play() -> PlaybackDurableEffect {
        PlaybackDurableEffect::RecordPlay("file:///song.mp3".into())
    }

    #[tokio::test]
    async fn full_queue_drains_once_and_rejects_late_submissions() {
        let (effects, worker) = PlaybackEffects::channel();
        for _ in 0..64 {
            effects.submit(play()).unwrap();
        }
        assert_eq!(
            effects.submit(play()).unwrap_err().message,
            "Playback persistence queue is full."
        );
        let mut count = 0;
        let run = worker.run(|_| {
            count += 1;
            std::future::ready(())
        });
        let ((), first, second) = tokio::join!(run, effects.shutdown(), effects.shutdown());
        first.unwrap();
        second.unwrap();
        effects.shutdown().await.unwrap();
        assert_eq!(count, 64);
        assert!(effects.submit(play()).is_err());
    }

    #[tokio::test]
    async fn lost_worker_is_not_a_successful_drain() {
        let (effects, worker) = PlaybackEffects::channel();
        effects.submit(play()).unwrap();
        drop(worker);
        assert!(effects
            .submit(play())
            .unwrap_err()
            .message
            .contains("unavailable"));
        assert!(effects.shutdown().await.is_err());
    }
    #[tokio::test]
    async fn successful_submit_is_always_ordered_before_shutdown() {
        for _ in 0..32 {
            let (effects, worker) = PlaybackEffects::channel();
            let effects = Arc::new(effects);
            let processed = Arc::new(AtomicBool::new(false));
            let worker_processed = Arc::clone(&processed);
            tokio::spawn(worker.run(move |_| {
                worker_processed.store(true, Ordering::Release);
                std::future::ready(())
            }));
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let submit = {
                let effects = Arc::clone(&effects);
                let barrier = Arc::clone(&barrier);
                tokio::task::spawn_blocking(move || {
                    barrier.wait();
                    effects.submit(PlaybackDurableEffect::RecordPlay("file:///song.mp3".into()))
                })
            };
            let shutdown = {
                let effects = Arc::clone(&effects);
                let barrier = Arc::clone(&barrier);
                tokio::task::spawn(async move {
                    tokio::task::spawn_blocking(move || barrier.wait())
                        .await
                        .unwrap();
                    effects.shutdown().await.unwrap();
                })
            };
            let submitted = submit.await.unwrap().is_ok();
            shutdown.await.unwrap();
            assert_eq!(processed.load(Ordering::Acquire), submitted);
        }
    }
}
