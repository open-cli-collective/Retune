//! Background work for hosts that are not async themselves. A GUI or CLI can
//! call services from any thread: work runs on the host's Tokio runtime when
//! it supplies one, or on a shared runtime started on first use.
use std::{future::Future, sync::OnceLock};
use tokio::{
    runtime::{Builder, Handle, Runtime},
    task::JoinHandle,
};

static HANDLE: OnceLock<Handle> = OnceLock::new();

/// Call before creating services. Returns false if work has already started.
pub fn use_runtime(handle: Handle) -> bool {
    HANDLE.set(handle).is_ok()
}

fn handle() -> &'static Handle {
    static OWNED: OnceLock<Runtime> = OnceLock::new();
    HANDLE.get_or_init(|| {
        OWNED
            .get_or_init(|| {
                Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("could not start the Tokio runtime")
            })
            .handle()
            .clone()
    })
}

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    handle().spawn(future)
}

pub fn spawn_blocking<R: Send + 'static>(
    work: impl FnOnce() -> R + Send + 'static,
) -> JoinHandle<R> {
    handle().spawn_blocking(work)
}

/// For synchronous callers only. Panics inside an async task.
pub fn block_on<F: Future>(future: F) -> F::Output {
    handle().block_on(future)
}

#[cfg(test)]
mod tests {
    #[test]
    fn synchronous_hosts_can_start_timed_and_blocking_work() {
        let result = super::block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            super::spawn(async { super::spawn_blocking(|| 7).await.unwrap() })
                .await
                .unwrap()
        });
        assert_eq!(result, 7);
    }
}
