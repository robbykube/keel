//! The DJ: playlists in Music that flow instead of shuffling at random.
//!
//! Each kind of list has an energy curve. A party warms up, climbs to a peak
//! about two thirds in, and winds down to slow songs people can still dance
//! to. Dinner stays low and even, Focus steady, Romance slow and warm, Sleep
//! keeps falling. The DJ fills the list slot by slot with the song that best
//! fits the curve at that point, and where it can, one whose tempo and key
//! sit well after the song before.
//!
//! A list can also be asked for in words ("rainy Sunday cooking"). The music
//! AI places the words among the songs, the closest songs make the pool, and
//! the words choose the curve.
//!
//! What it knows about a song: Music's tags (genre, year, tempo tag, plays,
//! hearts); once Keel has listened (dj_listen.rs), its measured tempo,
//! danceability, loudness, and key; and once the music AI has, its moods,
//! vocal or instrumental, and style. The more it knows, the less it guesses.
//!
//! The list is saved in Music as "Keel · Party" (or the words), replaced each
//! time.

use serde::{Deserialize, Serialize};

const MUSIC: &str = "http://127.0.0.1:4533/rest";

#[derive(Deserialize)]
pub struct Ask {
    #[serde(default)]
    pub kind: String,
    /// What the list is for, in the person's words. Wins over kind.
    #[serde(default)]
    pub words: String,
    #[serde(default)]
    pub minutes: u32,
    /// "1990s" and the like; empty for any year.
    #[serde(default)]
    pub decade: String,
    /// Leave out songs whose lyrics swear.
    #[serde(default)]
    pub clean: bool,
}

/// The themes a kind of list leans to.
fn kind_themes(kind: Kind) -> Vec<crate::dj_lyrics::Theme> {
    use crate::dj_lyrics::Theme;
    match kind {
        Kind::Romance => vec![Theme::Love],
        Kind::Party => vec![Theme::Party],
        _ => Vec::new(),
    }
}

/// Raises songs whose lyrics sing about what the list is for. Songs without
/// lyrics keep their place: a theme only ever adds.
pub fn lean(pool: Vec<(f32, Song)>, themes: &[crate::dj_lyrics::Theme]) -> Vec<(f32, Song)> {
    if themes.is_empty() {
        return pool;
    }
    pool.into_iter()
        .map(|(score, s)| {
            let extra = s.themes.map_or(0.0, |t| themes.iter().map(|&th| t.of(th)).fold(0.0, f32::max));
            (score + 0.5 * extra, s)
        })
        .collect()
}

#[derive(Serialize)]
pub struct Made {
    pub ok: bool,
    pub message: String,
    pub songs: usize,
    pub minutes: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Party,
    Dinner,
    Focus,
    Romance,
    Sleep,
}

impl Kind {
    fn parse(word: &str) -> Option<Kind> {
        match word.trim().to_ascii_lowercase().as_str() {
            "party" => Some(Kind::Party),
            "dinner" => Some(Kind::Dinner),
            "focus" => Some(Kind::Focus),
            "romance" => Some(Kind::Romance),
            "sleep" => Some(Kind::Sleep),
            _ => None,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Kind::Party => "Party",
            Kind::Dinner => "Dinner",
            Kind::Focus => "Focus",
            Kind::Romance => "Romance",
            Kind::Sleep => "Sleep",
        }
    }
    fn shape(self) -> &'static str {
        match self {
            Kind::Party => "It warms up, peaks about two thirds in, and ends on slow songs.",
            Kind::Dinner => "It stays low and even.",
            Kind::Focus => "It stays steady.",
            Kind::Romance => "It stays slow and warm.",
            Kind::Sleep => "It starts quiet and keeps getting calmer.",
        }
    }
    /// The curve that typed words ask for, when they say.
    fn from_words(words: &str) -> Option<Kind> {
        let words = words.to_ascii_lowercase();
        let any = |list: &[&str]| list.iter().any(|w| words.contains(w));
        if any(&["sleep", "bed", "lullaby", "nap", "wind down", "night"]) {
            Some(Kind::Sleep)
        } else if any(&["love", "romant", "sensual", "sex", "intimate", "seduct", "date night"]) {
            Some(Kind::Romance)
        } else if any(&["party", "dance", "club", "rave", "celebrat"]) {
            Some(Kind::Party)
        } else if any(&["dinner", "cooking", "dining", "brunch"]) {
            Some(Kind::Dinner)
        } else if any(&["focus", "study", "work", "concentrat", "reading", "coding"]) {
            Some(Kind::Focus)
        } else {
            None
        }
    }
}

/// What Keel measured when it listened to a song.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    pub bpm: f32,
    /// Essentia's danceability, about 0 to 3.
    pub dance: f32,
    /// Average loudness, 0 to 1.
    pub loud: f32,
    /// Camelot wheel: 1 to 12, and true for a major key. 0 when unknown.
    pub wheel: u8,
    pub major: bool,
}

