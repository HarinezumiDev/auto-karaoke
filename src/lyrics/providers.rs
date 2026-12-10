//! Timed-lyrics providers, ported from HarinezumiDev/w-lyrics (fetch.rs).
//! Providers: local, paxsenix, lyricsplus, kugou, karalyr, lrclib.

use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};

use crate::error::ApiResult;
use crate::state::AppState;

pub const PROVIDERS: &[&str] = &["local", "paxsenix", "lyricsplus", "kugou", "karalyr", "lrclib"];

const LAST_WORD_HOLD: f64 = 2.5;
const MIN_WORD: f64 = 0.15;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(default)]
    pub line_timed: bool,
    /// True on the first word of a source lyric line (when the provider knows line boundaries).
    #[serde(default)]
    pub line_start: bool,
    /// Optional speaker label (e.g. from ASR diarization).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LyricResult {
    pub provider: String,
    pub priority: usize,
    pub words: Vec<Word>,
    /// First ~8 non-empty lines for preview in search UI.
    pub preview: Vec<String>,
}

impl LyricResult {
    fn new(provider: &str, priority: usize, words: Vec<Word>) -> Self {
        // Group line-timed words into display lines (gap > 0.8s = new line).
        let mut preview: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut last_end = -1.0f64;
        for w in words.iter() {
            if (w.start - last_end > 0.8 || w.line_start) && !cur.is_empty() {
                preview.push(std::mem::take(&mut cur));
                if preview.len() >= 8 {
                    break;
                }
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(&w.text);
            last_end = w.end;
        }
        if preview.len() < 8 && !cur.is_empty() {
            preview.push(cur);
        }
        Self { provider: provider.into(), priority, words, preview }
    }
}

/// Query all providers concurrently; returns successful results sorted best-first.
pub async fn lookup(state: &AppState, artist: &str, title: &str) -> ApiResult<Vec<LyricResult>> {
    let mut futs = Vec::new();
    for (priority, provider) in PROVIDERS.iter().enumerate() {
        let st = state.clone();
        let (a, t, p) = (artist.to_string(), title.to_string(), provider.to_string());
        futs.push(async move {
            let res = fetch_one(&st, &p, &a, &t).await;
            res.map(|words| (p, priority, words))
        });
    }
    let results = futures::future::join_all(futs).await;

    let mut ok: Vec<LyricResult> = results
        .into_iter()
        .filter_map(|r| r.ok())
        .filter(|(_, _, words)| !words.is_empty())
        .map(|(provider, priority, words)| {
            let words = merge_short_words(words, MIN_WORD);
            LyricResult::new(&provider, priority, words)
        })
        .collect();

    ok.sort_by(|a, b| {
        let aq = a.words.iter().any(|w| !w.line_timed) as u8;
        let bq = b.words.iter().any(|w| !w.line_timed) as u8;
        bq.cmp(&aq).then(a.priority.cmp(&b.priority))
    });
    Ok(ok)
}

async fn fetch_one(state: &AppState, provider: &str, artist: &str, title: &str) -> ApiResult<Vec<Word>> {
    match provider {
        "local" => {
            let lrc = local(state, artist, title).await?;
            Ok(parse_lrc(&lrc, LAST_WORD_HOLD))
        }
        "paxsenix" => paxsenix(state, artist, title).await,
        "lyricsplus" => lyrics_plus(state, artist, title).await,
        "kugou" => {
            let lrc = kugou(state, artist, title).await?;
            Ok(parse_lrc(&lrc, LAST_WORD_HOLD))
        }
        "karalyr" => {
            let lrc = remote(state, "https://www.karalyr.com/api/get", artist, title).await?;
            Ok(parse_lrc(&lrc, LAST_WORD_HOLD))
        }
        "lrclib" => {
            let lrc = remote(state, "https://lrclib.net/api/get", artist, title).await?;
            Ok(parse_lrc(&lrc, LAST_WORD_HOLD))
        }
        _ => Err(crate::error::ApiError::BadRequest(format!("unknown provider {provider}"))),
    }
}

// ---------- HTTP helpers ----------

fn client(state: &AppState) -> reqwest::Client {
    state.http.clone()
}

async fn get_json<T: serde::de::DeserializeOwned>(
    state: &AppState,
    url: &str,
    query: &[(&str, &str)],
) -> ApiResult<T> {
    let resp = client(state)
        .get(url)
        .query(query)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| crate::error::ApiError::Internal(anyhow::anyhow!("request failed: {e}")))?
        .error_for_status()
        .map_err(|e| crate::error::ApiError::Internal(anyhow::anyhow!("http error: {e}")))?;
    resp.json::<T>()
        .await
        .map_err(|e| crate::error::ApiError::Internal(anyhow::anyhow!("json decode: {e}")))
}

