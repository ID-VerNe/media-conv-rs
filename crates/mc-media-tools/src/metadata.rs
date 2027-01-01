//! Container metadata and cover-art helpers (`ffprobe`, `ffmpeg`, `AtomicParsley`).

use crate::error::MediaToolError;
use crate::exec::{ffmpeg_base_args, run_command};
use mc_core::os::{
    ffmpeg_local_path, ffmpeg_local_path_lossy, normalize_leading_dash_path,
    normalize_leading_dash_path_lossy,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub comment: Option<String>,
    pub track: Option<String>,
    #[serde(default)]
    pub extra: BTreeMap<String, String>,
}

/// Read container tags via `ffprobe -show_format -print_format json`.
pub async fn read_metadata(ffprobe: &str, input: &Path) -> Result<MediaTags, MediaToolError> {
    let local_input =
        ffmpeg_local_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let args = vec![
        "-v".into(),
        "error".into(),
        "-protocol_whitelist".into(),
        "file".into(),
        "-print_format".into(),
        "json".into(),
        "-show_entries".into(),
        "format_tags".into(),
        "-i".into(),
        local_input,
    ];
    let out = run_command(ffprobe, &args).await?;
    parse_tags_json(&out.stdout)
}

pub fn parse_tags_json(bytes: &[u8]) -> Result<MediaTags, MediaToolError> {
    #[derive(Deserialize)]
    struct Raw {
        format: Option<RawFormat>,
    }
    #[derive(Deserialize)]
    struct RawFormat {
        #[serde(default)]
        tags: BTreeMap<String, String>,
    }
    let raw: Raw = serde_json::from_slice(bytes)?;
    let mut tags = MediaTags::default();
    if let Some(fmt) = raw.format {
        for (k, v) in fmt.tags {
            match k.to_ascii_lowercase().as_str() {
                "title" => tags.title = Some(v),
                "artist" => tags.artist = Some(v),
                "album" => tags.album = Some(v),
                "genre" => tags.genre = Some(v),
                "date" | "year" => tags.year = Some(v),
                "comment" => tags.comment = Some(v),
                "track" => tags.track = Some(v),
                _ => {
                    tags.extra.insert(k, v);
                }
            }
        }
    }
    Ok(tags)
}

/// Write container tags safely via `ffmpeg -c copy -metadata key=val` (no shell).
pub async fn write_metadata_ffmpeg(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    tags: &MediaTags,
) -> Result<(), MediaToolError> {
    let local_input =
        ffmpeg_local_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let local_output =
        ffmpeg_local_path(output).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let mut args = ffmpeg_base_args();
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        local_input,
        "-map".into(),
        "0".into(),
        "-c".into(),
        "copy".into(),
    ]);

    let pairs = [
        ("title", tags.title.as_deref()),
        ("artist", tags.artist.as_deref()),
        ("album", tags.album.as_deref()),
        ("genre", tags.genre.as_deref()),
        ("date", tags.year.as_deref()),
        ("comment", tags.comment.as_deref()),
        ("track", tags.track.as_deref()),
    ];
    for (k, v) in pairs {
        if let Some(val) = v {
            args.extend(["-metadata".into(), format!("{k}={val}")]);
        }
    }
    for (k, v) in &tags.extra {
        args.extend(["-metadata".into(), format!("{k}={v}")]);
    }
    args.push(local_output);

    run_command(ffmpeg, &args).await.map(|_| ())
}

/// Build direct `AtomicParsley` arguments (replacing `cdid3mgr.exe`'s unsafe
/// `cmd /c` delegation with direct `Command::arg` invocation).
pub fn build_atomic_parsley_args(input: &Path, tags: &MediaTags, overwrite: bool) -> Vec<String> {
    let mut args = vec![normalize_leading_dash_path_lossy(input)];
    if overwrite {
        args.push("--overWrite".into());
    }
    if let Some(v) = &tags.artist {
        args.extend(["--artist".into(), v.clone()]);
    }
    if let Some(v) = &tags.title {
        args.extend(["--title".into(), v.clone()]);
    }
    if let Some(v) = &tags.album {
        args.extend(["--album".into(), v.clone()]);
    }
    if let Some(v) = &tags.genre {
        args.extend(["--genre".into(), v.clone()]);
    }
    if let Some(v) = &tags.track {
        args.extend(["--tracknum".into(), v.clone()]);
    }
    if let Some(v) = &tags.year {
        args.extend(["--year".into(), v.clone()]);
    }
    if let Some(v) = &tags.comment {
        args.extend(["--comment".into(), v.clone()]);
    }
    args
}

/// Execute `AtomicParsley` directly via `Command::args` (never `cmd /c`).
pub async fn write_metadata_atomic_parsley(
    bin: &str,
    input: &Path,
    tags: &MediaTags,
    overwrite: bool,
) -> Result<(), MediaToolError> {
    normalize_leading_dash_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let args = build_atomic_parsley_args(input, tags, overwrite);
    run_command(bin, &args).await.map(|_| ())
}

