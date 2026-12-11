//! Looking after the songs in Media/Music: remove one (to a trash folder, not
//! gone), and bring songs kept elsewhere in Media into Music in one go.
//!
//! Removed songs go to Media/Music/.trash with the same folders, lyrics with
//! them. Music, Listen and Watch all skip that folder. Delete it in Files to
//! empty it.

use std::fs;
use std::path::{Path, PathBuf};

const MEDIA: &str = "/srv/keel/files/Media";
const MUSIC: &str = "/srv/keel/files/Media/Music";
const TRASH: &str = ".trash";
const SONG_TYPES: &[&str] = &["mp3", "flac", "m4a", "aac", "ogg", "oga", "opus", "wav", "aif", "aiff", "wma", "alac"];
/// Media folders that are not songs, whatever is in them.
const NOT_SONGS: &[&str] = &["Music", "Photos", "Recordings"];
const BESIDE: &[&str] = &["lrc", "LRC", "txt"];

/// A path inside a folder that stays inside it.
pub fn safe(rel: &str) -> bool {
    crate::dj_listen::listable(rel)
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && rel.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Moves a song and its lyrics beside it from one folder to another,
/// keeping the folders between. Never replaces a file already there.
fn carry(from_root: &Path, to_root: &Path, rel: &str) -> Result<(), String> {
    let from = from_root.join(rel);
    let to = to_root.join(rel);
    if !from.is_file() {
        return Err("That song is not there any more.".into());
    }
    if to.exists() {
        return Err("A song with that name is already there.".into());
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|_| "Keel could not make the folder.".to_string())?;
    }
    fs::rename(&from, &to).map_err(|_| "Keel could not move the song.".to_string())?;
    for ext in BESIDE {
        let lyric = from.with_extension(ext);
        let target = to.with_extension(ext);
        if lyric.is_file() && !target.exists() {
            let _ = fs::rename(lyric, target);
        }
    }
    Ok(())
}

/// Moves a song out of Music, into Media/Music/.trash.
pub fn remove_in(music: &Path, rel: &str) -> Result<String, String> {
    if !safe(rel) || rel.split('/').next() == Some(TRASH) {
        return Err("Keel cannot remove that.".into());
    }
    carry(music, &music.join(TRASH), rel)?;
    // Music skips hidden folders; this tells it plainly as well.
    let _ = fs::write(music.join(TRASH).join(".ndignore"), "");
    let name = Path::new(rel).file_stem().and_then(|s| s.to_str()).unwrap_or(rel);
    Ok(format!("{name} is in the trash folder (Media/Music/.trash). Music drops it in a moment. Delete that folder in Files to empty it."))
}

pub fn remove(rel: &str) -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err("Music runs on the Keel computer.".into());
    }
    remove_in(Path::new(MUSIC), rel)
}

/// Songs kept in Media outside Music, as paths inside Media.
pub fn strays_in(media: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = vec![media.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if dir == media && NOT_SONGS.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if !SONG_TYPES.contains(&ext.as_str()) {
                continue;
            }
            if let Ok(inside) = path.strip_prefix(media) {
                let rel = inside.to_string_lossy().replace('\\', "/");
                if safe(&rel) {
                    found.push(rel);
                }
            }
        }
    }
    found.sort();
    found
}

pub fn strays() -> Vec<String> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    strays_in(Path::new(MEDIA))
}

/// Moves every stray song into Music with the same folders. Returns how many
/// moved and how many were left because a song of that name was there.
pub fn gather_in(media: &Path, music: &Path) -> (usize, usize) {
    let mut moved = 0;
    let mut left = 0;
    for rel in strays_in(media) {
        match carry(media, music, &rel) {
            Ok(()) => moved += 1,
            Err(_) => left += 1,
        }
    }
    (moved, left)
}

pub fn gather() -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err("Music runs on the Keel computer.".into());
    }
    if !Path::new(MUSIC).is_dir() {
        return Err("Open Music first. It makes the Media/Music folder.".into());
    }
    let (moved, left) = gather_in(Path::new(MEDIA), Path::new(MUSIC));
    Ok(match (moved, left) {
        (0, 0) => "There are no songs elsewhere in Media.".into(),
        (m, 0) => format!("Moved {m} song{} into Music, keeping their folders.", if m == 1 { "" } else { "s" }),
        (m, l) => format!("Moved {m} song{} into Music. {l} stayed where they were because Music already has a song with that name.", if m == 1 { "" } else { "s" }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keel-lib-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_removed_song_goes_to_the_trash_with_its_lyrics() {
        let music = temp("rm");
        fs::create_dir_all(music.join("A")).unwrap();
        fs::write(music.join("A/song.mp3"), b"x").unwrap();
        fs::write(music.join("A/song.lrc"), b"[00:01.00]hi").unwrap();
        assert!(remove_in(&music, "A/song.mp3").is_ok());
        assert!(!music.join("A/song.mp3").exists());
        assert!(music.join(".trash/A/song.mp3").is_file() && music.join(".trash/A/song.lrc").is_file());
        assert!(remove_in(&music, "A/song.mp3").is_err(), "gone already");
        assert!(remove_in(&music, "../x.mp3").is_err());
        assert!(remove_in(&music, ".trash/A/song.mp3").is_err());
        let _ = fs::remove_dir_all(&music);
    }

    #[test]
    fn songs_elsewhere_in_media_come_into_music() {
        let media = temp("gather");
        let music = media.join("Music");
        for (path, body) in [
            ("Albums/X/one.mp3", "1"),
            ("Albums/X/one.lrc", "l"),
            ("loose.flac", "2"),
            ("Photos/clip.mp3", "p"),
            ("Recordings/call.ogg", "r"),
            ("Films/film.mkv", "f"),
            ("Music/taken.mp3", "m"),
            ("taken.mp3", "dup"),
        ] {
            let file = media.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, body).unwrap();
        }
        assert_eq!(strays_in(&media), vec!["Albums/X/one.mp3", "loose.flac", "taken.mp3"]);
        assert_eq!(gather_in(&media, &music), (2, 1));
        assert!(music.join("Albums/X/one.mp3").is_file() && music.join("Albums/X/one.lrc").is_file());
        assert_eq!(fs::read_to_string(music.join("taken.mp3")).unwrap(), "m", "never replaced");
        assert!(media.join("Photos/clip.mp3").is_file());
        let _ = fs::remove_dir_all(&media);
    }
}