// ---------- paxsenix ----------

#[derive(Deserialize)]
struct ITunesSearch {
    #[serde(default)]
    results: Vec<ITunesTrack>,
}

#[derive(Deserialize)]
struct ITunesTrack {
    #[serde(rename = "trackId")]
    track_id: u64,
    #[serde(rename = "trackName", default)]
    track_name: Option<String>,
    #[serde(rename = "artistName", default)]
    artist_name: Option<String>,
}

#[derive(Deserialize)]
struct PaxLyrics {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    content: Vec<PaxLine>,
    #[serde(default)]
    elrc: Option<String>,
}

#[derive(Deserialize)]
struct PaxLine {
    #[serde(default)]
    text: Vec<PaxWord>,
    #[serde(rename = "backgroundText", default)]
    background_text: Vec<PaxWord>,
}

#[derive(Deserialize)]
struct PaxWord {
    #[serde(default)]
    text: String,
    #[serde(default)]
    timestamp: i64,
    #[serde(default)]
    endtime: i64,
}

async fn paxsenix(state: &AppState, artist: &str, title: &str) -> ApiResult<Vec<Word>> {
    let term = format!("{artist} {title}");
    let search: ITunesSearch = get_json(
        state,
        "https://itunes.apple.com/search",
        &[
            ("term", term.as_str()),
            ("media", "music"),
            ("entity", "song"),
            ("limit", "10"),
        ],
    )
    .await
    .map_err(|e| crate::error::ApiError::Internal(anyhow::anyhow!("iTunes search: {e}")))?;

    let wanted_title = title.trim().to_lowercase();
    let wanted_artist = artist.trim().to_lowercase();
    let mut candidates = search.results;
    candidates.sort_by_key(|track| {
        let tt = track.track_name.as_deref().unwrap_or("").trim().to_lowercase();
        let ta = track.artist_name.as_deref().unwrap_or("").trim().to_lowercase();
        let ts = if tt == wanted_title {
            0
        } else if tt.contains(&wanted_title) || wanted_title.contains(&tt) {
            1
        } else {
            2
        };
        let as_ = if ta.contains(&wanted_artist) || wanted_artist.contains(&ta) { 0 } else { 1 };
        ts * 2 + as_
    });

    for track in candidates.iter().take(3) {
        if let Ok(words) = paxsenix_track(state, track.track_id).await {
            if !words.is_empty() {
                return Ok(words);
            }
        }
    }
    Err(crate::error::ApiError::Internal(anyhow::anyhow!("Paxsenix: no timed lyrics")))
}

async fn paxsenix_track(state: &AppState, track_id: u64) -> ApiResult<Vec<Word>> {
    let id = track_id.to_string();
    let response: PaxLyrics = get_json(
        state,
        "https://lyrics.paxsenix.org/apple-music/lyrics",
        &[("id", id.as_str())],
    )
    .await
    .map_err(|e| crate::error::ApiError::Internal(anyhow::anyhow!("Paxsenix: {e}")))?;

    if let Some(elrc) = response.elrc.filter(|e| e.contains('[')) {
        let words = parse_lrc(&elrc, LAST_WORD_HOLD);
        if !words.is_empty() {
            return Ok(words);
        }
    }
    if !response.kind.as_deref().is_some_and(|k| k.eq_ignore_ascii_case("syllable")) {
        return Err(crate::error::ApiError::Internal(anyhow::anyhow!("not syllable-timed")));
    }
    let mut words = Vec::new();
    for line in &response.content {
        // Collect this source line's words from both vocal layers, then mark
        // the earliest one as the line start for display grouping.
        let mut line_words: Vec<(i64, i64, &str, Option<&str>)> = Vec::new();
        for (layer, speaker) in [(line.text.as_slice(), Some("lead")), (line.background_text.as_slice(), Some("harmony"))] {
            for word in layer {
                let text = word.text.trim();
                if text.is_empty() || (word.timestamp <= 0 && word.endtime <= 0) {
                    continue;
                }
                line_words.push((word.timestamp, word.endtime, text, speaker));
            }
        }
        let start_idx = line_words
            .iter()
            .enumerate()
            .min_by_key(|(_, (ts, _, _, _))| *ts)
            .map(|(i, _)| i);
        for (i, (ts, et, text, speaker)) in line_words.into_iter().enumerate() {
            let start = ts.max(0) as f64 / 1000.0;
            let end = (et.max(0) as f64 / 1000.0).max(start + 0.04);
            words.push(Word {
                start,
                end,
                text: text.to_string(),
                line_timed: false,
                line_start: Some(i) == start_idx,
                speaker: speaker.map(str::to_string),
            });
        }
    }
    if words.is_empty() {
        return Err(crate::error::ApiError::Internal(anyhow::anyhow!("no syllable timing")));
    }
    strip_single_speaker(&mut words);
    words.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    Ok(words)
}