/// Build FFmpeg args for extracting embedded cover art (`0:v:0`) from a media file.
pub fn build_extract_cover_art_args(input: &Path, output: &Path) -> Vec<String> {
    let mut args = ffmpeg_base_args();
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        ffmpeg_local_path_lossy(input),
        "-map".into(),
        "0:v:0".into(),
        "-an".into(),
        "-c:v".into(),
        "copy".into(),
        ffmpeg_local_path_lossy(output),
    ]);
    args
}

/// Extract embedded cover art stream (`0:v:0`) via FFmpeg.
pub async fn extract_cover_art(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
) -> Result<(), MediaToolError> {
    ffmpeg_local_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    ffmpeg_local_path(output).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let args = build_extract_cover_art_args(input, output);
    run_command(ffmpeg, &args).await.map(|_| ())
}

/// Build FFmpeg args for embedding cover art into an audio container (MP3/M4A/FLAC).
pub fn build_embed_cover_art_args(input: &Path, cover: &Path, output: &Path) -> Vec<String> {
    let mut args = ffmpeg_base_args();
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        ffmpeg_local_path_lossy(input),
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        ffmpeg_local_path_lossy(cover),
        "-map".into(),
        "0".into(),
        "-map".into(),
        "1".into(),
        "-c".into(),
        "copy".into(),
        "-disposition:v:0".into(),
        "attached_pic".into(),
        ffmpeg_local_path_lossy(output),
    ]);
    args
}

/// Embed cover art image into an audio container via FFmpeg.
pub async fn embed_cover_art(
    ffmpeg: &str,
    input: &Path,
    cover: &Path,
    output: &Path,
) -> Result<(), MediaToolError> {
    ffmpeg_local_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    ffmpeg_local_path(cover).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    ffmpeg_local_path(output).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let args = build_embed_cover_art_args(input, cover, output);
    run_command(ffmpeg, &args).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_tags_maps_standard_fields() {
        let json = br#"{"format":{"tags":{"title":"Demo","ARTIST":"Alice","DATE":"2026","TRACK":"3/10","custom":"x"}}}"#;
        let tags = parse_tags_json(json).unwrap();
        assert_eq!(tags.title.as_deref(), Some("Demo"));
        assert_eq!(tags.artist.as_deref(), Some("Alice"));
        assert_eq!(tags.year.as_deref(), Some("2026"));
        assert_eq!(tags.track.as_deref(), Some("3/10"));
        assert_eq!(tags.extra.get("custom").map(String::as_str), Some("x"));
    }

    #[test]
    fn parse_tags_handles_missing_format() {
        let tags = parse_tags_json(br#"{}"#).unwrap();
        assert!(tags.title.is_none());
        assert!(tags.extra.is_empty());
    }

    #[test]
    fn atomic_parsley_args_avoid_shell_quoting() {
        let tags = MediaTags {
            title: Some("Song \"1\"".into()),
            artist: Some("Bob & Co".into()),
            album: Some("Best Of".into()),
            genre: Some("Rock".into()),
            track: Some("1".into()),
            year: Some("2026".into()),
            comment: Some("Note".into()),
            ..Default::default()
        };
        let args = build_atomic_parsley_args(Path::new("a.m4a"), &tags, true);
        assert_eq!(args[0], "a.m4a");
        assert!(args.contains(&"--overWrite".to_string()));
        assert!(args.contains(&"Song \"1\"".to_string()));
        assert!(args.contains(&"Bob & Co".to_string()));
        assert!(args.contains(&"--tracknum".to_string()));
    }

    #[test]
    fn cover_art_args_builders_map_streams() {
        let ex = build_extract_cover_art_args(Path::new("a.mp3"), Path::new("cover.jpg"));
        assert!(ex.contains(&"0:v:0".to_string()));
        assert!(ex.contains(&"copy".to_string()));

        let em = build_embed_cover_art_args(
            Path::new("a.mp3"),
            Path::new("cover.jpg"),
            Path::new("out.mp3"),
        );
        assert!(em.contains(&"attached_pic".to_string()));
        assert!(em.contains(&"1".to_string()));
        assert!(em.windows(2).any(|w| w == ["-protocol_whitelist", "file"]));
        assert!(em.windows(2).any(|w| w == ["-i", "file:a.mp3"]));
        assert!(em.windows(2).any(|w| w == ["-i", "file:cover.jpg"]));
        assert_eq!(em.last().map(String::as_str), Some("file:out.mp3"));
    }

    #[test]
    fn atomic_parsley_and_cover_art_guard_leading_dash_and_url_paths() {
        let ap = build_atomic_parsley_args(Path::new("--help"), &MediaTags::default(), false);
        assert_eq!(ap[0], "./--help");

        let ex = build_extract_cover_art_args(
            Path::new("http://127.0.0.1:1/a.mp3"),
            Path::new("-cover.jpg"),
        );
        assert!(ex.windows(2).any(|w| w == ["-protocol_whitelist", "file"]));
        assert!(ex
            .windows(2)
            .any(|w| w == ["-i", "file:http://127.0.0.1:1/a.mp3"]));
        assert_eq!(ex.last().map(String::as_str), Some("file:./-cover.jpg"));
    }
}
