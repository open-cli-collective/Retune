//! The smallest Retune frontend: plays the library, and prints what plays.
use retune_app::{
    api::{self, AppEvent, Background, Host, PlayOutcome, Services, Sort, TrackFilter},
    tasks,
};
use std::{path::PathBuf, sync::Arc};

type Error = Box<dyn std::error::Error + Send + Sync>;

fn main() -> Result<(), Error> {
    let folder = PathBuf::from(std::env::args_os().nth(1).ok_or("Name a data folder.")?);
    let host = Host {
        version: env!("CARGO_PKG_VERSION").into(),
        development_credentials: true,
        lastfm: None,
        events: Arc::new(|event| {
            if let AppEvent::Player(state) = event {
                if let Some(title) = state.name {
                    println!("{title}, {} s", state.elapsed);
                }
            }
            Ok(())
        }),
        open_url: Arc::new(|url| {
            println!("Open {url}");
            Ok(())
        }),
    };
    let services = Services::open(api::load(&folder, Default::default())?, host)?;
    tasks::block_on(async {
        services.start(Background::OnDemand);
        services.ready().await;
        let played = async {
            let play = services.play_library(TrackFilter::default(), Sort::default(), None);
            // Before a track plays, there is nothing to wait for.
            match services.until_started(play).await? {
                PlayOutcome::Started => services.wait_until_idle().await,
                PlayOutcome::Connect => Err("Connect Spotify first.".into()),
                PlayOutcome::PlaybackAuthorizationRequired(_) => {
                    Err("Allow Spotify playback first.".into())
                }
            }
        };
        let played = played.await;
        services.shutdown().await;
        played?;
        Ok(())
    })
}