/// Drop speaker labels when only one vocal layer exists.
fn strip_single_speaker(words: &mut [Word]) {
    let mut distinct = std::collections::HashSet::new();
    for w in words.iter() {
        if let Some(s) = &w.speaker {
            distinct.insert(s.clone());
            if distinct.len() > 1 {
                return;
            }
        }
    }
    for w in words.iter_mut() {
        w.speaker = None;
    }
}

// ---------- lyricsplus ----------

#[derive(Deserialize)]
struct LyricsPlusResponse {
    #[serde(rename = "type")]
    kind: Option<String>,
    lyrics: Option<Vec<LyricsPlusLine>>,
}

#[derive(Deserialize)]
struct LyricsPlusLine {
    #[serde(default)]
    time: u64,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    text: String,
    syllabus: Option<Vec<LyricsPlusWord>>,
}

#[derive(Deserialize)]
struct LyricsPlusWord {
    #[serde(default)]
    time: u64,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    text: String,
    #[serde(rename = "isBackground", default)]
    is_background: bool,
}

async fn lyrics_plus(state: &AppState, artist: &str, title: &str) -> ApiResult<Vec<Word>> {
    let endpoints = [
        "https://lyricsplus.prjktla.my.id/v2/lyrics/get",
        "https://lyricsplus.binimum.org/v2/lyrics/get",
        "https://lyricsplus.atomix.one/v2/lyrics/get",
        "https://lyricsplus-seven.vercel.app/v2/lyrics/get",
    ];
    for endpoint in endpoints {
        let resp = client(state)
            .get(endpoint)
            .query(&[("title", title), ("artist", artist)])
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await;
        let Ok(resp) = resp.and_then(|r| r.error_for_status()) else { continue };
        let Ok(response) = resp.json::<LyricsPlusResponse>().await else { continue };
        let Some(lines) = response.lyrics else { continue };
        let word_timed = response.kind.as_deref().is_some_and(|k| k.eq_ignore_ascii_case("word"));
        let mut words = Vec::new();
        for line in lines {
            if word_timed {
                let syl = syllabus_words(line.syllabus.unwrap_or_default());
                let start_idx = syl.iter().enumerate().min_by(|a, b| a.1 .0.partial_cmp(&b.1 .0).unwrap_or(std::cmp::Ordering::Equal)).map(|(i, _)| i);
                for (i, (s, e, t, bg)) in syl.into_iter().enumerate() {
                    words.push(Word {
                        start: s,
                        end: e,
                        text: t,
                        line_timed: false,
                        line_start: Some(i) == start_idx,
                        speaker: Some(if bg { "harmony" } else { "lead" }.to_string()),
                    });
                }
            } else if !line.text.trim().is_empty() {
                words.push(Word {
                    start: line.time as f64 / 1000.0,
                    end: (line.time + line.duration) as f64 / 1000.0,
                    text: line.text,
                    line_timed: true,
                    line_start: false,
                    speaker: None,
                });
            }
        }
        if !words.is_empty() {
            strip_single_speaker(&mut words);
            words.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
            return Ok(words);
        }
    }
    Err(crate::error::ApiError::Internal(anyhow::anyhow!("LyricsPlus: no timed lyrics")))
}

