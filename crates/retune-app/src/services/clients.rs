//! Additional observers share one bounded event history. A receiver never
//! holds the data folder open or takes ownership of a host action.
use super::{AppEvent, Services};
use std::sync::{Arc, OnceLock};
use tokio::sync::broadcast::{self, error::RecvError};

const HISTORY: usize = 64;

#[derive(Default)]
pub(super) struct Clients(OnceLock<broadcast::Sender<Arc<AppEvent>>>);

impl Clients {
    pub(super) fn publish(&self, event: &AppEvent) {
        if let Some(events) = self.0.get() {
            if events.receiver_count() != 0 {
                let _ = events.send(Arc::new(event.clone()));
            }
        }
    }
}

/// A cursor into events since this client subscribed.
pub struct ClientEvents(broadcast::Receiver<Arc<AppEvent>>);

pub enum ClientUpdate {
    Event(Arc<AppEvent>),
    /// Refresh state from Services. The count is the number of events lost.
    Missed(u64),
}

impl ClientEvents {
    /// Ends when the last Services owner leaves and queued events are read.
    pub async fn next(&mut self) -> Option<ClientUpdate> {
        match self.0.recv().await {
            Ok(event) => Some(ClientUpdate::Event(event)),
            Err(RecvError::Lagged(count)) => Some(ClientUpdate::Missed(count)),
            Err(RecvError::Closed) => None,
        }
    }
}

impl Services {
    /// Subscribe before the client's first read. The original Host remains
    /// responsible for prompts, opening URLs and shutting down the application.
    pub fn subscribe_events(&self) -> ClientEvents {
        let events = self.clients.0.get_or_init(|| broadcast::channel(HISTORY).0);
        ClientEvents(events.subscribe())
    }
}
