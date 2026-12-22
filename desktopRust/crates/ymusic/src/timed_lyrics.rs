use crate::playback::{QueueItem, Source};
use std::time::Duration;

pub struct Cue {
    pub at: i64,
    pub text: String,
    pub words: Vec<(i64, usize)>,
}

impl Cue {
    /// Return a UTF-8 boundary after the lit words. A line-only cue uses a bounded
    /// estimate so a long instrumental break cannot stretch a short lyric.
    pub fn lit_end(&self, now: i64, next: i64) -> usize {
        if now < self.at || self.text.is_empty() {
            return 0;
        }
        if !self.words.is_empty() {
            return self.words.iter().find(|(at, _)| *at > now).map_or(self.text.len(), |(_, idx)| *idx);
        }
        let words = self.text.split_whitespace().count().max(1);
        let span = (next - self.at).clamp(1, (words as i64 * 850).clamp(1800, 10000));
        let lit = 1 + ((now - self.at).min(span) * words as i64 / span) as usize;
        let mut count = 0;
        let mut space = true;
        for (pos, ch) in self.text.char_indices() {
            if space && !ch.is_whitespace() {
                count += 1;
                if count > lit {
                    return pos;
                }
            }
            space = ch.is_whitespace();
        }
        self.text.len()
    }
}

fn word_cues(raw: &str, offset: i64) -> (String, Vec<(i64, usize)>) {
    let mut plain = String::new();
    let mut words = Vec::new();
    let mut rest = raw;
    while let Some((before, tail)) = rest.split_once('<') {
        plain.push_str(before);
        if let Some((tag, after)) = tail.split_once('>')
            && let Some((minute, second)) = tag.split_once(':')
            && let (Ok(m), Ok(s)) = (minute.parse::<u32>(), second.parse::<f64>())
            && (0.0..60.).contains(&s)
        {
            let at = (i64::from(m) * 60000 + (s * 1000.).round() as i64 - offset).max(0);
            words.push((at, plain.len()));
            rest = after;
        } else {
            plain.push('<');
            rest = tail;
        }
    }
    plain.push_str(rest);
    (plain, words)
}

pub enum Lyrics {
    Idle,
    Loading,
    Missing,
    Failed,
    Plain(String),
    Timed(Vec<Cue>),
}

pub fn parse(text: &str) -> Lyrics {
    let mut lines = Vec::new();
    let mut offset = 0i64;
    for raw in text.trim_start_matches('\u{feff}').lines().take(6000) {
        let mut rest = raw.trim();
        if let Some(value) = rest.strip_prefix("[offset:").and_then(|s| s.strip_suffix(']')) {
            offset = value.trim().parse::<i64>().unwrap_or_default().clamp(-60000, 60000);
            continue;
        }
        let mut times = Vec::new();
        while let Some((tag, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            let Some((min, sec)) = tag.split_once(':') else { break };
            let (Ok(min), Ok(sec)) = (min.parse::<u32>(), sec.parse::<f64>()) else { break };
            if !(0.0..60.0).contains(&sec) {
                break;
            }
            times.push(i64::from(min) * 60000 + (sec * 1000.).round() as i64);
            rest = tail.trim();
            if times.len() >= 32 {
                break;
            }
        }
        for time in times {
            if lines.len() >= 6000 {
                break;
            }
            lines.push((time, rest.chars().take(500).collect::<String>()));
        }
    }
    if lines.iter().all(|(_, text)| text.is_empty()) {
        return Lyrics::Missing;
    }
    for (time, _) in &mut lines {
        *time = (*time - offset).max(0);
    }
    lines.sort_by_key(|(time, _)| *time);
    Lyrics::Timed(
        lines
            .into_iter()
            .map(|(at, raw)| {
                let (text, words) = word_cues(&raw, offset);
                Cue { at, text, words }
            })
            .collect(),
    )
}

pub async fn sidecar(item: QueueItem) -> Lyrics {
    let Source::Local(path) = item.source else { return Lyrics::Idle };
    let file = path.with_extension("lrc");
    if tokio::fs::metadata(&file).await.is_ok_and(|meta| meta.is_file() && meta.len() <= 512_000)
        && let Ok(text) = tokio::fs::read_to_string(file).await
    {
        return parse(&text);
    }
    Lyrics::Idle
}

fn normalize(value: &str) -> String {
    value.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub fn query(item: &QueueItem) -> (String, String) {
    let mut title = item.title.as_str();
    let mut artist = crate::playback::music_artist(item.artist.as_deref().unwrap_or_default());
    if let Some((by, name)) = title.split_once(" - ")
        && (artist.is_empty() || matches!(item.source, Source::YouTube(_)))
    {
        title = name;
        artist = by;
    }
    let mut clean = title.trim().to_owned();
    for label in [
        "(official music video)",
        "(official video)",
        "(official audio)",
        "[official video]",
        "(lyrics)",
        "[lyrics]",
        "(lyric video)",
        "(audio)",
        "(visualizer)",
    ] {
        if clean.to_ascii_lowercase().ends_with(label) {
            clean.truncate(clean.len() - label.len());
            clean = clean.trim().to_owned();
        }
    }
    (clean, artist.trim().to_owned())
}

pub async fn online(item: QueueItem) -> Lyrics {
    match search(item).await {
        Ok(result) => result,
        Err(_) => Lyrics::Failed,
    }
}

async fn search(item: QueueItem) -> Result<Lyrics, Box<dyn std::error::Error + Send + Sync>> {
    let (title, artist) = query(&item);
    if normalize(&artist).is_empty() || normalize(&title).is_empty() {
        return Ok(Lyrics::Missing);
    }
    let mut url = reqwest::Url::parse("https://lrclib.net/api/search")?;
    url.query_pairs_mut().append_pair("track_name", &title).append_pair("artist_name", &artist);
    let client = reqwest::Client::builder()
        .user_agent("YMusic-Crimson/1.0 (Windows lyrics)")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(9))
        .build()?;
    let mut response = client.get(url).send().await?.error_for_status()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > 4_000_000 {
            return Ok(Lyrics::Failed);
        }
        body.extend_from_slice(&chunk);
    }
    let records: Vec<serde_json::Value> = serde_json::from_slice(&body)?;
    let mut best = Lyrics::Missing;
    let mut nearest = i64::MAX;
    let mut plain = None;
    for row in records {
        let by = normalize(row["artistName"].as_str().unwrap_or_default());
        if by.is_empty()
            || normalize(row["trackName"].as_str().unwrap_or_default()) != normalize(&title)
            || !by.contains(&normalize(&artist))
        {
            continue;
        }
        let delta = match (item.duration_ms, row["duration"].as_f64()) {
            (Some(ms), Some(seconds)) if ms > 0 => ms.abs_diff((seconds * 1000.) as i64).min(i64::MAX as u64) as i64,
            _ => 0,
        };
        if let Some(text) = row["plainLyrics"].as_str().filter(|s| !s.trim().is_empty()) {
            plain.get_or_insert_with(|| text.to_owned());
        }
        if delta <= 5500
            && delta < nearest
            && let Some(text) = row["syncedLyrics"].as_str()
            && let timed @ Lyrics::Timed(_) = parse(text)
        {
            nearest = delta;
            best = timed;
        }
    }
    if matches!(best, Lyrics::Missing)
        && let Some(text) = plain
    {
        return Ok(Lyrics::Plain(text));
    }
    Ok(best)
}
