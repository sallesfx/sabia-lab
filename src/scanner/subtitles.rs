use std::fs;
use std::path::Path;

use crate::error::AppError;

/// Loads a `.srt` or `.vtt` subtitle file and returns valid `WEBVTT` UTF-8 text.
///
/// Falls back cleanly to ISO-8859-1 / Windows-1252 decoding when local subtitle files
/// are not UTF-8 encoded (common in legacy Portuguese `.srt` packs).
pub fn load_subtitle_as_vtt(path: &Path) -> Result<String, AppError> {
    let bytes = fs::read(path)?;
    let decoded = decode_text_with_fallback(&bytes);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "vtt" {
        Ok(normalize_vtt(&decoded))
    } else {
        Ok(srt_to_vtt(&decoded))
    }
}

/// Converts raw SRT subtitle text into a valid HTML5 `<track>` WebVTT document.
pub fn srt_to_vtt(srt: &str) -> String {
    let normalized = normalize_line_endings(strip_bom(srt));
    let lines: Vec<&str> = normalized.split('\n').collect();

    let mut out = String::with_capacity(normalized.len() + 16);
    out.push_str("WEBVTT\n\n");

    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();

        // Skip SRT numeric sequence counters that immediately precede a cue timestamp line.
        if !trimmed.is_empty()
            && trimmed.bytes().all(|b| b.is_ascii_digit())
            && i + 1 < lines.len()
            && is_srt_timestamp_line(lines[i + 1])
        {
            i += 1;
            continue;
        }

        if is_srt_timestamp_line(lines[i]) {
            out.push_str(&convert_timestamp_line(lines[i]));
            out.push('\n');
        } else {
            out.push_str(lines[i]);
            out.push('\n');
        }

        i += 1;
    }

    while out.ends_with("\n\n\n") {
        out.pop();
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }

    out
}

fn normalize_vtt(vtt: &str) -> String {
    let normalized = normalize_line_endings(strip_bom(vtt));
    let trimmed_start = normalized.trim_start_matches('\n');
    if trimmed_start.starts_with("WEBVTT") {
        let mut s = trimmed_start.to_string();
        if !s.ends_with('\n') {
            s.push('\n');
        }
        s
    } else {
        format!("WEBVTT\n\n{trimmed_start}\n")
    }
}

fn strip_bom(input: &str) -> &str {
    input.strip_prefix('\u{feff}').unwrap_or(input)
}

fn normalize_line_endings(input: &str) -> String {
    input.replace("\r\n", "\n").replace('\r', "\n")
}

fn decode_text_with_fallback(bytes: &[u8]) -> String {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }

    // Fallback to Windows-1252 / ISO-8859-1 single-byte mapping so Portuguese diacritics survive.
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let ch = match b {
            0x80 => '\u{20AC}',
            0x82 => '\u{201A}',
            0x83 => '\u{0192}',
            0x84 => '\u{201E}',
            0x85 => '\u{2026}',
            0x86 => '\u{2020}',
            0x87 => '\u{2021}',
            0x88 => '\u{02C6}',
            0x89 => '\u{2030}',
            0x8A => '\u{0160}',
            0x8B => '\u{2039}',
            0x8C => '\u{0152}',
            0x8E => '\u{017D}',
            0x91 => '\u{2018}',
            0x92 => '\u{2019}',
            0x93 => '\u{201C}',
            0x94 => '\u{201D}',
            0x95 => '\u{2022}',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            0x98 => '\u{02DC}',
            0x99 => '\u{2122}',
            0x9A => '\u{0161}',
            0x9B => '\u{203A}',
            0x9C => '\u{0153}',
            0x9E => '\u{017E}',
            0x9F => '\u{0178}',
            _ => b as char,
        };
        out.push(ch);
    }
    out
}

fn is_srt_timestamp_line(line: &str) -> bool {
    let Some((left, right)) = line.split_once("-->") else {
        return false;
    };
    is_cue_time(left.trim()) && is_cue_time_prefix(right.trim())
}

