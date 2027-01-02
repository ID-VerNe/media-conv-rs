//! Subtitle cue timestamp shifting for burned-in external subtitles (SRT, WebVTT, ASS/SSA).
//!
//! Operates on raw bytes line-by-line so non-UTF-8 encodings (e.g. Windows-1252,
//! GB18030, Shift-JIS) are preserved verbatim for FFmpeg's `charenc=` option.

use crate::error::FfmpegError;
use std::io::Write as _;
use std::path::Path;

/// Shift all cue timestamps in `path` by `offset_ms` milliseconds and write
/// the result to a temporary file with the same extension.
///
/// The returned `tempfile::TempPath` automatically deletes the temporary file
/// when dropped (RAII).
pub fn shift_subtitle_file(path: &Path, offset_ms: i64) -> Result<tempfile::TempPath, FfmpegError> {
    let raw = std::fs::read(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_else(|| "srt".into());

    let shifted = match ext.as_str() {
        "ass" | "ssa" => shift_ass_bytes(&raw, offset_ms),
        _ => shift_srt_vtt_bytes(&raw, offset_ms),
    };

    let suffix = format!(".{ext}");
    let mut tmp = tempfile::Builder::new()
        .prefix("mc-sub-offset-")
        .suffix(&suffix)
        .tempfile()?;
    tmp.write_all(&shifted)?;
    tmp.flush()?;
    Ok(tmp.into_temp_path())
}

/// Shift SRT / WebVTT cue timestamp lines (`HH:MM:SS,mmm --> HH:MM:SS,mmm` or
/// `HH:MM:SS.mmm` / `MM:SS.mmm`), preserving non-UTF-8 bytes on text lines.
pub fn shift_srt_vtt_bytes(input: &[u8], offset_ms: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 64);
    for chunk in input.split_inclusive(|&b| b == b'\n') {
        let (line, eol) = split_line_ending(chunk);
        if let Some(rewritten) = try_shift_srt_vtt_line(line, offset_ms) {
            out.extend_from_slice(rewritten.as_bytes());
        } else {
            out.extend_from_slice(line);
        }
        out.extend_from_slice(eol);
    }
    out
}

/// Shift ASS / SSA `Dialogue:` cue timestamps (`H:MM:SS.cc`), preserving
/// non-UTF-8 bytes in the dialogue text payload.
pub fn shift_ass_bytes(input: &[u8], offset_ms: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 64);
    for chunk in input.split_inclusive(|&b| b == b'\n') {
        let (line, eol) = split_line_ending(chunk);
        if let Some(rewritten) = try_shift_ass_line(line, offset_ms) {
            out.extend_from_slice(&rewritten);
        } else {
            out.extend_from_slice(line);
        }
        out.extend_from_slice(eol);
    }
    out
}

fn split_line_ending(chunk: &[u8]) -> (&[u8], &[u8]) {
    if chunk.ends_with(b"\r\n") {
        (&chunk[..chunk.len() - 2], b"\r\n")
    } else if chunk.ends_with(b"\n") {
        (&chunk[..chunk.len() - 1], b"\n")
    } else {
        (chunk, b"")
    }
}

fn try_shift_srt_vtt_line(line: &[u8], offset_ms: i64) -> Option<String> {
    // Only ASCII cue timing lines contain " --> ".
    let arrow_pos = find_subslice(line, b" --> ")?;
    let start_str = std::str::from_utf8(&line[..arrow_pos]).ok()?.trim();
    let rest = std::str::from_utf8(&line[arrow_pos + 5..]).ok()?;
    let rest_trimmed = rest.trim_start();

    let (end_str, trailing) = match rest_trimmed.find(|c: char| c.is_ascii_whitespace()) {
        Some(idx) => (&rest_trimmed[..idx], &rest_trimmed[idx..]),
        None => (rest_trimmed, ""),
    };

    let (start_ms, start_sep) = parse_srt_vtt_ts(start_str)?;
    let (end_ms, end_sep) = parse_srt_vtt_ts(end_str)?;

    let new_start = start_ms.saturating_add(offset_ms).max(0);
    let new_end = end_ms.saturating_add(offset_ms).max(new_start);

    Some(format!(
        "{} --> {}{}",
        format_srt_vtt_ts(new_start, start_sep),
        format_srt_vtt_ts(new_end, end_sep),
        trailing
    ))
}

fn parse_srt_vtt_ts(s: &str) -> Option<(i64, char)> {
    let sep = if s.contains(',') {
        ','
    } else if s.contains('.') {
        '.'
    } else {
        return None;
    };
    let (hms, ms_str) = s.split_once(sep)?;
    if ms_str.len() != 3 || !ms_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms: i64 = ms_str.parse().ok()?;
    let parts: Vec<&str> = hms.split(':').collect();
    let (h, m, sec): (i64, i64, i64) = match parts.as_slice() {
        [h, m, sec] => (h.parse().ok()?, m.parse().ok()?, sec.parse().ok()?),
        [m, sec] => (0, m.parse().ok()?, sec.parse().ok()?),
        _ => return None,
    };
    if m < 0 || sec < 0 || h < 0 {
        return None;
    }
    Some(((((h * 60 + m) * 60 + sec) * 1000) + ms, sep))
}

fn format_srt_vtt_ts(total_ms: i64, sep: char) -> String {
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let total_mins = total_secs / 60;
    let mins = total_mins % 60;
    let hours = total_mins / 60;
    format!("{hours:02}:{mins:02}:{secs:02}{sep}{ms:03}")
}

