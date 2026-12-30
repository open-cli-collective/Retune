// Included only in the temporary instrumented release build.
#[tauri::command]
async fn study_record(app: tauri::AppHandle, value: String) -> Result<(), String> {
    use retune_app::api::PlaybackResource;
    let services = app.state::<AppState>().services.clone();
    let uri = std::env::var("RETUNE_STUDY_URI").map_err(|e| e.to_string())?;
    let cycles = std::env::var("RETUNE_STUDY_CYCLES")
        .unwrap_or_else(|_| "1".into())
        .parse::<usize>()
        .map_err(|e| e.to_string())?;
    let mut first = true;
    let events = std::iter::once("idle")
        .chain((0..cycles).flat_map(|_| ["playing", "played", "paused", "done"]));
    for event in events {
        match event {
            "playing" if first => {
                first = false;
                let track = PlaybackResource {
                    id: 1,
                    uri: uri.clone(),
                };
                playback_commands::play_tracks(
                    app.clone(),
                    Some(vec![track]),
                    None,
                    None,
                    Some(0),
                    None,
                )
                .await
                .map_err(|_| "play failed")?;
            }
            "playing" | "paused" => playback_commands::player_toggle(app.clone())
                .await
                .map_err(|_| "pause failed")?,
            _ => {}
        }
        let expected = matches!(event, "playing" | "played");
        for _ in 0..100 {
            if services.player().is_playing == expected {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let state = services.player();
        let marker = serde_json::json!({
            "event": event, "initialVisibility": value, "playing": state.is_playing,
            "position": state.elapsed,
        });
        println!("RETUNE_STUDY {}", marker);
        if event != "done" {
            tauri::async_runtime::spawn_blocking(|| {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).is_ok() && line.trim() == "next"
            })
            .await
            .map_err(|error| error.to_string())?
            .then_some(())
            .ok_or("Study stopped")?;
        }
    }
    Ok(())
}
