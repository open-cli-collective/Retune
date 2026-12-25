use std::path::PathBuf;

use lofty::{
    config::WriteOptions,
    picture::{MimeType, Picture},
    tag::{Accessor, Tag, TagExt, TagType},
};
use retune_audio::{AudioError, read_artwork, read_basic_tags, read_tags};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn known_tags_and_artwork_are_read() {
    for name in [
        "cc0-audio-tagged.mp3",
        "cc0-audio-tagged.flac",
        "cc0-audio-tagged.m4a",
    ] {
        let tags = read_tags(fixture(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(read_artwork(fixture(name)).unwrap(), tags.artwork, "{name}");
        assert_eq!(tags.title.as_deref(), Some("Fixture Song"), "{name}");
        assert_eq!(tags.artist.as_deref(), Some("Fixture Artist"), "{name}");
        assert_eq!(tags.album.as_deref(), Some("Fixture Album"), "{name}");
        assert_eq!(tags.genre.as_deref(), Some("Fixture Genre"), "{name}");
        assert_eq!(tags.track_no, Some(7), "{name}");
        assert_eq!(tags.disc_no, Some(2), "{name}");
        assert!((tags.duration.as_secs_f64() - 2.4).abs() <= 0.5, "{name}");

        if name.ends_with(".m4a") {
            assert!(tags.artwork.is_none(), "{name}");
        } else {
            let artwork = tags
                .artwork
                .as_ref()
                .unwrap_or_else(|| panic!("{name}: artwork"));
            assert!(
                artwork.mime.as_deref() == Some("image/png")
                    || artwork.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                "{name}: artwork is not PNG"
            );
        }
    }
}

#[test]
fn artwork_is_read_from_every_tagged_container_lofty_supports() {
    let dir = tempfile::tempdir().unwrap();
    let png = read_tags(fixture("cc0-audio-tagged.mp3"))
        .unwrap()
        .artwork
        .unwrap()
        .bytes;
    for (source, tag_type) in [
        ("cc0-audio-aac-lc.aac", TagType::Id3v2),
        ("cc0-audio.aiff", TagType::Id3v2),
        ("cc0-audio-vorbis.ogg", TagType::VorbisComments),
        ("cc0-audio-opus.ogg", TagType::VorbisComments),
        ("cc0-audio.wav", TagType::Id3v2),
    ] {
        let path = dir.path().join(source);
        std::fs::copy(fixture(source), &path).unwrap();
        let mut tag = Tag::new(tag_type);
        tag.push_picture(
            Picture::unchecked(png.clone())
                .mime_type(MimeType::Png)
                .build(),
        );
        tag.save_to_path(&path, WriteOptions::new()).unwrap();
        assert_eq!(read_artwork(&path).unwrap().unwrap().bytes, png, "{source}");
    }
}

#[test]
fn basic_tag_reads_preserve_text_without_materializing_embedded_artwork() {
    for name in ["cc0-audio-tagged.mp3", "cc0-audio-tagged.flac"] {
        let full = read_tags(fixture(name)).unwrap();
        let basic = read_basic_tags(fixture(name)).unwrap();

        assert!(full.artwork.is_some(), "{name}");
        assert!(basic.artwork.is_none(), "{name}");
        assert_eq!(basic.title, full.title, "{name}");
        assert_eq!(basic.artist, full.artist, "{name}");
        assert_eq!(basic.album, full.album, "{name}");
        assert_eq!(basic.genre, full.genre, "{name}");
        assert_eq!(basic.track_no, full.track_no, "{name}");
        assert_eq!(basic.disc_no, full.disc_no, "{name}");
    }
}

#[test]
fn untagged_audio_has_no_tags_or_artwork() {
    let tags = read_tags(fixture("cc0-audio.wav")).unwrap();
    assert_eq!(tags.title, None);
    assert_eq!(tags.artist, None);
    assert_eq!(tags.album, None);
    assert_eq!(tags.genre, None);
    assert_eq!(tags.track_no, None);
    assert_eq!(tags.disc_no, None);
    assert!((tags.duration.as_secs_f64() - 2.4).abs() <= 0.5);
    assert_eq!(tags.artwork, None);
}

#[test]
fn the_day_or_year_of_a_release_is_read() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("dated.flac");
    std::fs::copy(fixture("cc0-audio-tagged.flac"), &file).unwrap();
    for (written, read) in [
        ("1998", "1998"),
        ("1998-04-20", "1998-04-20"),
        ("1998-04-20T10:11:12", "1998-04-20"),
    ] {
        let mut tag = Tag::new(TagType::VorbisComments);
        tag.set_date(written.parse().unwrap());
        tag.save_to_path(&file, WriteOptions::default()).unwrap();
        let tags = read_basic_tags(&file).unwrap();
        assert_eq!(tags.release_date.as_deref(), Some(read));
    }
}

#[test]
fn malformed_input_tag_read_fails_cleanly() {
    assert!(matches!(
        read_tags(fixture("not-audio.mp3")).unwrap_err(),
        AudioError::Unsupported(_) | AudioError::ProbeFailed(_)
    ));
}

#[test]
fn covers_of_any_size_are_read() {
    const IMAGE_BYTES: usize = 17 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let mp3 = dir.path().join("large.mp3");
    write_id3_fixture(&mp3, 3, &[(IMAGE_BYTES, 0)]);
    let m4a = dir.path().join("large.m4a");
    std::fs::copy(fixture("cc0-audio-aac-lc.m4a"), &m4a).unwrap();
    let mut tag = Tag::new(TagType::Mp4Ilst);
    tag.push_picture(
        Picture::unchecked(vec![0x5a; IMAGE_BYTES])
            .mime_type(MimeType::Png)
            .build(),
    );
    tag.save_to_path(&m4a, WriteOptions::new()).unwrap();

    for path in [mp3, m4a] {
        assert_eq!(
            read_artwork(path).unwrap().unwrap().bytes,
            vec![0x5a; IMAGE_BYTES]
        );
    }
}

#[test]
fn an_ape_tag_does_not_hide_the_cover() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ape-tagged.mp3");
    write_id3_fixture(&path, 3, &[(32, 0)]);
    let mut ape = Tag::new(TagType::Ape);
    ape.set_title("Title".into());
    ape.save_to_path(&path, WriteOptions::new()).unwrap();
    assert!(
        std::fs::read(&path)
            .unwrap()
            .windows(8)
            .any(|bytes| bytes == b"APETAGEX")
    );

    assert_eq!(read_artwork(&path).unwrap().unwrap().bytes, vec![0x5a; 32]);
}

