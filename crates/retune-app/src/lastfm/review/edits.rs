use super::*;
use std::sync::Arc;

/// Small changes that can be fully checked before touching the live session.
pub enum DraftEdit<'a> {
    #[cfg(test)]
    Options(PageOptions),
    Controls(ReviewControls),
    Rename(&'a str),
}

impl DraftEdit<'_> {
    pub fn publish(
        self,
        session: &mut Arc<LastFmImportSessionV2>,
        username: &str,
        spotify_account_id: &str,
        batch_id: u32,
        artist: &str,
        album: &str,
    ) -> Result<bool, String> {
        if session.lastfm_username != username
            || session
                .spotify_account_id
                .as_deref()
                .is_some_and(|bound| bound != spotify_account_id)
            || !review_phase_allowed(session.phase)
        {
            return Err("The Last.fm import is no longer active for this account or phase.".into());
        }
        let changed = match self {
            Self::Controls(controls) => {
                let options = controls.options(session, batch_id, artist, album, None)?;
                set_options(session, batch_id, artist, album, options)?
            }
            #[cfg(test)]
            Self::Options(options) => set_options(session, batch_id, artist, album, options)?,
            Self::Rename(name) => rename(session, batch_id, artist, album, name)?,
        };
        // Binding an older unbound import is itself a persisted change.
        if session.spotify_account_id.is_none() {
            Arc::make_mut(session).spotify_account_id = Some(spotify_account_id.to_owned());
            return Ok(true);
        }
        Ok(changed)
    }
}

fn set_options(
    session: &mut Arc<LastFmImportSessionV2>,
    batch_id: u32,
    artist: &str,
    album: &str,
    options: PageOptions,
) -> Result<bool, String> {
    options.validate()?;
    let Some((batch, rows)) = requested_detail(session, batch_id, artist, album) else {
        return Err("Unknown Last.fm import review batch.".into());
    };
    let collection_shaped = batch_is_collection_shaped(session, &batch, &rows);
    if is_converted_collection_batch(session, batch_id, album) && options.whole_album {
        return Err("Whole-album import is unavailable after switching to album matches.".into());
    }
    if collection_shaped
        && options.whole_album
        && !exact_album_match_for_rows(session, batch_id, &rows)
    {
        if !session.collection_album_matches.contains_key(&batch_id) {
            return Err(
                "Choose one supported Spotify album match before importing a collection as a whole album."
                    .into(),
            );
        }
        return Err(
            "Choose one coherent Spotify album before importing a collection as a whole album."
                .into(),
        );
    }
    let key = batch_options_key(batch_id);
    if session.page_options.get(&key) == Some(&options) {
        return Ok(false);
    }
    Arc::make_mut(session).page_options.insert(key, options);
    Ok(true)
}

fn rename(
    session: &mut Arc<LastFmImportSessionV2>,
    batch_id: u32,
    artist: &str,
    album: &str,
    name: &str,
) -> Result<bool, String> {
    let name = validated_batch_name(name)?;
    let Some(batch) = requested_batch(session, batch_id, artist, album) else {
        return Err("Unknown Last.fm import review batch.".into());
    };
    let Some(index) = session
        .batches
        .iter()
        .position(|candidate| candidate.page == batch.page)
    else {
        return Err("Unknown Last.fm import review batch.".into());
    };
    if session.batches[index].presentation_name.as_deref() == Some(name) {
        return Ok(false);
    }
    Arc::make_mut(session).batches[index].presentation_name = Some(name.to_owned());
    Ok(true)
}

pub(crate) fn validated_batch_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Batch name cannot be empty.".into());
    }
    if name
        .chars()
        .any(|character| character == '\n' || character == '\r')
    {
        return Err("Batch name cannot contain line breaks.".into());
    }
    if name.chars().count() > 120 {
        return Err("Batch name must be 120 characters or fewer.".into());
    }
    Ok(name)
}