/// Returns (start, end, text, is_background). Keeps both vocal layers when mixed;
/// falls back to whichever layer is present.
fn syllabus_words(syllabus: Vec<LyricsPlusWord>) -> Vec<(f64, f64, String, bool)> {
    let present: Vec<LyricsPlusWord> = syllabus.into_iter().filter(|w| !w.text.trim().is_empty()).collect();
    let any_fg = present.iter().any(|w| !w.is_background);
    let any_bg = present.iter().any(|w| w.is_background);
    present
        .into_iter()
        .filter(|w| (any_fg && any_bg) || !w.is_background || !any_fg)
        .map(|w| {
            let start = w.time as f64 / 1000.0;
            let end = ((w.time + w.duration) as f64 / 1000.0).max(start + 0.04);
            (start, end, w.text.trim().to_string(), w.is_background)
        })
        .collect()
}

// ---------- kugou ----------

#[derive(Deserialize)]
struct KuGouSearch {
    #[serde(default)]
    candidates: Vec<KuGouCandidate>,
}

#[derive(Deserialize)]
struct KuGouCandidate {
    #[serde(deserialize_with = "flex_string", default)]
    id: String,
    #[serde(default)]
    accesskey: Option<String>,
}

fn flex_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    struct Flex;
    impl Visitor<'_> for Flex {
        type Value = String;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a string or number")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> { Ok(v.to_owned()) }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> { Ok(v) }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> { Ok(v.to_string()) }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> { Ok(v.to_string()) }
    }
    deserializer.deserialize_any(Flex)
}

#[derive(Deserialize)]
struct KuGouDownload {
    #[serde(default)]
    content: Option<String>,
}

async fn kugou(state: &AppState, artist: &str, title: &str) -> ApiResult<String> {
    let keyword = format!("{title} - {artist}");
    let search: KuGouSearch = get_json(
        state,
        "https://lyrics.kugou.com/search",
        &[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("keyword", keyword.as_str()),
        ],
    )
    .await
    .map_err(|e| crate::error::ApiError::Internal(anyhow::anyhow!("KuGou search: {e}")))?;

    for candidate in search.candidates.iter().take(3) {
        let Some(accesskey) = candidate.accesskey.as_deref().filter(|k| !k.is_empty()) else { continue };
        if candidate.id.is_empty() {
            continue;
        }
        let download: KuGouDownload = get_json(
            state,
            "https://lyrics.kugou.com/download",
            &[
                ("fmt", "lrc"),
                ("charset", "utf8"),
                ("client", "pc"),
                ("ver", "1"),
                ("id", candidate.id.as_str()),
                ("accesskey", accesskey),
            ],
        )
        .await
        .unwrap_or_else(|_| KuGouDownload { content: None });
        let Some(content) = download.content.filter(|c| !c.is_empty()) else { continue };
        use base64::Engine;
        let Ok(decoded) = BASE64.decode(content.trim()) else { continue };
        let text = String::from_utf8_lossy(&decoded).trim().to_string();
        if text.contains('[') {
            return Ok(kugou_clean(&text, artist, title));
        }
    }
    Err(crate::error::ApiError::Internal(anyhow::anyhow!("KuGou: no lyrics")))
}

fn kugou_clean(lrc: &str, artist: &str, title: &str) -> String {
    let lines: Vec<&str> = lrc.lines().collect();
    let mut head = 0;
    while head < lines.len().min(10) {
        let Some(close) = lines[head].find(']') else { head += 1; continue };
        if timestamp(&lines[head][1..close]).is_none() { head += 1; continue }
        let text = lines[head][close + 1..].trim();
        let credit = text.contains(':') || text.contains('：');
        let heading = text.eq_ignore_ascii_case(&format!("{artist} - {title}"))
            || text.eq_ignore_ascii_case(&format!("{title} - {artist}"));
        if credit || heading { head += 1 } else { break }
    }
    let mut tail = lines.len();
    while tail > head && tail > lines.len().saturating_sub(5) {
        let line = lines[tail - 1];
        let text = line.find(']').map(|c| line[c + 1..].trim()).unwrap_or(line.trim());
        if text.contains(':') || text.contains('：') { tail -= 1 } else { break }
    }
    lines[head..tail.min(lines.len())].join("\n")
}

// ---------- remote (karalyr / lrclib) ----------