/// What the music AI sensed: chances from 0 to 1, the likeliest styles, and
/// where the song sits among words (CLAP).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sense {
    pub happy: f32,
    pub sad: f32,
    pub relaxed: f32,
    pub aggressive: f32,
    pub party: f32,
    pub dance: f32,
    pub instrumental: f32,
    pub styles: Vec<(String, f32)>,
    pub clap: Vec<f32>,
}

/// One song as Music describes it.
#[derive(Clone, Debug, Default)]
pub struct Song {
    pub id: String,
    pub path: String,
    pub title: String,
    pub artist: String,
    pub genre: String,
    pub year: u32,
    pub seconds: u32,
    pub bpm: u32,
    pub plays: u32,
    pub loved: bool,
    pub heard: Option<Heard>,
    pub sense: Option<Sense>,
    /// What the lyrics beside it sing about, when it has lyrics.
    pub themes: Option<crate::dj_lyrics::Themes>,
}

impl Song {
    /// The tempo Keel trusts most: measured, else the tag. 0 when unknown.
    fn tempo(&self) -> f32 {
        match self.heard {
            Some(h) if h.bpm > 0.0 => h.bpm,
            _ => self.bpm as f32,
        }
    }
    /// The genre tag and the styles the music AI heard, as one line to match.
    fn genres(&self) -> String {
        let mut line = self.genre.clone();
        if let Some(sense) = &self.sense {
            // "Electronic---Ambient": the style after the dashes says more than
            // the broad genre before them (and "Electronic" is not lively).
            for (style, chance) in &sense.styles {
                if *chance >= 0.1 {
                    line.push(' ');
                    line.push_str(style.rsplit("---").next().unwrap_or(style));
                }
            }
        }
        line
    }
}

const LIVELY: &[&str] = &[
    "dance", "edm", "house", "techno", "trance", "disco", "electro", "pop", "hip hop", "hip-hop", "rap",
    "reggaeton", "latin", "funk", "drum and bass", "drum & bass", "dubstep", "garage", "party", "club", "afrobeat",
];
const LOUD: &[&str] = &["rock", "punk", "metal", "indie", "alternative", "ska"];
const CALM: &[&str] = &[
    "jazz", "soul", "acoustic", "ambient", "classical", "lounge", "chill", "folk", "blues", "bossa",
    "singer-songwriter", "easy listening", "r&b", "rnb", "downtempo", "new age", "ballad",
];
const STEADY: &[&str] = &[
    "ambient", "classical", "instrumental", "soundtrack", "score", "lo-fi", "lofi", "post-rock", "piano",
    "minimal", "new age",
];
const WARM: &[&str] = &["soul", "r&b", "rnb", "neo soul", "slow jam", "quiet storm", "bossa", "ballad", "love", "smooth jazz"];
const HARSH: &[&str] = &["metal", "punk", "techno", "dubstep", "drum and bass", "hardcore", "grindcore"];

fn has(genre: &str, words: &[&str]) -> bool {
    let genre = genre.to_ascii_lowercase();
    words.iter().any(|word| genre.contains(word))
}

/// A tempo as 0 to 1. Above 150 is often counted double (a slow song at 160).
fn tempo_level(bpm: f32) -> f32 {
    let bpm = if bpm > 150.0 { bpm * 0.75 } else { bpm };
    ((bpm - 60.0) / 70.0).clamp(0.05, 1.0)
}

/// How lively a song is, 0 to 1. Judged by how it sounds when Keel listened,
/// else the tempo tag, then the genre; the music AI's moods tip it.
pub fn energy(song: &Song) -> f32 {
    let base = if let Some(h) = song.heard {
        let tempo = if h.bpm > 0.0 { tempo_level(h.bpm) } else { 0.5 };
        0.45 * tempo + 0.35 * (h.dance / 2.0).clamp(0.0, 1.0) + 0.2 * h.loud.clamp(0.0, 1.0)
    } else if (50..=220).contains(&song.bpm) {
        tempo_level(song.bpm as f32)
    } else {
        let genres = song.genres();
        if has(&genres, LIVELY) {
            0.8
        } else if has(&genres, LOUD) {
            0.7
        } else if has(&genres, CALM) {
            0.3
        } else if has(&genres, STEADY) {
            0.25
        } else {
            0.5
        }
    };
    match &song.sense {
        Some(s) => (0.7 * base + 0.3 * (0.5 + 0.5 * (s.aggressive + s.party - s.relaxed))).clamp(0.0, 1.0),
        None => base.clamp(0.0, 1.0),
    }
}

/// How danceable, 0 to 1: what the music AI heard, else Essentia's measure,
/// else a guess from genre.
fn danceable(song: &Song) -> f32 {
    if let Some(s) = &song.sense {
        return s.dance;
    }
    match song.heard {
        Some(h) => (h.dance / 2.0).clamp(0.0, 1.0),
        None if has(&song.genres(), LIVELY) => 0.7,
        None if has(&song.genres(), STEADY) => 0.1,
        None => 0.4,
    }
}