fn try_shift_ass_line(line: &[u8], offset_ms: i64) -> Option<Vec<u8>> {
    // Match "Dialogue:" prefix (ASCII case-insensitive).
    let prefix_len = b"Dialogue:".len();
    if line.len() < prefix_len || !line[..prefix_len].eq_ignore_ascii_case(b"Dialogue:") {
        return None;
    }
    // Standard ASS Dialogue format:
    // Dialogue: Layer,Start,End,Style,Name,MarginL,MarginR,MarginV,Effect,Text
    let after_prefix = &line[prefix_len..];
    let c1 = after_prefix.iter().position(|&b| b == b',')?;
    let after_c1 = &after_prefix[c1 + 1..];
    let c2 = after_c1.iter().position(|&b| b == b',')?;
    let after_c2 = &after_c1[c2 + 1..];
    let c3 = after_c2.iter().position(|&b| b == b',')?;

    let start_str = std::str::from_utf8(&after_c1[..c2]).ok()?.trim();
    let end_str = std::str::from_utf8(&after_c2[..c3]).ok()?.trim();

    let start_cs = parse_ass_ts_cs(start_str)?;
    let end_cs = parse_ass_ts_cs(end_str)?;

    // Round offset_ms to nearest centisecond.
    let offset_cs = if offset_ms >= 0 {
        (offset_ms + 5) / 10
    } else {
        (offset_ms - 5) / 10
    };
    let new_start = start_cs.saturating_add(offset_cs).max(0);
    let new_end = end_cs.saturating_add(offset_cs).max(new_start);

    let mut out = Vec::with_capacity(line.len() + 8);
    out.extend_from_slice(&line[..prefix_len]);
    out.extend_from_slice(&after_prefix[..=c1]);
    out.extend_from_slice(format_ass_ts_cs(new_start).as_bytes());
    out.push(b',');
    out.extend_from_slice(format_ass_ts_cs(new_end).as_bytes());
    out.extend_from_slice(&after_c2[c3..]);
    Some(out)
}

fn parse_ass_ts_cs(s: &str) -> Option<i64> {
    let (hms, cs_str) = s.split_once('.')?;
    if cs_str.len() != 2 || !cs_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let cs: i64 = cs_str.parse().ok()?;
    let parts: Vec<&str> = hms.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let sec: i64 = parts[2].parse().ok()?;
    if h < 0 || m < 0 || sec < 0 {
        return None;
    }
    Some(((h * 60 + m) * 60 + sec) * 100 + cs)
}

fn format_ass_ts_cs(total_cs: i64) -> String {
    let cs = total_cs % 100;
    let total_secs = total_cs / 100;
    let secs = total_secs % 60;
    let total_mins = total_secs / 60;
    let mins = total_mins % 60;
    let hours = total_mins / 60;
    format!("{hours}:{mins:02}:{secs:02}.{cs:02}")
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifts_srt_positive_negative_and_clamps_to_zero() {
        let srt =
            b"1\n00:00:01,500 --> 00:00:03,250\nHello\n\n2\n00:00:05,000 --> 00:00:06,000\nWorld\n";
        let delayed = shift_srt_vtt_bytes(srt, 500);
        let delayed_s = String::from_utf8(delayed).unwrap();
        assert!(delayed_s.contains("00:00:02,000 --> 00:00:03,750"));
        assert!(delayed_s.contains("00:00:05,500 --> 00:00:06,500"));

        let advanced = shift_srt_vtt_bytes(srt, -2000);
        let advanced_s = String::from_utf8(advanced).unwrap();
        assert!(advanced_s.contains("00:00:00,000 --> 00:00:01,250"));
        assert!(advanced_s.contains("00:00:03,000 --> 00:00:04,000"));
    }

    #[test]
    fn shifts_vtt_and_preserves_cue_settings() {
        let vtt = b"WEBVTT\n\n00:01.000 --> 00:02.500 align:start\nLine\n";
        let shifted = String::from_utf8(shift_srt_vtt_bytes(vtt, 1250)).unwrap();
        assert!(shifted.contains("00:00:02.250 --> 00:00:03.750 align:start"));
    }

    #[test]
    fn shifts_ass_dialogue_and_preserves_non_utf8_bytes() {
        // Contains invalid UTF-8 byte 0xE9 (Latin-1 'é') in the dialogue text.
        let mut ass = b"[Events]\nDialogue: 0,0:00:01.50,0:00:04.00,Default,,0,0,0,,Caf".to_vec();
        ass.push(0xE9);
        ass.extend_from_slice(b"\r\n");

        let shifted = shift_ass_bytes(&ass, 750);
        assert!(
            shifted.starts_with(b"[Events]\nDialogue: 0,0:00:02.25,0:00:04.75,Default,,0,0,0,,Caf")
        );
        assert!(shifted.ends_with(&[0xE9, b'\r', b'\n']));
    }

    #[test]
    fn shift_subtitle_file_creates_and_cleans_up_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("input.srt");
        std::fs::write(&src, "1\n00:00:01,000 --> 00:00:02,000\nHi\n").unwrap();

        let temp = shift_subtitle_file(&src, 500).unwrap();
        let temp_path = temp.to_path_buf();
        assert_eq!(temp_path.extension().and_then(|e| e.to_str()), Some("srt"));
        let contents = std::fs::read_to_string(&temp_path).unwrap();
        assert!(contents.contains("00:00:01,500 --> 00:00:02,500"));

        drop(temp);
        assert!(!temp_path.exists());
    }
}