fn is_cue_time(token: &str) -> bool {
    let clean = token.replace(',', ".");
    let parts: Vec<&str> = clean.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return false;
    }
    let last = parts.last().copied().unwrap_or("");
    let Some((sec, ms)) = last.split_once('.') else {
        return false;
    };
    if sec.len() != 2 || ms.len() != 3 {
        return false;
    }
    sec.bytes().all(|b| b.is_ascii_digit())
        && ms.bytes().all(|b| b.is_ascii_digit())
        && parts[..parts.len() - 1]
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()))
}

fn is_cue_time_prefix(rest: &str) -> bool {
    let first_token = rest.split_whitespace().next().unwrap_or("");
    is_cue_time(first_token)
}

fn convert_timestamp_line(line: &str) -> String {
    let Some((left, right)) = line.split_once("-->") else {
        return line.to_string();
    };
    let left_vtt = left.trim().replace(',', ".");
    let right_trimmed = right.trim();
    let mut parts = right_trimmed.splitn(2, char::is_whitespace);
    let end_time = parts.next().unwrap_or("").replace(',', ".");
    match parts.next() {
        Some(settings) if !settings.trim().is_empty() => {
            format!("{left_vtt} --> {end_time} {}", settings.trim())
        }
        _ => format!("{left_vtt} --> {end_time}"),
    }
}

/// Shifts all WebVTT cue timestamps backward by `offset_seconds` for mid-video transcoded playback.
///
/// Cues that finish at or before `offset_seconds` are omitted; cues straddling the offset are
/// clamped to `00:00:00.000`.
pub fn shift_vtt_timestamps(vtt: &str, offset_seconds: f64) -> String {
    if !offset_seconds.is_finite() || offset_seconds <= 0.0 {
        return vtt.to_string();
    }

    let normalized = normalize_line_endings(strip_bom(vtt));
    let blocks: Vec<&str> = normalized.split("\n\n").collect();
    let mut kept_blocks: Vec<String> = Vec::with_capacity(blocks.len());

    for block in blocks {
        let trimmed = block.trim();
        if trimmed.is_empty() {
            continue;
        }

        let lines: Vec<&str> = block.lines().collect();
        let ts_idx = lines.iter().position(|line| is_srt_timestamp_line(line));
        let Some(idx) = ts_idx else {
            kept_blocks.push(block.to_string());
            continue;
        };

        let Some((start, end, settings)) = parse_vtt_timestamp_line(lines[idx]) else {
            kept_blocks.push(block.to_string());
            continue;
        };

        let shifted_end = end - offset_seconds;
        if shifted_end <= 0.0 {
            continue;
        }
        let shifted_start = (start - offset_seconds).max(0.0);

        let mut new_lines: Vec<String> = Vec::with_capacity(lines.len());
        for line in &lines[..idx] {
            new_lines.push((*line).to_string());
        }

        let start_fmt = format_vtt_timestamp(shifted_start);
        let end_fmt = format_vtt_timestamp(shifted_end);
        if let Some(rest) = settings {
            new_lines.push(format!("{start_fmt} --> {end_fmt} {rest}"));
        } else {
            new_lines.push(format!("{start_fmt} --> {end_fmt}"));
        }

        for line in &lines[idx + 1..] {
            new_lines.push((*line).to_string());
        }

        kept_blocks.push(new_lines.join("\n"));
    }

    if kept_blocks.is_empty() {
        "WEBVTT\n\n".to_string()
    } else {
        format!("{}\n", kept_blocks.join("\n\n"))
    }
}

fn parse_vtt_timestamp_line(line: &str) -> Option<(f64, f64, Option<&str>)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_vtt_timestamp(left.trim())?;
    let right_trimmed = right.trim();
    let mut parts = right_trimmed.splitn(2, char::is_whitespace);
    let end = parse_vtt_timestamp(parts.next()?)?;
    let settings = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    Some((start, end, settings))
}

