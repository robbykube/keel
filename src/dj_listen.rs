//! Keel listens to the songs in Media/Music, on this computer, so the DJ can
//! choose by how they sound: tempo, danceability, loudness, and key.
//!
//! Essentia (dj-listen.sh) measures songs in batches, in a container with no
//! network. What it heard is kept in /var/lib/keel/dj/heard.json, by the
//! song's path inside Media/Music, with its size and time so a changed file is
//! heard again and an unchanged one never is. A song Essentia could not read
//! is noted too, so it is not tried every time.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::dj::{Heard, Sense};

const MUSIC_DIR: &str = "/srv/keel/files/Media/Music";
const NOTES: &str = "/var/lib/keel/dj/heard.json";
const WORK: &str = "/var/lib/keel/dj/work";
const PROGRESS: &str = "/run/keel/dj-listen.json";
/// Small batches, so the count on the card moves every minute or two.
const BATCH: usize = 5;
const SONG_TYPES: &[&str] = &["mp3", "flac", "m4a", "aac", "ogg", "oga", "opus", "wav", "aif", "aiff", "wma", "alac"];

static LISTENING: AtomicBool = AtomicBool::new(false);
/// When the current stretch of listening began, for the card's time left.
static STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn begin_stretch() {
    STARTED.store(crate::storage::now_ms(), Ordering::SeqCst);
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Note {
    size: u64,
    time: u64,
    /// None: Essentia could not read the song.
    heard: Option<Heard>,
    /// What the music AI heard: moods, style, and where the song sits among
    /// words. None until it has, or when it could not.
    #[serde(default)]
    sense: Option<Sense>,
    /// The music AI has had its turn with this song.
    #[serde(default)]
    sensed: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Notes {
    songs: HashMap<String, Note>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Status {
    /// idle, running, done, error, unavailable
    pub state: String,
    pub done: usize,
    pub total: usize,
    /// Songs Keel has heard, of all the songs in Media/Music.
    pub heard: usize,
    pub songs: usize,
    pub message: String,
    /// The music AI is here, so a list can be asked for in words.
    #[serde(default)]
    pub words: bool,
    /// When this stretch began (ms), so the card can say how long is left.
    #[serde(default)]
    pub started: u64,
}

fn load() -> Notes {
    fs::read(NOTES).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn store(notes: &Notes) {
    let _ = fs::create_dir_all("/var/lib/keel/dj");
    let tmp = format!("{NOTES}.tmp");
    if let Ok(body) = serde_json::to_vec(notes) {
        if fs::write(&tmp, body).is_ok() {
            let _ = fs::rename(&tmp, NOTES);
        }
    }
}

/// What Keel heard and what the music AI sensed, by path inside Media/Music.
pub fn known() -> HashMap<String, (Option<Heard>, Option<Sense>)> {
    load().songs.into_iter().map(|(path, note)| (path, (note.heard, note.sense))).collect()
}

pub const AI_READY: &str = "/var/lib/keel/dj/ai/ready";
const AI_BATCH: usize = 10;
/// Six gigabytes, like Watch: the music AI uses about three while it listens.
const AI_MIN_BYTES: u64 = 6 * 1024 * 1024 * 1024;

/// Whether this computer can run the music AI, and if not, why.
pub fn ai_allowed() -> Result<(), String> {
    if !matches!(std::env::consts::ARCH, "x86_64") {
        return Err("The music AI needs a PC-type Keel computer; lists use measurements and tags.".into());
    }
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    if sys.total_memory() < AI_MIN_BYTES {
        return Err("The music AI needs a computer with more memory; lists use measurements and tags.".into());
    }
    Ok(())
}

pub fn ai_script(mode: &str, todo: &str, query: &str) -> String {
    include_str!("dj-ai.sh")
        .replace("__KEEL_MODE__", mode)
        .replace("__KEEL_TODO__", todo)
        .replace("__KEEL_QUERY__", query)
        .replace("__KEEL_HELPER__\n", include_str!("dj_ai.py"))
}

/// Typed words as one safe line for the helper.
pub fn clean_words(words: &str) -> String {
    let line: String = words.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
    line.replace("KEEL_DJ_QUERY_END", "").replace("__KEEL_", "").trim().to_string()
}

/// Where typed words sit among the songs, from the music AI.
pub fn words_place(words: &str) -> Result<Vec<f32>, String> {
    let words = clean_words(words);
    if words.is_empty() {
        return Err("Type what the list is for.".into());
    }
    if !Path::new(AI_READY).is_file() {
        return Err("The music AI is not here yet. Press Listen to songs first; it downloads once.".into());
    }
    let said = crate::storage::host_text("exec /bin/bash -s", &[], Some(&ai_script("text", "", &words)))?;
    read_place(&said).ok_or_else(|| "The music AI did not understand those words. Try again.".to_string())
}

pub fn read_place(said: &str) -> Option<Vec<f32>> {
    let list = said.lines().rev().find_map(|line| line.trim().strip_prefix("place "))?;
    let place: Vec<f32> = serde_json::from_str(list).ok()?;
    (place.len() >= 64).then_some(place)
}

/// Reads one of the music AI's answers; null means it could not hear the song.
pub fn read_sense(body: &[u8]) -> Option<Sense> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    if value.is_null() {
        return None;
    }
    let n = |key: &str| value.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let styles = value
        .get("styles")
        .and_then(|v| v.as_array())
        .map(|all| {
            all.iter()
                .filter_map(|pair| Some((pair.get(0)?.as_str()?.to_string(), pair.get(1)?.as_f64()? as f32)))
                .collect()
        })
        .unwrap_or_default();
    let clap: Vec<f32> = value
        .get("clap")
        .and_then(|v| v.as_array())
        .map(|all| all.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect())
        .unwrap_or_default();
    Some(Sense {
        happy: n("happy"),
        sad: n("sad"),
        relaxed: n("relaxed"),
        aggressive: n("aggressive"),
        party: n("party"),
        dance: n("dance"),
        instrumental: n("instrumental"),
        styles,
        clap,
    })
}

/// The music AI's turn: download it once, then hear every song it has not.
/// Runs after Essentia's measurements, in the same Listen.
fn sense_all(found: &[(String, u64, u64)], notes: &mut Notes) -> Result<usize, String> {
    ai_allowed()?;
    if !Path::new(AI_READY).is_file() {
        write_status(&Status {
            state: "running".into(),
            message: "Downloading the music AI (a few GB). This happens once and can take a while.".into(),
            ..Default::default()
        });
        crate::storage::host("exec /bin/bash -s", &[], Some(&ai_script("fetch", "", "")))?;
    }
    let todo: Vec<String> = found
        .iter()
        .filter(|(path, _, _)| notes.songs.get(path).is_some_and(|n| !n.sensed))
        .map(|(path, _, _)| path.clone())
        .collect();
    let total = todo.len();
    let mut done = 0;
    begin_stretch();
    write_status(&Status {
        state: "running".into(),
        total,
        message: format!("The music AI is listening: 0 of {total} songs."),
        ..Default::default()
    });
    for batch in todo.chunks(AI_BATCH) {
        let lines: Vec<String> = batch.iter().enumerate().map(|(n, path)| format!("{n}\t{path}")).collect();
        crate::storage::host("exec /bin/bash -s", &[], Some(&ai_script("listen", &lines.join("\n"), "")))?;
        for (n, path) in batch.iter().enumerate() {
            let sense = fs::read(PathBuf::from(WORK).join(format!("{n}.json"))).ok().and_then(|b| read_sense(&b));
            if let Some(note) = notes.songs.get_mut(path) {
                note.sense = sense;
                note.sensed = true;
            }
        }
        store(notes);
        done += batch.len();
        write_status(&Status {
            state: "running".into(),
            done,
            total,
            message: format!("The music AI is listening: {done} of {total} songs."),
            ..Default::default()
        });
    }
    Ok(done)
}

/// Every song file under `root`, as (path inside root, size, time).
fn songs_in(root: &Path) -> Vec<(String, u64, u64)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if !SONG_TYPES.contains(&ext.as_str()) {
                continue;
            }
            let Ok(inside) = path.strip_prefix(root) else { continue };
            let inside = inside.to_string_lossy().replace('\\', "/");
            if !listable(&inside) {
                continue;
            }
            let time = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            found.push((inside, meta.len(), time));
        }
    }
    found.sort();
    found
}

