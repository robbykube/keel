//! Karaoke: sing along to songs in Media/Music, with the singer taken out.
//!
//! A song can be sung when it has timed lyrics (a .lrc file beside it, the
//! kind LRCGET downloads) and Keel has made a copy without the singer. The
//! list shows every song: ready ones play; ones with timed lyrics can be
//! tagged to prepare; ones without lyrics, or with lyrics that have no
//! timing, are greyed out with the reason.
//!
//! Preparing runs the music AI's Demucs model on this computer, one song at a
//! time, in the background (dj-ai.sh karaoke). The copies live in
//! /var/lib/keel/karaoke/songs, never in Media/Music.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const MUSIC_DIR: &str = "/srv/keel/files/Media/Music";
const DIR: &str = "/var/lib/keel/karaoke";
const WORK: &str = "/var/lib/keel/karaoke/work";
const SONGS: &str = "/var/lib/keel/karaoke/songs";
const READY_MARK: &str = "/var/lib/keel/dj/ai/karaoke-ready";

static PREPARING: AtomicBool = AtomicBool::new(false);
static NOW: Mutex<String> = Mutex::new(String::new());

/// A song Keel has taken the singer out of, as the file was then.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Made {
    size: u64,
    time: u64,
    /// The copy's name in SONGS; empty when Keel could not make one.
    file: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Index {
    songs: HashMap<String, Made>,
    queue: VecDeque<String>,
    #[serde(default)]
    message: String,
}

fn index_path() -> PathBuf {
    Path::new(DIR).join("index.json")
}

