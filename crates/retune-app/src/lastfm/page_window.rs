//! Concurrent Last.fm fetches with strictly ordered durable checkpoints.
use super::history::ParsedRecentTracksPage;
use crate::message::UserMessage;
use std::future::Future;
use tokio::task::JoinHandle;

const LASTFM_PAGE_WINDOW_SIZE: u32 = 4;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FetchFailure {
    AccountMismatch(UserMessage),
    Retryable(UserMessage),
    Permanent(UserMessage),
}

pub type SourcePageFetchResult = Result<ParsedRecentTracksPage, FetchFailure>;

#[derive(Debug, PartialEq, Eq)]
pub enum WindowFailure {
    Fetch(FetchFailure),
    Checkpoint(UserMessage),
}

// Dropping a JoinHandle alone detaches its task. Keep even the currently
// awaited request owned until it completes so cancellation aborts it too.
struct Request(JoinHandle<SourcePageFetchResult>);
impl Drop for Request {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn fetch_window<F, Fut, C, CFut>(
    next_page: u32,
    total_pages: u32,
    fetch: F,
    mut checkpoint: C,
) -> Result<Vec<u32>, WindowFailure>
where
    F: Fn(u32) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = SourcePageFetchResult> + Send + 'static,
    C: FnMut(u32, ParsedRecentTracksPage) -> CFut,
    CFut: Future<Output = Result<(), UserMessage>>,
{
    let pages = source_page_window(next_page, total_pages);
    if pages.is_empty() {
        return Err(WindowFailure::Checkpoint(
            "Last.fm import page window is empty.".into(),
        ));
    }
    let requests: Vec<_> = pages
        .iter()
        .copied()
        .map(|page| {
            let fetch = fetch.clone();
            Request(tokio::spawn(async move { fetch(page).await }))
        })
        .collect();
    for (&page, mut request) in pages.iter().zip(requests) {
        let parsed = (&mut request.0)
            .await
            .map_err(|e| {
                WindowFailure::Fetch(FetchFailure::Permanent(
                    format!("Last.fm page fetch task stopped: {e}").into(),
                ))
            })?
            .map_err(WindowFailure::Fetch)?;
        checkpoint(page, parsed)
            .await
            .map_err(WindowFailure::Checkpoint)?;
    }
    Ok(pages)
}
pub fn source_page_window(next_page: u32, total_pages: u32) -> Vec<u32> {
    if next_page == 0 || next_page > total_pages {
        return Vec::new();
    }
    (next_page.saturating_sub(LASTFM_PAGE_WINDOW_SIZE - 1).max(1)..=next_page)
        .rev()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    struct Live(tokio::sync::mpsc::UnboundedSender<()>);
    impl Drop for Live {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[tokio::test]
    async fn cancelling_the_coordinator_aborts_current_and_pending_requests() {
        let (began, mut started) = unbounded_channel();
        let (ended, mut dropped) = unbounded_channel();
        let coordinator = tokio::spawn(fetch_window(
            4,
            4,
            move |_| {
                let began = began.clone();
                let ended = ended.clone();
                async move {
                    let _live = Live(ended);
                    began.send(()).unwrap();
                    std::future::pending().await
                }
            },
            |_, _| std::future::ready(Ok(())),
        ));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            for _ in 0..4 {
                started.recv().await.unwrap();
            }
            coordinator.abort();
            assert!(coordinator.await.unwrap_err().is_cancelled());
            for _ in 0..4 {
                dropped.recv().await.unwrap();
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn checkpoint_failure_keeps_only_the_acknowledged_prefix() {
        let mut seen = vec![];
        let result = fetch_window(
            4,
            4,
            |page| async move {
                Ok(ParsedRecentTracksPage {
                    page,
                    ..Default::default()
                })
            },
            |page, parsed| {
                assert_eq!(parsed.page, page);
                seen.push(page);
                std::future::ready(if page == 3 {
                    Err("disk full".into())
                } else {
                    Ok(())
                })
            },
        )
        .await;
        assert_eq!(result, Err(WindowFailure::Checkpoint("disk full".into())));
        assert_eq!(seen, [4, 3]);
    }
}