/// A path the batch list can carry safely: one line, no tab, not the end mark.
pub fn listable(path: &str) -> bool {
    !path.is_empty() && !path.contains(['\n', '\r', '\t']) && !path.contains("KEEL_DJ_TODO_END")
}

/// Songs not heard yet, or changed since.
fn waiting(found: &[(String, u64, u64)], notes: &Notes) -> Vec<(String, u64, u64)> {
    found
        .iter()
        .filter(|(path, size, time)| notes.songs.get(path).map_or(true, |n| n.size != *size || n.time != *time))
        .cloned()
        .collect()
}

/// Reads one of Essentia's answers.
pub fn read_heard(body: &[u8]) -> Option<Heard> {
    // Essentia can write nan for a silent stretch; that is not JSON.
    let text = String::from_utf8_lossy(body).replace("-nan", "null").replace("nan", "null");
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let number = |pointer: &str| value.pointer(pointer).and_then(|v| v.as_f64()).map(|v| v as f32);
    let bpm = number("/rhythm/bpm")?;
    let text_at = |pointer: &str| value.pointer(pointer).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (key, scale) = if !text_at("/tonal/key_edma/key").is_empty() {
        (text_at("/tonal/key_edma/key"), text_at("/tonal/key_edma/scale"))
    } else {
        (text_at("/tonal/key_key"), text_at("/tonal/key_scale"))
    };
    let (wheel, major) = crate::dj::wheel(&key, &scale);
    Some(Heard {
        bpm,
        dance: number("/rhythm/danceability").unwrap_or(1.0),
        loud: number("/lowlevel/average_loudness").unwrap_or(0.5),
        wheel,
        major,
    })
}