/// How much a song belongs on the list at all; below zero, it is left out.
/// Where it goes on the list is the curve's job, not this one's.
pub fn fit(kind: Kind, song: &Song) -> f32 {
    let e = energy(song);
    let g = song.genres();
    let known = !song.genre.is_empty() || song.bpm > 0 || song.heard.is_some() || song.sense.is_some();
    let s = song.sense.as_ref();
    let mood = |f: fn(&Sense) -> f32| s.map_or(0.0, f);
    let base = match kind {
        Kind::Party => {
            // Slow songs are welcome at the ends; songs nobody dances to are not.
            let steady_only = has(&g, STEADY) && !has(&g, LIVELY) && !has(&g, LOUD);
            if steady_only || danceable(song) < 0.2 {
                return -1.0;
            }
            0.4 * danceable(song) + mood(|s| s.party) * 0.3 + if has(&g, LIVELY) { 0.2 } else { 0.0 }
        }
        Kind::Dinner => {
            if e > 0.75 || has(&g, HARSH) || mood(|s| s.aggressive) > 0.5 {
                return -1.0;
            }
            (if has(&g, CALM) { 0.4 } else { 0.1 }) + mood(|s| s.relaxed) * 0.3 + mood(|s| s.happy) * 0.2
        }
        Kind::Focus => {
            if e > 0.7 || has(&g, &["rap", "hip hop", "hip-hop", "metal", "punk"]) || mood(|s| s.aggressive) > 0.5 {
                return -1.0;
            }
            (if has(&g, STEADY) { 0.5 } else { 0.1 }) + mood(|s| s.instrumental) * 0.4 + mood(|s| s.relaxed) * 0.2
        }
        Kind::Romance => {
            if e > 0.65 || has(&g, HARSH) || mood(|s| s.aggressive) > 0.4 {
                return -1.0;
            }
            (if has(&g, WARM) { 0.4 } else if has(&g, CALM) { 0.2 } else { 0.0 })
                + mood(|s| s.relaxed) * 0.3
                + mood(|s| 1.0 - s.instrumental) * 0.1
        }
        Kind::Sleep => {
            if e > 0.5 || has(&g, HARSH) || has(&g, LIVELY) || mood(|s| s.aggressive) > 0.3 {
                return -1.0;
            }
            (if has(&g, STEADY) || has(&g, CALM) { 0.4 } else { 0.0 })
                + mood(|s| s.relaxed) * 0.4
                + mood(|s| s.instrumental) * 0.3
                - mood(|s| s.happy) * 0.1
        }
    };
    // Songs people like come first; a song Music knows nothing about last.
    base + liked(song) - if known { 0.0 } else { 0.4 }
}

fn liked(song: &Song) -> f32 {
    let heart = if song.loved { 0.25 } else { 0.0 };
    heart + (song.plays.min(20) as f32 / 20.0) * 0.2
}

/// The energy the list wants at a point, 0 (start) to 1 (end).
pub fn curve(kind: Kind, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let between = |a: f32, b: f32, x: f32| a + (b - a) * x;
    let arch = (std::f32::consts::PI * t).sin();
    match kind {
        // Warm up, climb to the peak at 70%, wind down to slow dances.
        Kind::Party => {
            if t < 0.15 {
                between(0.5, 0.65, t / 0.15)
            } else if t < 0.7 {
                between(0.65, 0.92, (t - 0.15) / 0.55)
            } else {
                between(0.92, 0.3, (t - 0.7) / 0.3)
            }
        }
        Kind::Dinner => 0.3 + 0.08 * arch,
        Kind::Focus => 0.35,
        Kind::Romance => 0.32 + 0.08 * arch,
        Kind::Sleep => between(0.3, 0.08, t),
    }
}

/// How well a song follows the one before: close tempo, and a key next to it
/// on the Camelot wheel. Only measured songs are judged on key.
fn flow(prev: &Song, next: &Song) -> f32 {
    let mut score = 0.0;
    let (a, b) = (prev.tempo(), next.tempo());
    if a > 0.0 && b > 0.0 {
        score -= ((a - b).abs() / 40.0).min(1.0) * 0.25;
    }
    if let (Some(p), Some(n)) = (prev.heard, next.heard) {
        score += keys_match(p, n) * 0.2;
    }
    score
}

/// 1 for the same key, 0.7 for a neighbour on the wheel, 0 otherwise.
pub fn keys_match(a: Heard, b: Heard) -> f32 {
    if a.wheel == 0 || b.wheel == 0 {
        return 0.0;
    }
    let step = (a.wheel as i32 - b.wheel as i32).rem_euclid(12);
    match (step, a.major == b.major) {
        (0, true) => 1.0,
        (0, false) | (1, true) | (11, true) => 0.7,
        _ => 0.0,
    }
}