#[derive(Deserialize)]
struct LyricsResponse {
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
}

async fn remote(state: &AppState, endpoint: &str, artist: &str, title: &str) -> ApiResult<String> {
    let response: LyricsResponse = get_json(
        state,
        endpoint,
        &[("artist_name", artist), ("track_name", title)],
    )
    .await
    .map_err(|e| crate::error::ApiError::Internal(anyhow::anyhow!("{endpoint}: {e}")))?;
    response
        .synced_lyrics
        .ok_or_else(|| crate::error::ApiError::Internal(anyhow::anyhow!("no synced lyrics")))
}

// ---------- local ----------

async fn local(state: &AppState, artist: &str, title: &str) -> ApiResult<String> {
    let dir = state.config.lyrics_dir();
    let filename = format!("{} - {}.lrc", safe_name(artist), safe_name(title));
    tokio::fs::read_to_string(dir.join(filename))
        .await
        .map_err(|_| crate::error::ApiError::Internal(anyhow::anyhow!("local LRC not found")))
}

fn safe_name(value: &str) -> String {
    value.chars().map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c }).collect()
}

// ---------- LRC parsing (verbatim port) ----------

fn merge_short_words(words: Vec<Word>, min_duration: f64) -> Vec<Word> {
    if min_duration <= 0.0 || words.len() < 2 {
        return words;
    }
    let mut merged = Vec::with_capacity(words.len());
    let mut index = 0;
    while index < words.len() {
        let start = words[index].start;
        let mut end = words[index].end;
        let mut text = words[index].text.clone();
        let mut line_timed = words[index].line_timed;
        let mut line_start = words[index].line_start;
        let mut speaker = words[index].speaker.clone();
        let mut next = index + 1;
        while end - start < min_duration && next < words.len() && words[next].start - end <= min_duration {
            if !words[next].text.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&words[next].text);
            }
            end = words[next].end.max(end);
            line_timed = line_timed && words[next].line_timed;
            line_start = line_start || words[next].line_start;
            if speaker.is_some() && words[next].speaker != speaker {
                speaker = None;
            }
            next += 1;
        }
        merged.push(Word { start, end, text, line_timed, line_start, speaker });
        index = next;
    }
    merged
}

struct SourceLine {
    start: f64,
    end: Option<f64>,
    text: String,
    words: Vec<(f64, String)>,
}

fn timestamp(value: &str) -> Option<f64> {
    let mut parts = value.split(':');
    let minutes = parts.next()?.parse::<f64>().ok()?;
    let seconds = parts.next()?.parse::<f64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    if !minutes.is_finite() || !seconds.is_finite() || minutes < 0.0 || seconds < 0.0 {
        return None;
    }
    Some(minutes * 60.0 + seconds)
}

fn flex_time(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok().or_else(|| timestamp(value.trim()))
}

fn strip_tag_groups(mut text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    while let Some(open) = text.find('<') {
        output.push_str(&text[..open]);
        match text[open..].find('>') {
            Some(close) => text = &text[open + close + 1..],
            None => {
                output.push_str(&text[open..]);
                text = "";
                break;
            }
        }
    }
    output.push_str(text);
    output
}

fn clean_text(text: &str) -> String {
    let mut cleaned = strip_tag_groups(text);
    loop {
        let Some(open) = cleaned.find('{') else { break };
        let Some(end) = cleaned[open..].find('}') else { break };
        let tag = &cleaned[open..open + end + 1];
        if tag.starts_with("{agent:") || tag == "{bg}" {
            cleaned.replace_range(open..open + end + 1, "");
        } else {
            break;
        }
    }
    let cleaned = cleaned.trim();
    for prefix in ["v1:", "v2:", "v1000:"] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    cleaned.to_string()
}