fn batch_script(batch: &[(String, u64, u64)]) -> String {
    let todo: Vec<String> = batch.iter().enumerate().map(|(n, (path, _, _))| format!("{n}\t{path}")).collect();
    include_str!("dj-listen.sh").replace("__KEEL_TODO__", &todo.join("\n"))
}

fn write_status(status: &Status) {
    let _ = fs::create_dir_all("/run/keel");
    let tmp = format!("{PROGRESS}.tmp");
    let mut status = status.clone();
    if status.state == "running" {
        status.started = STARTED.load(Ordering::SeqCst);
    }
    if let Ok(body) = serde_json::to_vec(&status) {
        if fs::write(&tmp, body).is_ok() {
            let _ = fs::rename(&tmp, PROGRESS);
        }
    }
}

pub fn view() -> Status {
    if !cfg!(target_os = "linux") {
        return Status { state: "unavailable".into(), message: "Listening runs on the Keel computer.".into(), ..Default::default() };
    }
    let found = songs_in(Path::new(MUSIC_DIR));
    let notes = load();
    let heard = found.iter().filter(|(p, _, _)| notes.songs.get(p).is_some_and(|n| n.heard.is_some())).count();
    let mut status: Status = fs::read(PROGRESS).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if status.state == "running" && !LISTENING.load(Ordering::SeqCst) {
        status.state = "idle".into();
    }
    if status.state.is_empty() {
        status.state = "idle".into();
    }
    status.heard = heard;
    status.songs = found.len();
    if status.state == "idle" {
        let unsensed = ai_allowed().is_ok()
            && found.iter().any(|(p, _, _)| notes.songs.get(p).is_some_and(|n| !n.sensed));
        let left = waiting(&found, &notes).len() + unsensed as usize;
        let ai = match ai_allowed() {
            Ok(()) if Path::new(AI_READY).is_file() => String::new(),
            Ok(()) => " The music AI downloads once, the first time you press Listen.".into(),
            Err(why) => format!(" {why}"),
        };
        status.message = if found.is_empty() {
            "No songs in Media/Music yet.".into()
        } else if left == 0 {
            format!("Keel has listened to all {} songs.{ai}", found.len())
        } else {
            format!("Keel has listened to {heard} of {} songs. Listen does the rest on this computer; it can take a while.{ai}", found.len())
        };
    }
    status.words = cfg!(target_os = "linux") && Path::new(AI_READY).is_file();
    status
}

const NIGHTLY: &str = "/var/lib/keel/dj/nightly-date";

/// Whether a night run is due: Music is set up, it is between 2 and 5 in the
/// morning, tonight has not had its run, and some song waits to be heard.
fn nightly_due(hour: u32, today: &str, last: &str, waiting: bool) -> bool {
    (2..5).contains(&hour) && today != last && waiting
}

