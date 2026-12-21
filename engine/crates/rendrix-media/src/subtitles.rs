//! Subtitle parser supporting WebVTT (`.vtt`) and SubRip (`.srt`) cue tracks.

#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleCue {
    pub id: Option<String>,
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

fn parse_timestamp(s: &str) -> Option<f64> {
    let clean = s.trim().replace(',', ".");
    let parts: Vec<&str> = clean.split(':').collect();
    match parts.as_slice() {
        [mm, ss] => {
            let m: f64 = mm.parse().ok()?;
            let sec: f64 = ss.parse().ok()?;
            Some(m * 60.0 + sec)
        }
        [hh, mm, ss] => {
            let h: f64 = hh.parse().ok()?;
            let m: f64 = mm.parse().ok()?;
            let sec: f64 = ss.parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + sec)
        }
        _ => None,
    }
}

/// Parse WebVTT or SRT subtitle text into ordered cues.
pub fn parse_subtitles(input: &str) -> Vec<SubtitleCue> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut cues = Vec::new();
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        if lines.is_empty() {
            continue;
        }
        let first = lines[0].trim();
        if first.starts_with("WEBVTT") || first.starts_with("NOTE") || first.starts_with("STYLE") {
            continue;
        }
        let (id, timing_idx) = if lines.len() >= 2 && lines[1].contains("-->") {
            (Some(first.to_string()), 1)
        } else if first.contains("-->") {
            (None, 0)
        } else {
            continue;
        };
        let timing = lines[timing_idx];
        let Some((lhs, rhs)) = timing.split_once("-->") else { continue };
        let Some(start_secs) = parse_timestamp(lhs) else { continue };
        let rhs_time = rhs.split_whitespace().next().unwrap_or("");
        let Some(end_secs) = parse_timestamp(rhs_time) else { continue };
        let cue_text = lines[timing_idx + 1..].join("\n").trim().to_string();
        if !cue_text.is_empty() {
            cues.push(SubtitleCue { id, start_secs, end_secs, text: cue_text });
        }
    }
    cues.sort_by(|a, b| a.start_secs.partial_cmp(&b.start_secs).unwrap_or(std::cmp::Ordering::Equal));
    cues
}

/// Return cues active at `time_secs`.
pub fn active_cues(cues: &[SubtitleCue], time_secs: f64) -> Vec<&SubtitleCue> {
    cues.iter().filter(|c| time_secs >= c.start_secs && time_secs < c.end_secs).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vtt_and_srt() {
        let vtt = "WEBVTT\n\n00:00.500 --> 00:02.000\nHello\nWorld\n\nintro\n00:00:03.000 --> 00:00:05.250 align:start\nSecond";
        let cues = parse_subtitles(vtt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "Hello\nWorld");
        assert!((cues[0].start_secs - 0.5).abs() < 1e-6);
        assert_eq!(cues[1].id.as_deref(), Some("intro"));
        assert_eq!(active_cues(&cues, 1.0).len(), 1);
        assert_eq!(active_cues(&cues, 2.5).len(), 0);

        let srt = "1\n00:00:01,250 --> 00:00:02,500\nCaption one\n";
        let sc = parse_subtitles(srt);
        assert_eq!(sc.len(), 1);
        assert!((sc[0].start_secs - 1.25).abs() < 1e-6);
    }
}