fn load() -> Index {
    fs::read(index_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn store(index: &Index) {
    let _ = fs::create_dir_all(DIR);
    let path = index_path();
    let tmp = path.with_extension("json.tmp");
    if let Ok(body) = serde_json::to_vec(index) {
        if fs::write(&tmp, body).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// One line of lyrics and when it starts.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Line {
    pub ms: u64,
    pub text: String,
}

/// Reads a .lrc file: "[01:02.50]words", several times on a line, an
/// [offset:+250] tag, and word-by-word <01:02.80> marks (dropped). Lines with
/// no time are ignored. Empty when nothing is timed.
pub fn parse_lrc(text: &str) -> Vec<Line> {
    let mut offset: i64 = 0;
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        while let Some(body) = rest.strip_prefix('[') {
            let Some(end) = body.find(']') else { break };
            let tag = &body[..end];
            rest = &body[end + 1..];
            if let Some(value) = tag.strip_prefix("offset:") {
                offset = value.trim().parse().unwrap_or(0);
            } else if let Some(ms) = lrc_time(tag) {
                times.push(ms);
            }
        }
        if times.is_empty() {
            continue;
        }
        let words = strip_word_marks(rest).trim().to_string();
        for ms in times {
            // A positive offset makes lyrics come sooner.
            lines.push(Line { ms: (ms as i64 - offset).max(0) as u64, text: words.clone() });
        }
    }
    lines.sort_by_key(|l| l.ms);
    lines
}

/// "mm:ss", "mm:ss.xx" or "mm:ss:xx" as milliseconds.
fn lrc_time(tag: &str) -> Option<u64> {
    let (minutes, seconds) = tag.split_once(':')?;
    let minutes: u64 = minutes.trim().parse().ok()?;
    let seconds = seconds.replacen(':', ".", 1);
    let seconds: f64 = seconds.trim().parse().ok()?;
    (seconds < 60.0).then(|| minutes * 60_000 + (seconds * 1000.0).round() as u64)
}

fn strip_word_marks(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        match rest[start..].find('>') {
            Some(end) if lrc_time(&rest[start + 1..start + end]).is_some() => rest = &rest[start + end + 1..],
            _ => {
                out.push('<');
                rest = &rest[start + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A path inside Media/Music that Keel will touch: no way out of the folder.
fn safe(rel: &str) -> bool {
    crate::dj_listen::listable(rel)
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && rel.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

fn song_file(rel: &str) -> Option<PathBuf> {
    safe(rel).then(|| Path::new(MUSIC_DIR).join(rel))
}

/// The .lrc beside a song (Song.mp3 → Song.lrc, any case).
fn lyrics_file(song: &Path) -> Option<PathBuf> {
    ["lrc", "LRC", "Lrc"].iter().map(|ext| song.with_extension(ext)).find(|p| p.is_file())
}

/// The song's timed lyrics, if it has them.
pub fn lyrics(rel: &str) -> Option<Vec<Line>> {
    let file = lyrics_file(&song_file(rel)?)?;
    let lines = parse_lrc(&String::from_utf8_lossy(&fs::read(file).ok()?));
    (!lines.is_empty()).then_some(lines)
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    let time = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((meta.len(), time))
}

/// The singer-free copy of a song, when it is made and the song unchanged.
pub fn track_file(rel: &str) -> Option<PathBuf> {
    let index = load();
    let made = index.songs.get(rel)?;
    let (size, time) = stamp(&song_file(rel)?)?;
    (made.size == size && made.time == time && !made.file.is_empty())
        .then(|| Path::new(SONGS).join(&made.file))
        .filter(|p| p.is_file())
}

/// A copy's file name: the same song always gets the same name.
fn file_name(rel: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in rel.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}.mp3")
}

#[derive(Serialize)]
pub struct Entry {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub seconds: u32,
    /// "ready", "queued", "preparing", "prepare" (can be tagged),
    /// "failed", "plain" (lyrics with no timing), "none" (no lyrics).
    pub state: &'static str,
    pub note: String,
}

fn state_of(rel: &str, index: &Index, now: &str) -> (&'static str, String) {
    let Some(file) = song_file(rel) else {
        return ("none", "Keel cannot read this song's file name.".into());
    };
    let timed = match lyrics_file(&file) {
        None => return ("none", "No lyrics. Add them with LRCGET (see the Music guide).".into()),
        Some(lrc) => !parse_lrc(&String::from_utf8_lossy(&fs::read(lrc).unwrap_or_default())).is_empty(),
    };
    if !timed {
        return ("plain", "The lyrics have no timing, so they cannot follow the song.".into());
    }
    if now == rel {
        return ("preparing", "Taking the singer out now.".into());
    }
    if index.queue.iter().any(|q| q == rel) {
        return ("queued", "Waiting to be prepared.".into());
    }
    match (index.songs.get(rel), stamp(&file)) {
        (Some(made), Some((size, time))) if made.size == size && made.time == time => {
            if made.file.is_empty() {
                ("failed", "Keel could not take the singer out of this song.".into())
            } else {
                ("ready", String::new())
            }
        }
        _ => ("prepare", "Tag it to prepare: Keel takes the singer out, a few minutes a song.".into()),
    }
}

/// Every song Music knows, with whether it can be sung.
pub async fn songs() -> Result<Vec<Entry>, String> {
    let library = crate::dj::library().await?;
    tokio::task::spawn_blocking(move || {
        let index = load();
        let now = NOW.lock().map(|n| n.clone()).unwrap_or_default();
        let mut list: Vec<Entry> = library
            .into_iter()
            .filter(|s| !s.path.is_empty())
            .map(|s| {
                let (state, note) = state_of(&s.path, &index, &now);
                Entry { path: s.path, title: s.title, artist: s.artist, seconds: s.seconds, state, note }
            })
            .collect();
        list.sort_by(|a, b| (a.artist.to_lowercase(), a.title.to_lowercase()).cmp(&(b.artist.to_lowercase(), b.title.to_lowercase())));
        list
    })
    .await
    .map_err(|_| "Keel could not read the songs.".to_string())
}

#[derive(Serialize, Default)]
pub struct Status {
    pub preparing: bool,
    pub now: String,
    pub waiting: usize,
    pub message: String,
}

pub fn status() -> Status {
    let index = load();
    let preparing = PREPARING.load(Ordering::SeqCst);
    let now = NOW.lock().map(|n| n.clone()).unwrap_or_default();
    Status {
        preparing,
        waiting: index.queue.len(),
        message: if preparing && now.is_empty() {
            "Downloading the Karaoke part of the music AI. This happens once.".into()
        } else if preparing {
            format!("Taking the singer out. {} more waiting.", index.queue.len())
        } else {
            index.message.clone()
        },
        now,
    }
}

/// Tags songs to prepare and starts on them in the background.
pub fn prepare(paths: &[String]) -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err("Karaoke runs on the Keel computer.".into());
    }
    crate::dj_listen::ai_allowed()?;
    if !Path::new(crate::dj_listen::AI_READY).is_file() {
        return Err("Press Listen to songs on the Music card first; Karaoke uses the same music AI.".into());
    }
    let added = {
        let _guard = lock();
        let mut index = load();
        let now = NOW.lock().map(|n| n.clone()).unwrap_or_default();
        let mut added = 0;
        for rel in paths {
            if state_of(rel, &index, &now).0 == "prepare" || state_of(rel, &index, &now).0 == "failed" {
                index.songs.remove(rel);
                index.queue.push_back(rel.clone());
                added += 1;
            }
        }
        store(&index);
        added
    };
    if added == 0 {
        return Err("None of those songs can be prepared. A song needs timed lyrics first.".into());
    }
    start_worker();
    Ok(format!("Tagged {added} song{} to prepare. Keel takes the singer out of each, a few minutes a song.", if added == 1 { "" } else { "s" }))
}

/// Untags a song that is waiting.
pub fn unqueue(rel: &str) {
    let _guard = lock();
    let mut index = load();
    index.queue.retain(|q| q != rel);
    store(&index);
}

fn set_now(rel: &str) {
    if let Ok(mut now) = NOW.lock() {
        *now = rel.to_string();
    }
}

fn start_worker() {
    if PREPARING.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let finish = |message: String| {
            let _guard = lock();
            let mut index = load();
            index.message = message;
            store(&index);
        };
        if !Path::new(READY_MARK).is_file() {
            set_now("");
            let script = crate::dj_listen::ai_script("karaoke-fetch", "", "");
            if let Err(why) = crate::storage::host("exec /bin/bash -s", &[], Some(&script)) {
                finish(why);
                PREPARING.store(false, Ordering::SeqCst);
                return;
            }
        }
        let mut made = 0;
        loop {
            let next = {
                let _guard = lock();
                let mut index = load();
                let next = index.queue.pop_front();
                store(&index);
                next
            };
            let Some(rel) = next else { break };
            let Some((size, time)) = song_file(&rel).as_deref().and_then(stamp) else { continue };
            set_now(&rel);
            let script = crate::dj_listen::ai_script("karaoke", &format!("0\t{rel}"), "");
            let ran = crate::storage::host("exec /bin/bash -s", &[], Some(&script));
            let file = file_name(&rel);
            let kept = ran.is_ok()
                && fs::create_dir_all(SONGS).is_ok()
                && fs::rename(Path::new(WORK).join("0.mp3"), Path::new(SONGS).join(&file)).is_ok();
            {
                let _guard = lock();
                let mut index = load();
                index.songs.insert(rel.clone(), Made { size, time, file: if kept { file } else { String::new() } });
                store(&index);
            }
            made += kept as usize;
            if let Err(why) = ran {
                eprintln!("keel: karaoke {rel}: {why}");
            }
        }
        set_now("");
        finish(format!("Prepared {made} song{}. They are ready to sing.", if made == 1 { "" } else { "s" }));
        PREPARING.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_lyrics_are_read() {
        let lrc = "[ar:Someone]\n[offset:+500]\n[00:12.00]First line\n[00:15.50][01:15.50]Chorus <00:16.00>with <00:16.40>words\nno time here\n[00:20:25]Third";
        let lines = parse_lrc(lrc);
        assert_eq!(lines[0], Line { ms: 11_500, text: "First line".into() });
        assert_eq!(lines[1].text, "Chorus with words");
        assert_eq!(lines[1].ms, 15_000);
        assert_eq!(lines[2].ms, 19_750);
        assert_eq!(lines.last().unwrap().ms, 75_000);
        assert!(parse_lrc("Just words\nno timing at all").is_empty());
        assert_eq!(lrc_time("01:02.5"), Some(62_500));
        assert_eq!(lrc_time("ti:Song"), None);
        assert_eq!(strip_word_marks("a <b> c"), "a <b> c");
    }

    #[test]
    fn only_paths_inside_music_are_touched() {
        assert!(safe("Artist/Album/01 Song.mp3"));
        assert!(!safe("../secret.mp3"));
        assert!(!safe("Artist/../../x.mp3"));
        assert!(!safe("/etc/passwd"));
        assert!(!safe("a\\b.mp3"));
        assert!(!safe(""));
    }

    #[test]
    fn a_song_without_timed_lyrics_is_greyed_out() {
        let index = Index::default();
        // No such file: no lyrics.
        assert_eq!(state_of("Nobody/Nothing.mp3", &index, "").0, "none");
        assert_eq!(file_name("A/b.mp3"), file_name("A/b.mp3"));
        assert_ne!(file_name("A/b.mp3"), file_name("A/c.mp3"));
        assert!(file_name("A/b.mp3").ends_with(".mp3"));
    }
}
