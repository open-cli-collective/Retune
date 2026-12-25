//! The smallest Retune frontend: plays the library, and prints what plays.
use retune_app::{
    api::{self, AppEvent, Background, Host, Services, Sort, TrackFilter},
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
            services
                .play_library(TrackFilter::default(), Sort::default(), None)
                .await?;
            services.wait_until_idle().await
        };
        let played = played.await;
        services.shutdown().await;
        played?;
        Ok(())
    })
}
