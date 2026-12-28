use super::*;
use crate::message::{MessageCode, UserMessage};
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
    ) -> Result<bool, UserMessage> {
        if session.lastfm_username != username
            || session
                .spotify_account_id
                .as_deref()
                .is_some_and(|bound| bound != spotify_account_id)
            || !review_phase_allowed(session.phase)
        {
            return Err(MessageCode::ImportNotActive
                .saying("The Last.fm import is no longer active for this account or phase."));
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
) -> Result<bool, UserMessage> {
    options.validate()?;
    let Some((batch, rows)) = requested_detail(session, batch_id, artist, album) else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    let collection_shaped = batch_is_collection_shaped(session, &batch, &rows);
    if is_converted_collection_batch(session, batch_id, album) && options.whole_album {
        return Err(MessageCode::ImportUsesAlbumMatches
            .saying("Whole-album import is unavailable after switching to album matches."));
    }
    if collection_shaped
        && options.whole_album
        && !exact_album_match_for_rows(session, batch_id, &rows)
    {
        if !session.collection_album_matches.contains_key(&batch_id) {
            return Err(MessageCode::ImportAlbumNeeded.into());
        }
        return Err(MessageCode::ImportAlbumNeeded.saying(
            "Choose one coherent Spotify album before importing a collection as a whole album.",
        ));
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
) -> Result<bool, UserMessage> {
    let name = validated_batch_name(name)?;
    let Some(batch) = requested_batch(session, batch_id, artist, album) else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    let Some(index) = session
        .batches
        .iter()
        .position(|candidate| candidate.page == batch.page)
    else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    if session.batches[index].presentation_name.as_deref() == Some(name) {
        return Ok(false);
    }
    Arc::make_mut(session).batches[index].presentation_name = Some(name.to_owned());
    Ok(true)
}

pub(crate) fn validated_batch_name(name: &str) -> Result<&str, UserMessage> {
    let name = name.trim();
    if name.is_empty() {
        return Err(MessageCode::ImportNameInvalid.saying("Batch name cannot be empty."));
    }
    if name
        .chars()
        .any(|character| character == '\n' || character == '\r')
    {
        return Err(MessageCode::ImportNameInvalid.saying("Batch name cannot contain line breaks."));
    }
    if name.chars().count() > 120 {
        return Err(
            MessageCode::ImportNameInvalid.saying("Batch name must be 120 characters or fewer.")
        );
    }
    Ok(name)
}