fn parse_vtt_timestamp(token: &str) -> Option<f64> {
    let clean = token.replace(',', ".");
    let (hms, ms_str) = clean.split_once('.')?;
    let ms: f64 = ms_str.parse().ok()?;
    let parts: Vec<&str> = hms.split(':').collect();
    match parts.as_slice() {
        [mm, ss] => {
            let m: f64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            Some(m * 60.0 + s + ms / 1000.0)
        }
        [hh, mm, ss] => {
            let h: f64 = hh.parse().ok()?;
            let m: f64 = mm.parse().ok()?;
            let s: f64 = ss.parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + s + ms / 1000.0)
        }
        _ => None,
    }
}

fn format_vtt_timestamp(seconds: f64) -> String {
    let total_ms = (seconds.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours:02}:{mins:02}:{secs:02}.{ms:03}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn converts_srt_with_bom_and_crlf_to_webvtt() {
        let srt = "\u{feff}1\r\n00:00:01,250 --> 00:00:04,500\r\nOlá, mundo!\r\n\r\n2\r\n00:01:05,000 --> 00:01:09,120 align:start\r\nLinha com número:\r\n42\r\n";
        let vtt = srt_to_vtt(srt);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.250 --> 00:00:04.500\nOlá, mundo!"));
        assert!(vtt.contains("00:01:05.000 --> 00:01:09.120 align:start\nLinha com número:\n42\n"));
        assert!(!vtt.contains("\n1\n00:00:01"));
        assert!(!vtt.contains("\n2\n00:01:05"));
    }

    #[test]
    fn decodes_latin1_portuguese_subtitles() {
        let mut tmp = NamedTempFile::with_suffix(".srt").unwrap();
        // "1\n00:00:01,000 --> 00:00:02,000\nAtenção: café é bom!\n" in ISO-8859-1
        let mut bytes: Vec<u8> = b"1\n00:00:01,000 --> 00:00:02,000\nAten".to_vec();
        bytes.extend_from_slice(&[0xE7, 0xE3]); // çã
        bytes.extend_from_slice(b"o: caf");
        bytes.push(0xE9); // é
        bytes.push(b' ');
        bytes.push(0xE9); // é
        bytes.extend_from_slice(b" bom!\n");
        tmp.write_all(&bytes).unwrap();

        let vtt = load_subtitle_as_vtt(tmp.path()).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.000 --> 00:00:02.000"));
        assert!(vtt.contains("Atenção: café é bom!"));
    }

    #[test]
    fn preserves_valid_vtt_files() {
        let mut tmp = NamedTempFile::with_suffix(".vtt").unwrap();
        tmp.write_all(b"\xEF\xBB\xBFWEBVTT\r\n\r\n00:00:00.000 --> 00:00:02.500\nTeste VTT\r\n")
            .unwrap();

        let vtt = load_subtitle_as_vtt(tmp.path()).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n00:00:00.000 --> 00:00:02.500\nTeste VTT\n"));
    }

    #[test]
    fn shifts_vtt_timestamps_drops_past_cues_and_clamps_straddling_cues() {
        let vtt = "\
WEBVTT

1
00:00:10.000 --> 00:00:25.000
Antes do corte

2
00:00:25.000 --> 00:00:35.500 align:start
Cruzando o corte

3
01:00:30.250 --> 01:00:35.750
Depois do corte
";
        let shifted = shift_vtt_timestamps(vtt, 30.0);
        assert!(shifted.starts_with("WEBVTT\n\n"));
        assert!(!shifted.contains("Antes do corte"));
        assert!(shifted.contains("2\n00:00:00.000 --> 00:00:05.500 align:start\nCruzando o corte"));
        assert!(shifted.contains("3\n01:00:00.250 --> 01:00:05.750\nDepois do corte"));
    }
}