fn write_id3_fixture(path: &std::path::Path, version: u8, pictures: &[(usize, u16)]) {
    const APIC_PREFIX: &[u8] = b"\0image/png\0\x03\0";

    let mut body = Vec::new();
    for (image_len, flags) in pictures {
        let frame_len = image_len + APIC_PREFIX.len();
        body.extend_from_slice(b"APIC");
        if version == 4 {
            body.extend_from_slice(&synchsafe(frame_len as u32));
        } else {
            body.extend_from_slice(&(frame_len as u32).to_be_bytes());
        }
        body.extend_from_slice(&flags.to_be_bytes());
        body.extend_from_slice(APIC_PREFIX);
        body.resize(body.len() + image_len, 0x5a);
    }
    let mut bytes = b"ID3".to_vec();
    bytes.extend_from_slice(&[version, 0, 0]);
    bytes.extend_from_slice(&synchsafe(body.len() as u32));
    bytes.extend_from_slice(&body);
    bytes.extend_from_slice(&std::fs::read(fixture("cc0-audio.mp3")).unwrap());
    std::fs::write(path, bytes).unwrap();
}

fn synchsafe(value: u32) -> [u8; 4] {
    [
        ((value >> 21) & 0x7f) as u8,
        ((value >> 14) & 0x7f) as u8,
        ((value >> 7) & 0x7f) as u8,
        (value & 0x7f) as u8,
    ]
}
