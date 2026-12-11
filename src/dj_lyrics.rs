//! What songs sing about, read from the lyrics beside them (Song.lrc or
//! Song.txt, the files LRCGET saves). Nothing leaves the computer: Keel only
//! counts words from short lists.
//!
//! The DJ uses it two ways: a Romance list leans to love songs and a Party
//! list to party songs (typed words like "heartbreak" lean that way too), and
//! "No explicit lyrics" leaves out songs that swear.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

const MUSIC_DIR: &str = "/srv/keel/files/Media/Music";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Themes {
    pub love: f32,
    pub heartbreak: f32,
    pub party: f32,
    pub explicit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Theme {
    Love,
    Heartbreak,
    Party,
}

const LOVE: &[&str] = &["love", "lover", "loving", "baby", "kiss", "kisses", "darling", "honey", "forever", "together", "heart", "touch", "hold", "amor", "amour"];
const HEARTBREAK: &[&str] = &["goodbye", "tears", "cry", "crying", "cried", "broken", "alone", "lonely", "gone", "leave", "leaving", "left", "hurt", "pain", "miss", "lost", "sorry", "over"];
const PARTY: &[&str] = &["dance", "dancing", "party", "tonight", "club", "floor", "drink", "drinks", "shots", "celebrate", "jump", "hands", "move", "fiesta", "weekend", "dj"];
/// Words that make a song explicit. Matched at the start of a word, so
/// "fucking" counts too.
const EXPLICIT: &[&str] = &["fuck", "motherfuck", "shit", "bitch", "cunt", "pussy", "dick", "nigga", "whore"];

impl Themes {
    pub fn of(&self, theme: Theme) -> f32 {
        match theme {
            Theme::Love => self.love,
            Theme::Heartbreak => self.heartbreak,
            Theme::Party => self.party,
        }
    }
}

/// The words of a lyrics file: .lrc time tags dropped, lower case.
fn words_of(text: &str) -> Vec<String> {
    let mut clean = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' | '<' => depth += 1,
            ']' | '>' if depth > 0 => depth -= 1,
            _ if depth == 0 => clean.push(c),
            _ => {}
        }
    }
    clean
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

/// How much a song's words lean to each theme, 0 to 1.
pub fn read(text: &str) -> Option<Themes> {
    let words = words_of(text);
    if words.len() < 20 {
        return None;
    }
    let count = |list: &[&str]| words.iter().filter(|w| list.contains(&w.as_str())).count() as f32;
    // About one theme word in twenty-five words is a song about it.
    let lean = |hits: f32| (hits * 25.0 / words.len() as f32).min(1.0);
    Some(Themes {
        love: lean(count(LOVE)),
        heartbreak: lean(count(HEARTBREAK)),
        party: lean(count(PARTY)),
        explicit: words.iter().any(|w| EXPLICIT.iter().any(|bad| w.starts_with(bad))),
    })
}

/// The lyrics beside a song in Media/Music, as text.
fn lyrics_text(music: &Path, rel: &str) -> Option<String> {
    if rel.is_empty() || rel.split('/').any(|p| p == "..") {
        return None;
    }
    let song = music.join(rel);
    ["lrc", "LRC", "txt", "TXT"]
        .iter()
        .map(|ext| song.with_extension(ext))
        .find(|p| p.is_file())
        .and_then(|p| fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The themes of every song that has lyrics, by its path in Media/Music.
pub fn all(paths: &[String]) -> HashMap<String, Themes> {
    if !cfg!(target_os = "linux") {
        return HashMap::new();
    }
    paths
        .iter()
        .filter_map(|rel| Some((rel.clone(), read(&lyrics_text(Path::new(MUSIC_DIR), rel)?)?)))
        .collect()
}

/// Themes typed words ask for ("songs about heartbreak", "love songs").
pub fn asked(words: &str) -> Vec<Theme> {
    let words = words.to_lowercase();
    let mut themes = Vec::new();
    if ["heartbreak", "breakup", "break up", "sad", "lonely", "goodbye", "crying"].iter().any(|w| words.contains(w)) {
        themes.push(Theme::Heartbreak);
    } else if ["love", "romant", "sex", "intimate", "wedding"].iter().any(|w| words.contains(w)) {
        themes.push(Theme::Love);
    }
    if ["party", "dance", "club", "celebrat"].iter().any(|w| words.contains(w)) {
        themes.push(Theme::Party);
    }
    themes
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOVE_SONG: &str = "[00:01.00]Baby I love you, hold me close tonight\n[00:05.00]Your kiss, my heart, together we are\n[00:09.00]Forever darling, I love you so\n[00:12.00]Nothing in the world could ever change the way I feel about you, my love";
    const SWEARING: &str = "[00:01.00]I don't give a fuckin damn about the rules we made last summer in the city\n[00:04.00]Walking down the street with all my friends and none of them are saying anything at all";

    #[test]
    fn a_love_song_reads_as_love() {
        let themes = read(LOVE_SONG).unwrap();
        assert!(themes.love > 0.8, "{themes:?}");
        assert!(themes.heartbreak < 0.2);
        assert!(!themes.explicit);
        assert!(read("[00:01.00]too short").is_none());
    }

    #[test]
    fn swearing_is_explicit_and_time_tags_are_not_words() {
        assert!(read(SWEARING).unwrap().explicit);
        assert_eq!(words_of("[00:01.00]Hello <00:01.50>World"), vec!["hello", "world"]);
        assert!(!words_of("[ar:Dickens]x").contains(&"dickens".to_string()));
    }

    #[test]
    fn typed_words_ask_for_themes() {
        assert_eq!(asked("songs about heartbreak"), vec![Theme::Heartbreak]);
        assert_eq!(asked("love songs to dance to"), vec![Theme::Love, Theme::Party]);
        assert!(asked("rainy afternoon").is_empty());
    }
}