/// A key as Essentia names it ("F#", "Bb", and "major" or "minor") on the
/// Camelot wheel.
pub fn wheel(key: &str, scale: &str) -> (u8, bool) {
    let mut chars = key.trim().chars();
    let base = match chars.next().map(|c| c.to_ascii_uppercase()) {
        Some('C') => 0,
        Some('D') => 2,
        Some('E') => 4,
        Some('F') => 5,
        Some('G') => 7,
        Some('A') => 9,
        Some('B') => 11,
        _ => return (0, false),
    };
    let pc: i32 = match chars.next() {
        Some('#') => base + 1,
        Some('b') => base - 1,
        _ => base,
    };
    let major = !scale.trim().eq_ignore_ascii_case("minor");
    // A minor key sits beside its relative major (three steps up).
    let pc = if major { pc } else { pc + 3 }.rem_euclid(12);
    (((pc * 7) % 12 + 7) as u8 % 12 + 1, major)
}

fn decade_of(word: &str) -> Option<(u32, u32)> {
    let digits: String = word.chars().filter(|c| c.is_ascii_digit()).collect();
    let start: u32 = match digits.len() {
        4 => digits.parse().ok()?,
        2 => {
            let short: u32 = digits.parse().ok()?;
            if short >= 30 { 1900 + short } else { 2000 + short }
        }
        _ => return None,
    };
    let start = start - start % 10;
    Some((start, start + 9))
}

/// How close two places among words are: 1 the same, 0 unrelated.
pub fn closeness(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return -1.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let size = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    dot / (size(a) * size(b))
}

/// The songs that best match typed words, scored 0 to 1 by closeness (plus
/// a little for songs people like). Only songs the music AI heard can match.
pub fn word_pool(songs: &[Song], place: &[f32], keep: usize) -> Vec<(f32, Song)> {
    let mut close: Vec<(f32, &Song)> = songs
        .iter()
        .filter_map(|s| Some((closeness(&s.sense.as_ref()?.clap, place), s)))
        .filter(|(c, _)| *c > -1.0)
        .collect();
    close.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    close.truncate(keep);
    let (Some(top), Some(low)) = (close.first().map(|c| c.0), close.last().map(|c| c.0)) else {
        return Vec::new();
    };
    let span = (top - low).max(1e-3);
    close.into_iter().map(|(c, s)| ((c - low) / span + liked(s) * 0.5, s.clone())).collect()
}

/// Fills about `minutes` slot by slot along `curve`. `pool` holds each song
/// with how much it belongs; each artist is kept to a fair share and never
/// plays within two songs of itself.
pub fn fill(pool: Vec<(f32, Song)>, minutes: u32, curve: &dyn Fn(f32) -> f32) -> Vec<Song> {
    let mut pool = pool;
    if pool.is_empty() {
        return Vec::new();
    }
    let want = minutes.max(10) * 60;
    let average = (pool.iter().map(|(_, s)| s.seconds as u64).sum::<u64>() / pool.len() as u64).max(60) as u32;
    let slots = ((want + average - 1) / average).max(2);
    // About one song in eight per artist, never fewer than two.
    let share = (slots as usize / 8).max(2);
    let mut per_artist: std::collections::HashMap<String, usize> = Default::default();
    let mut list: Vec<Song> = Vec::new();
    let mut total = 0;
    while total < want && !pool.is_empty() {
        let target = curve(list.len() as f32 / (slots - 1) as f32);
        let recent: Vec<String> = list.iter().rev().take(2).map(|s| s.artist.to_ascii_lowercase()).collect();
        let best = pool
            .iter()
            .enumerate()
            .filter(|(_, (_, s))| {
                let artist = s.artist.to_ascii_lowercase();
                !recent.contains(&artist) && per_artist.get(&artist).copied().unwrap_or(0) < share
            })
            .map(|(i, (score, s))| {
                let follows = list.last().map_or(0.0, |prev| flow(prev, s));
                (i, score - 1.6 * (energy(s) - target).abs() + follows)
            })
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let Some((index, _)) = best else { break };
        let (_, song) = pool.swap_remove(index);
        *per_artist.entry(song.artist.to_ascii_lowercase()).or_default() += 1;
        total += song.seconds;
        list.push(song);
    }
    list
}

/// Songs that suit a kind of list, from the decade asked for. `jitter` gives
/// each song a small nudge so a new list is not the same as the last.
fn kind_pool(kind: Kind, songs: &[Song], decade: Option<(u32, u32)>, jitter: &dyn Fn(usize) -> f32) -> Vec<(f32, Song)> {
    songs
        .iter()
        .enumerate()
        .filter(|(_, s)| decade.map_or(true, |(from, to)| (from..=to).contains(&s.year)))
        .map(|(i, s)| (fit(kind, s) + jitter(i) * 0.15, s))
        .filter(|(score, _)| *score >= 0.0)
        .map(|(score, s)| (score, s.clone()))
        .collect()
}

fn playable(songs: &[Song]) -> Vec<Song> {
    songs.iter().filter(|s| s.seconds > 0 && !s.id.is_empty()).cloned().collect()
}

/// A kind of list, picked and ordered.
pub fn pick(kind: Kind, songs: &[Song], minutes: u32, decade: Option<(u32, u32)>, jitter: &dyn Fn(usize) -> f32) -> Vec<Song> {
    fill(lean(kind_pool(kind, &playable(songs), decade, jitter), &kind_themes(kind)), minutes, &|t| curve(kind, t))
}