fn parse_line(line: &str) -> Option<SourceLine> {
    if !line.starts_with('[') {
        return None;
    }
    let close = line.find(']')?;
    let start = timestamp(&line[1..close])?;
    let mut rest = line[close + 1..].trim();
    while rest.starts_with('[') {
        let Some(extra) = rest.find(']') else { break };
        if timestamp(&rest[1..extra]).is_none() {
            break;
        }
        rest = rest[extra + 1..].trim();
    }
    let mut words = Vec::new();
    let mut line_end = None;
    let mut tail = rest;
    while let Some(open) = tail.find('<') {
        let after_open = &tail[open + 1..];
        let Some(close) = after_open.find('>') else { break };
        let Some(time) = timestamp(&after_open[..close]) else { break };
        let after = &after_open[close + 1..];
        let next = after.find('<').unwrap_or(after.len());
        let word = clean_text(&after[..next]);
        if !word.is_empty() {
            words.push((time, word));
        } else if after.trim().is_empty() {
            line_end = Some(time);
        }
        tail = after;
    }
    let end = line_end;
    if !words.is_empty() {
        if let Some(open) = rest.find('<') {
            let leading = clean_text(&rest[..open]);
            if !leading.is_empty() {
                let parts: Vec<&str> = leading.split_whitespace().collect();
                if parts.len() == 1 {
                    words.insert(0, (start, parts[0].to_string()));
                } else if parts.len() > 1 {
                    let first_time = words[0].0;
                    let span = (first_time - start).max(0.0);
                    let total: usize = parts.iter().map(|p| p.chars().count().max(1)).sum();
                    let mut cursor = start;
                    for (index, part) in parts.iter().enumerate() {
                        let end = if index + 1 == parts.len() {
                            first_time
                        } else {
                            cursor + span * part.chars().count().max(1) as f64 / total as f64
                        };
                        words.insert(index, (cursor, part.to_string()));
                        cursor = end;
                    }
                }
            }
        }
    }
    let text = clean_text(&strip_tag_groups(rest))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Some(SourceLine { start, end, text, words })
}

pub fn parse_lrc(lyrics: &str, last_word_hold: f64) -> Vec<Word> {
    let mut lines: Vec<SourceLine> = Vec::new();
    for raw_line in lyrics.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(words) = parse_word_block(trimmed) {
            if let Some(line) = lines.last_mut() {
                line.words = words;
            }
        } else if let Some(line) = parse_line(trimmed) {
            lines.push(line);
        }
    }
    let mut result = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let next = lines[index + 1..]
            .iter()
            .find(|c| c.start > line.start)
            .map(|c| c.start)
            .unwrap_or(line.start + last_word_hold.max(0.1));
        let line_end = line.end.filter(|e| *e > line.start).unwrap_or(next);
        if !line.words.is_empty() {
            for (word_index, (start, text)) in line.words.iter().enumerate() {
                let end = match line.words.get(word_index + 1) {
                    Some((time, _)) => *time,
                    None if next > *start => line_end.min(next),
                    None => line_end,
                };
                result.push(Word { start: *start, end: end.max(*start + 0.04), text: text.clone(), line_timed: false, line_start: word_index == 0, speaker: None });
            }
            continue;
        }
        distribute_line(line.start, next, &line.text, &mut result);
    }
    result
}

fn distribute_line(start: f64, next: f64, text: &str, result: &mut Vec<Word>) {
    if text.is_empty() {
        return;
    }
    let chunks: Vec<&str> = text.split_whitespace().collect();
    if chunks.len() < 2 {
        result.push(Word { start, end: next.max(start + 0.04), text: text.to_string(), line_timed: false, line_start: true, speaker: None });
        return;
    }
    let total: usize = chunks.iter().map(|c| c.chars().count().max(1)).sum();
    let span = (next - start).max(0.12);
    let mut cursor = start;
    for (index, chunk) in chunks.iter().enumerate() {
        let end = if index + 1 == chunks.len() {
            next
        } else {
            cursor + span * chunk.chars().count().max(1) as f64 / total as f64
        };
        result.push(Word { start: cursor, end: end.max(cursor + 0.04), text: chunk.to_string(), line_timed: false, line_start: index == 0, speaker: None });
        cursor = end;
    }
}

fn parse_word_block(value: &str) -> Option<Vec<(f64, String)>> {
    let body = value.strip_prefix('<')?.strip_suffix('>')?;
    if body.contains("bg:") {
        return None;
    }
    let words: Vec<_> = body
        .split('|')
        .filter_map(|entry| {
            let mut fields = entry.rsplitn(3, ':');
            let end = flex_time(fields.next()?)?;
            let start = flex_time(fields.next()?)?;
            let text = clean_text(fields.next()?);
            (!text.is_empty() && end >= start).then(|| (start, text))
        })
        .collect();
    (!words.is_empty()).then_some(words)
}