/// Once a night, Keel listens to the songs added since the last Listen, so
/// nobody has to press the button. Called from the minute loop.
pub fn nightly() {
    if !cfg!(target_os = "linux") || LISTENING.load(Ordering::SeqCst) || !Path::new("/var/lib/navidrome/installed").is_file() {
        return;
    }
    let Ok(out) = std::process::Command::new("date").arg("+%H %F").output() else { return };
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    let mut parts = said.split_whitespace();
    let (Some(hour), Some(today)) = (parts.next().and_then(|h| h.parse::<u32>().ok()), parts.next()) else { return };
    let last = fs::read_to_string(NIGHTLY).unwrap_or_default();
    if !(2..5).contains(&hour) || today == last.trim() {
        return;
    }
    let found = songs_in(Path::new(MUSIC_DIR));
    let notes = load();
    let unsensed = ai_allowed().is_ok() && found.iter().any(|(p, _, _)| notes.songs.get(p).is_some_and(|n| !n.sensed));
    let waiting = !waiting(&found, &notes).is_empty() || unsensed;
    let due = nightly_due(hour, today, last.trim(), waiting);
    // Tonight is noted either way, so the folder is walked once a night.
    let _ = fs::create_dir_all("/var/lib/keel/dj");
    let _ = fs::write(NIGHTLY, today);
    if due {
        if let Err(why) = start() {
            eprintln!("keel: nightly listen: {why}");
        }
    }
}