/// A list asked for in words: the closest songs, along the curve the words
/// ask for, or held at the matching songs' own energy when they do not say.
pub fn pick_words(words: &str, place: &[f32], songs: &[Song], minutes: u32, decade: Option<(u32, u32)>) -> Vec<Song> {
    let songs: Vec<Song> = playable(songs)
        .into_iter()
        .filter(|s| decade.map_or(true, |(from, to)| (from..=to).contains(&s.year)))
        .collect();
    let average = (songs.iter().map(|s| s.seconds as u64).sum::<u64>() / songs.len().max(1) as u64).max(60) as u32;
    let slots = (minutes.max(10) * 60 / average) as usize + 1;
    let pool = lean(word_pool(&songs, place, (slots * 3).max(40)), &crate::dj_lyrics::asked(words));
    match Kind::from_words(words) {
        Some(kind) => fill(pool, minutes, &|t| curve(kind, t)),
        None => {
            let mut levels: Vec<f32> = pool.iter().map(|(_, s)| energy(s)).collect();
            levels.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let middle = levels.get(levels.len() / 2).copied().unwrap_or(0.5);
            fill(pool, minutes, &move |_| middle)
        }
    }
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|_| "Keel could not reach Music.".to_string())
}

fn auth() -> Result<Vec<(&'static str, String)>, String> {
    let cred = crate::launch::creds("music").ok_or("Keel has no sign-in for Music. Give it one in Settings, under saved sign-ins.")?;
    Ok(vec![
        ("u", cred.user),
        // Music is on this computer, so the password never leaves it.
        ("p", format!("enc:{}", hex(&cred.password))),
        ("v", "1.16.1".into()),
        ("c", "keel".into()),
        ("f", "json".into()),
    ])
}

async fn call(http: &reqwest::Client, method: &str, params: &[(&'static str, String)]) -> Result<serde_json::Value, String> {
    let mut form = auth()?;
    form.extend(params.iter().cloned());
    let answer = http
        .post(format!("{MUSIC}/{method}.view"))
        .form(&form)
        .send()
        .await
        .map_err(|_| "Music is not answering. Open it on Apps first.".to_string())?;
    let body: serde_json::Value = answer.json().await.map_err(|_| "Music gave an answer Keel could not read.".to_string())?;
    let reply = body.get("subsonic-response").cloned().unwrap_or_default();
    if reply.get("status").and_then(|v| v.as_str()) != Some("ok") {
        let said = reply.pointer("/error/message").and_then(|v| v.as_str()).unwrap_or("it said no");
        return Err(format!("Music did not do that: {said}."));
    }
    Ok(reply)
}

/// Music reports a song's file as it sees it (/music/...); Keel's listening
/// notes use the path inside Media/Music.
pub fn inside_music(path: &str) -> String {
    let path = path.trim_start_matches("/music/");
    path.trim_start_matches('/').to_string()
}

fn song_of(value: &serde_json::Value) -> Song {
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let number = |key: &str| value.get(key).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    Song {
        id: text("id"),
        path: inside_music(&text("path")),
        title: text("title"),
        artist: text("artist"),
        genre: text("genre"),
        year: number("year"),
        seconds: number("duration"),
        bpm: number("bpm"),
        plays: number("playCount"),
        loved: value.get("starred").is_some(),
        heard: None,
        sense: None,
        themes: None,
    }
}

async fn all_songs(http: &reqwest::Client) -> Result<Vec<Song>, String> {
    let mut songs = Vec::new();
    for page in 0..200u32 {
        let reply = call(
            http,
            "search3",
            &[
                ("query", String::new()),
                ("songCount", "500".into()),
                ("songOffset", (page * 500).to_string()),
                ("artistCount", "0".into()),
                ("albumCount", "0".into()),
            ],
        )
        .await?;
        let batch = reply.pointer("/searchResult3/song").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let done = batch.len() < 500;
        songs.extend(batch.iter().map(song_of));
        if done {
            break;
        }
    }
    Ok(songs)
}

/// Asks Music to look at the folder again now, after songs moved.
pub async fn rescan() {
    if let Ok(http) = client() {
        let _ = call(&http, "startScan", &[]).await;
    }
}

/// Every song Music knows, with its tags (for Karaoke's list).
pub async fn library() -> Result<Vec<Song>, String> {
    all_songs(&client()?).await
}

/// Saves the list in Music, replacing the last one of the same name.
async fn save(http: &reqwest::Client, name: &str, songs: &[Song]) -> Result<(), String> {
    let lists = call(http, "getPlaylists", &[]).await?;
    let existing = lists
        .pointer("/playlists/playlist")
        .and_then(|v| v.as_array())
        .and_then(|all| all.iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name)))
        .and_then(|p| p.get("id").and_then(|v| v.as_str()).map(str::to_string));
    let mut params: Vec<(&'static str, String)> = match existing {
        Some(id) => vec![("playlistId", id)],
        None => vec![("name", name.to_string())],
    };
    params.extend(songs.iter().map(|s| ("songId", s.id.clone())));
    call(http, "createPlaylist", &params).await.map(|_| ())
}

