//! Shows the player that is open when the user starts Retune once more. macOS
//! does that itself, and Retune's window has the single-instance plugin. Any other
//! frontend is a program that the desktop does not connect with Retune's icon.
#[cfg(target_os = "linux")]
use std::os::{
    linux::net::SocketAddrExt,
    unix::net::{SocketAddr, UnixListener, UnixStream},
};
use std::path::Path;

/// Calls `show` on a thread of its own each time that this data folder is opened
/// again. Does nothing except on Linux.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
pub fn when_opened_again(data_folder: &Path, show: impl Fn() + Send + 'static) {
    #[cfg(target_os = "linux")]
    match address(data_folder).and_then(|address| UnixListener::bind_addr(&address)) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for asked in listener.incoming() {
                    match asked {
                        Ok(_) => show(),
                        Err(error) => return log::warn!("No longer shown when opened: {error}"),
                    }
                }
            });
        }
        Err(error) => log::warn!("Not shown when opened again: {error}"),
    }
}

/// Asks the player that has this data folder open to show its window. Returns
/// whether there is one. Not for a program that a player switches to: that one is
/// about to quit.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
pub fn show_open_player(data_folder: &Path) -> bool {
    #[cfg(target_os = "linux")]
    return !crate::handover::is_successor()
        && address(data_folder)
            .and_then(|address| UnixStream::connect_addr(&address))
            .is_ok();
    #[cfg(not(target_os = "linux"))]
    false
}

/// A name without a file, so none is left behind.
#[cfg(target_os = "linux")]
fn address(data_folder: &Path) -> std::io::Result<SocketAddr> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    data_folder.canonicalize()?.hash(&mut hasher);
    SocketAddr::from_abstract_name(format!("retune-player-{:016x}", hasher.finish()))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn only_the_player_with_this_folder_is_shown() {
        let (folder, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        assert!(!show_open_player(folder.path()));

        let (send, shown) = mpsc::channel();
        when_opened_again(folder.path(), move || send.send(()).unwrap());
        for _ in 0..2 {
            assert!(show_open_player(folder.path()));
            shown.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert!(!show_open_player(other.path()));
        assert!(shown.try_recv().is_err());
    }
}