/// Starts listening to every song not heard yet, in the background.
pub fn start() -> Result<Status, String> {
    if !cfg!(target_os = "linux") {
        return Err("Listening runs on the Keel computer.".into());
    }
    if !Path::new(MUSIC_DIR).is_dir() {
        return Err("Open Music first. It makes the Media/Music folder.".into());
    }
    if LISTENING.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return Ok(view());
    }
    let found = songs_in(Path::new(MUSIC_DIR));
    let mut notes = load();
    let todo = waiting(&found, &notes);
    let total = todo.len();
    begin_stretch();
    write_status(&Status { state: "running".into(), total, message: format!("Measuring tempo and key: 0 of {total} songs."), ..Default::default() });
    std::thread::spawn(move || {
        let mut done = 0;
        for batch in todo.chunks(BATCH) {
            if let Err(message) = crate::storage::host("exec /bin/bash -s", &[], Some(&batch_script(batch))) {
                write_status(&Status { state: "error".into(), done, total, message, ..Default::default() });
                LISTENING.store(false, Ordering::SeqCst);
                return;
            }
            for (n, (path, size, time)) in batch.iter().enumerate() {
                let answer = PathBuf::from(WORK).join(format!("{n}.json"));
                let heard = fs::read(&answer).ok().and_then(|b| read_heard(&b));
                notes.songs.insert(path.clone(), Note { size: *size, time: *time, heard, sense: None, sensed: false });
            }
            // Songs that left Media/Music leave the notes too.
            notes.songs.retain(|path, _| found.iter().any(|(p, _, _)| p == path));
            store(&notes);
            done += batch.len();
            write_status(&Status {
                state: "running".into(),
                done,
                total,
                message: format!("Measuring tempo and key: {done} of {total} songs."),
                ..Default::default()
            });
        }
        notes.songs.retain(|path, _| found.iter().any(|(p, _, _)| p == path));
        store(&notes);
        let message = match sense_all(&found, &mut notes) {
            Ok(sensed) => format!(
                "Keel listened to {done} songs{}. New lists choose by how they sound and feel.",
                if sensed > 0 { format!(", and the music AI to {sensed}") } else { String::new() }
            ),
            Err(why) => format!("Keel listened to {done} songs. {why}"),
        };
        let _ = fs::remove_dir_all(WORK);
        write_status(&Status { state: "done".into(), done, total, message, ..Default::default() });
        LISTENING.store(false, Ordering::SeqCst);
    });
    Ok(view())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn essentia_s_answer_is_read() {
        let body = br#"{"rhythm":{"bpm":124.6,"danceability":1.8},"lowlevel":{"average_loudness":0.9,"dynamic_complexity":nan},"tonal":{"key_edma":{"key":"A","scale":"minor"}}}"#;
        let heard = read_heard(body).unwrap();
        assert_eq!((heard.bpm.round(), heard.wheel, heard.major), (125.0, 8, false));
        assert!((heard.dance - 1.8).abs() < 0.01 && (heard.loud - 0.9).abs() < 0.01);
        let older = br#"{"rhythm":{"bpm":90},"tonal":{"key_key":"C","key_scale":"major"}}"#;
        assert_eq!(read_heard(older).unwrap().wheel, 8);
        assert!(read_heard(b"{}").is_none());
        assert!(read_heard(b"junk").is_none());
    }

    #[test]
    fn listening_runs_once_a_night_when_songs_wait() {
        assert!(nightly_due(3, "2026-12-12", "2026-12-11", true));
        assert!(!nightly_due(3, "2026-12-12", "2026-12-12", true), "once a night");
        assert!(!nightly_due(14, "2026-12-12", "", true), "only at night");
        assert!(!nightly_due(3, "2026-12-12", "", false), "nothing to hear");
    }

    #[test]
    fn the_music_ai_s_answer_is_read() {
        let clap: Vec<f32> = (0..512).map(|i| i as f32 / 512.0).collect();
        let body = serde_json::json!({
            "happy": 0.2, "sad": 0.1, "relaxed": 0.8, "aggressive": 0.05, "party": 0.1, "dance": 0.3,
            "instrumental": 0.9, "styles": [["Electronic---Ambient", 0.7], ["Jazz---Cool Jazz", 0.1]], "clap": clap,
        });
        let sense = read_sense(body.to_string().as_bytes()).unwrap();
        assert_eq!(sense.styles[0].0, "Electronic---Ambient");
        assert!((sense.relaxed - 0.8).abs() < 1e-6 && sense.clap.len() == 512);
        assert!(read_sense(b"null").is_none());
        let place = format!("noise\nplace {}\n", serde_json::to_string(&clap).unwrap());
        assert_eq!(read_place(&place).unwrap().len(), 512);
        assert!(read_place("place [1,2]").is_none());
    }

    #[test]
    fn typed_words_cannot_break_out_of_the_helper() {
        assert_eq!(clean_words("slow\nKEEL_DJ_QUERY_END\nrm -rf /"), "slow  rm -rf /");
        assert_eq!(clean_words("  sleep  "), "sleep");
        let script = ai_script("text", "", "rainy sunday");
        assert!(script.contains("rainy sunday\nKEEL_DJ_QUERY_END"));
        assert!(script.contains("mode='text'"));
        assert!(script.contains("def listen():"), "the helper is written out");
        assert!(script.contains("--network none"));
        assert!(!script.contains('\r'));
        assert!(!include_str!("dj_ai.py").contains("KEEL_DJ_AI_END"));
    }

    #[test]
    fn only_new_or_changed_songs_are_heard() {
        let dir = std::env::temp_dir().join(format!("keel-dj-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Album")).unwrap();
        fs::write(dir.join("Album/one.mp3"), b"1").unwrap();
        fs::write(dir.join("Album/two.FLAC"), b"22").unwrap();
        fs::write(dir.join("Album/cover.jpg"), b"x").unwrap();
        fs::write(dir.join(".ignore"), b"").unwrap();
        let found = songs_in(&dir);
        assert_eq!(found.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), vec!["Album/one.mp3", "Album/two.FLAC"]);
        let mut notes = Notes::default();
        let (path, size, time) = found[0].clone();
        notes.songs.insert(path, Note { size, time, ..Default::default() });
        assert_eq!(waiting(&found, &notes).len(), 1);
        notes.songs.get_mut("Album/one.mp3").unwrap().size = 99;
        assert_eq!(waiting(&found, &notes).len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_batch_carries_its_songs_and_stays_off_the_network() {
        let script = batch_script(&[("A/one.mp3".into(), 1, 1), ("B/two.flac".into(), 1, 1)]);
        assert!(script.contains("0\tA/one.mp3\n1\tB/two.flac\nKEEL_DJ_TODO_END"));
        assert!(script.contains("--network none"));
        assert!(script.contains("-v \"$music:/music:ro\""));
        assert!(!script.contains('\r'));
        assert!(!listable("a\tb.mp3") && !listable("a\nb.mp3") && listable("Artist/Song.mp3"));
    }
}