fn nudge() -> impl Fn(usize) -> f32 {
    let mut seed = [0u8; 8];
    let _ = getrandom::getrandom(&mut seed);
    let seed = u64::from_le_bytes(seed);
    move |i: usize| {
        let mut x = seed ^ (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        (x % 1000) as f32 / 1000.0
    }
}

/// A list's name in Music from typed words: short, one line.
fn words_title(words: &str) -> String {
    let words = crate::dj_listen::clean_words(words);
    let mut title: String = words.chars().take(40).collect();
    if words.chars().count() > 40 {
        title.push('…');
    }
    let mut chars = title.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => title,
    }
}

pub async fn make(ask: Ask) -> Result<Made, String> {
    let words = ask.words.trim().to_string();
    let kind = if words.is_empty() {
        Some(Kind::parse(&ask.kind).ok_or("Choose a kind of list, or type what it is for.")?)
    } else {
        None
    };
    let minutes = if ask.minutes == 0 { 120 } else { ask.minutes.clamp(15, 600) };
    let decade = if ask.decade.trim().is_empty() {
        None
    } else {
        Some(decade_of(&ask.decade).ok_or("Type a decade like 1990s.")?)
    };
    let http = client()?;
    let mut songs = all_songs(&http).await?;
    if songs.is_empty() {
        return Err("Music has no songs yet. Put some in Media/Music; Music finds them within the hour.".into());
    }
    let known = tokio::task::spawn_blocking(crate::dj_listen::known).await.unwrap_or_default();
    let paths: Vec<String> = songs.iter().map(|s| s.path.clone()).collect();
    let themes = tokio::task::spawn_blocking(move || crate::dj_lyrics::all(&paths)).await.unwrap_or_default();
    let (mut measured, mut sensed) = (0, 0);
    for song in &mut songs {
        if let Some((heard, sense)) = known.get(&song.path) {
            song.heard = *heard;
            song.sense = sense.clone();
        }
        song.themes = themes.get(&song.path).copied();
        measured += song.heard.is_some() as usize;
        sensed += song.sense.is_some() as usize;
    }
    if ask.clean {
        // Only songs whose lyrics Keel read and found clean, or that the
        // music AI hears as instrumental, can be sure to be clean.
        songs.retain(|s| match s.themes {
            Some(t) => !t.explicit,
            None => s.sense.as_ref().is_some_and(|x| x.instrumental >= 0.7),
        });
    }
    let (name, list, shape) = match kind {
        Some(kind) => {
            let jitter = nudge();
            (format!("Keel · {}", kind.title()), pick(kind, &songs, minutes, decade, &jitter), kind.shape().to_string())
        }
        None => {
            if sensed == 0 {
                return Err("Lists from your own words need the music AI to have listened. Press Listen to songs first.".into());
            }
            let asked = words.clone();
            let place = tokio::task::spawn_blocking(move || crate::dj_listen::words_place(&asked))
                .await
                .map_err(|_| "The music AI did not answer.".to_string())??;
            let shape = Kind::from_words(&words).map_or("It holds the feel of your words.", |k| k.shape()).to_string();
            (format!("Keel · {}", words_title(&words)), pick_words(&words, &place, &songs, minutes, decade), shape)
        }
    };
    if list.len() < 5 {
        return Err(format!(
            "Only {} songs suit that list{}. {}",
            list.len(),
            if decade.is_some() { " from that decade" } else { "" },
            if ask.clean {
                "No explicit lyrics keeps only songs whose lyrics Keel has read, so add lyrics with LRCGET, or untick it."
            } else {
                "Add more songs, or try another kind."
            }
        ));
    }
    save(&http, &name, &list).await?;
    let made = list.iter().map(|s| s.seconds).sum::<u32>() / 60;
    let how = if measured == 0 && sensed == 0 {
        " Chosen by tags. Listen to songs on this card to choose by how they sound.".to_string()
    } else if sensed < songs.len() {
        format!(" Keel has listened to {} of {} songs so far.", measured.max(sensed), songs.len())
    } else {
        String::new()
    };
    Ok(Made {
        ok: true,
        message: format!("{name} is in Music: {} songs, about {made} minutes. {shape}{how}", list.len()),
        songs: list.len(),
        minutes: made,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_romance_list_leans_to_love_songs() {
        let mut love = Song { id: "a".into(), ..Default::default() };
        love.themes = Some(crate::dj_lyrics::Themes { love: 1.0, ..Default::default() });
        let plain = Song { id: "b".into(), ..Default::default() };
        let leaned = lean(vec![(0.5, love), (0.5, plain)], &kind_themes(Kind::Romance));
        assert!(leaned[0].0 > leaned[1].0);
        assert_eq!(leaned[1].0, 0.5, "no lyrics keeps its place");
        assert!(kind_themes(Kind::Focus).is_empty());
    }

    fn song(id: &str, artist: &str, genre: &str, bpm: u32) -> Song {
        Song { id: id.into(), artist: artist.into(), genre: genre.into(), year: 1995, seconds: 200, bpm, ..Default::default() }
    }

    fn heard(bpm: f32, dance: f32, loud: f32) -> Heard {
        Heard { bpm, dance, loud, wheel: 8, major: true }
    }

    #[test]
    fn how_a_song_sounds_wins_over_its_tags() {
        assert!(energy(&song("a", "x", "Jazz", 128)) > 0.8);
        assert!(energy(&song("a", "x", "Dance", 0)) > energy(&song("b", "x", "Jazz", 0)));
        assert_eq!(energy(&song("a", "x", "", 0)), 0.5);
        assert!(energy(&song("a", "x", "", 170)) < energy(&song("b", "x", "", 128)));
        let mut slow_dance = song("a", "x", "Dance", 128);
        slow_dance.heard = Some(heard(72.0, 0.6, 0.3));
        assert!(energy(&slow_dance) < 0.4, "{}", energy(&slow_dance));
        let mut calm = slow_dance.clone();
        calm.sense = Some(Sense { relaxed: 0.9, ..Default::default() });
        assert!(energy(&calm) < energy(&slow_dance));
    }

    #[test]
    fn the_ai_s_styles_count_as_genre() {
        let mut untagged = song("a", "x", "", 0);
        assert!(fit(Kind::Sleep, &untagged) < fit(Kind::Sleep, &song("b", "y", "Ambient", 0)));
        untagged.sense = Some(Sense { styles: vec![("Electronic---Ambient".into(), 0.8)], relaxed: 0.9, instrumental: 0.9, ..Default::default() });
        assert!(untagged.genres().contains("Ambient"));
        assert!(fit(Kind::Sleep, &untagged) > 0.8);
    }

    #[test]
    fn a_party_keeps_slow_songs_but_not_ones_nobody_dances_to() {
        assert!(fit(Kind::Party, &song("a", "x", "Classical", 0)) < 0.0);
        assert!(fit(Kind::Party, &song("a", "x", "Soul", 0)) >= 0.0);
        assert!(fit(Kind::Party, &song("a", "x", "House", 0)) > fit(Kind::Party, &song("b", "x", "Soul", 0)));
        assert!(fit(Kind::Dinner, &song("a", "x", "Techno", 0)) < 0.0);
        assert!(fit(Kind::Dinner, &song("a", "x", "Jazz", 0)) > 0.0);
        let mut loved = song("a", "x", "Pop", 0);
        let plain = loved.clone();
        loved.loved = true;
        assert!(fit(Kind::Party, &loved) > fit(Kind::Party, &plain));
    }

    #[test]
    fn sleep_and_romance_stay_gentle() {
        assert!(fit(Kind::Sleep, &song("a", "x", "House", 0)) < 0.0);
        assert!(fit(Kind::Sleep, &song("a", "x", "Ambient", 0)) > 0.0);
        assert!(fit(Kind::Romance, &song("a", "x", "Metal", 0)) < 0.0);
        assert!(fit(Kind::Romance, &song("a", "x", "Neo Soul", 0)) > fit(Kind::Romance, &song("b", "y", "Folk", 0)));
        let mut angry = song("a", "x", "Soul", 0);
        angry.sense = Some(Sense { aggressive: 0.8, ..Default::default() });
        assert!(fit(Kind::Romance, &angry) < 0.0);
        assert!(curve(Kind::Sleep, 1.0) < curve(Kind::Sleep, 0.0));
    }

    #[test]
    fn a_party_warms_up_peaks_and_ends_slow() {
        assert!(curve(Kind::Party, 0.0) < curve(Kind::Party, 0.7));
        assert!(curve(Kind::Party, 1.0) < curve(Kind::Party, 0.0));
        let mut songs = Vec::new();
        for i in 0..60u32 {
            let genre = ["House", "Pop", "Soul", "Disco", "R&B"][i as usize % 5];
            songs.push(song(&format!("s{i}"), &format!("a{i}"), genre, 70 + (i % 12) * 6));
        }
        let list = pick(Kind::Party, &songs, 60, None, &|_| 0.0);
        let e: Vec<f32> = list.iter().map(energy).collect();
        let n = e.len();
        let third = n / 3;
        let start: f32 = e[..third].iter().sum::<f32>() / third as f32;
        let peak: f32 = e[third..n - third].iter().cloned().fold(0.0, f32::max);
        let end: f32 = e[n - 3..].iter().sum::<f32>() / 3.0;
        assert!(peak > start && end < start, "{e:?}");
    }

    #[test]
    fn one_artist_does_not_take_over_or_play_close_together() {
        let mut songs: Vec<Song> = (0..20).map(|i| song(&format!("s{i}"), "Same", "House", 0)).collect();
        songs.extend((0..20).map(|i| song(&format!("o{i}"), &format!("Other{i}"), "Pop", 0)));
        let list = pick(Kind::Party, &songs, 60, None, &|_| 0.0);
        assert!(list.iter().filter(|s| s.artist == "Same").count() <= 2);
        assert!(list.windows(3).all(|w| w[0].artist != w[1].artist && w[0].artist != w[2].artist && w[1].artist != w[2].artist));
        let minutes: u32 = list.iter().map(|s| s.seconds).sum::<u32>() / 60;
        assert!((60..64).contains(&minutes), "{minutes}");
    }

    #[test]
    fn typed_words_pick_the_songs_closest_to_them() {
        // Two directions among words: "rain" songs and "beach" songs.
        let place = |rain: f32| {
            let mut v = vec![0.0; 64];
            v[0] = rain;
            v[1] = 1.0 - rain;
            v
        };
        let mut songs = Vec::new();
        for i in 0..40u32 {
            let mut s = song(&format!("s{i}"), &format!("a{i}"), "", 0);
            s.sense = Some(Sense { clap: place(if i < 20 { 0.95 } else { 0.05 }), ..Default::default() });
            songs.push(s);
        }
        songs.push(song("untagged", "z", "Pop", 0));
        let list = pick_words("rainy afternoon", &place(1.0), &songs, 30, None);
        assert!(!list.is_empty());
        assert!(list.iter().all(|s| s.id.trim_start_matches('s').parse::<u32>().is_ok_and(|n| n < 20)), "only rain songs");
        assert_eq!(Kind::from_words("music to fall asleep to"), Some(Kind::Sleep));
        assert_eq!(Kind::from_words("lovemaking"), Some(Kind::Romance));
        assert_eq!(Kind::from_words("rainy afternoon"), None);
        assert!((closeness(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert_eq!(closeness(&[1.0], &[1.0, 0.0]), -1.0);
        assert_eq!(words_title("slow sunday cooking"), "Slow sunday cooking");
    }

    #[test]
    fn the_next_song_sits_well_after_the_last() {
        let mut prev = song("a", "x", "Pop", 0);
        prev.heard = Some(heard(120.0, 1.5, 0.7));
        let mut near = song("b", "y", "Pop", 0);
        near.heard = Some(Heard { wheel: 9, ..heard(122.0, 1.5, 0.7) });
        let mut far = song("c", "z", "Pop", 0);
        far.heard = Some(Heard { wheel: 2, ..heard(90.0, 1.5, 0.7) });
        assert!(flow(&prev, &near) > flow(&prev, &far));
    }

    #[test]
    fn keys_land_on_the_camelot_wheel() {
        assert_eq!(wheel("C", "major"), (8, true));
        assert_eq!(wheel("A", "minor"), (8, false));
        assert_eq!(wheel("G", "major"), (9, true));
        assert_eq!(wheel("F", "major"), (7, true));
        assert_eq!(wheel("B", "major"), (1, true));
        assert_eq!(wheel("C", "minor"), (5, false));
        assert_eq!(wheel("F#", "minor"), (11, false));
        assert_eq!(wheel("Bb", "major"), (6, true));
        assert_eq!(wheel("?", "major"), (0, false));
        let c = Heard { wheel: 8, major: true, ..Default::default() };
        assert_eq!(keys_match(c, Heard { wheel: 8, major: false, ..c }), 0.7);
        assert_eq!(keys_match(c, Heard { wheel: 9, ..c }), 0.7);
        assert_eq!(keys_match(Heard { wheel: 12, ..c }, Heard { wheel: 1, ..c }), 0.7);
        assert_eq!(keys_match(c, Heard { wheel: 3, ..c }), 0.0);
    }

    #[test]
    fn a_decade_narrows_the_list() {
        assert_eq!(decade_of("1990s"), Some((1990, 1999)));
        assert_eq!(decade_of("90s"), Some((1990, 1999)));
        assert_eq!(decade_of("2010"), Some((2010, 2019)));
        assert_eq!(decade_of("lots"), None);
        let mut songs = vec![song("a", "x", "Pop", 0), song("b", "y", "Pop", 0)];
        songs[1].year = 2012;
        let list = pick(Kind::Party, &songs, 15, Some((2010, 2019)), &|_| 0.0);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "b");
    }

    #[test]
    fn music_s_song_is_read_with_its_tags() {
        let value = serde_json::json!({"id":"9","path":"/music/A/B/01.mp3","artist":"A","genre":"Disco","year":1979,"duration":245,"bpm":118,"playCount":4,"starred":"2026-01-01"});
        let s = song_of(&value);
        assert_eq!((s.id.as_str(), s.path.as_str(), s.genre.as_str(), s.year, s.seconds, s.bpm, s.plays, s.loved), ("9", "A/B/01.mp3", "Disco", 1979, 245, 118, 4, true));
        assert!(!song_of(&serde_json::json!({"id":"1"})).loved);
        assert_eq!(inside_music("A/b.mp3"), "A/b.mp3");
        assert_eq!(hex("ab"), "6162");
    }
}
