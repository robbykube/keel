//! Music is the songs in Media/Music (Navidrome). Its player keeps going from
//! one song to the next on a phone with the screen off, which Watch's does not.
//! The address is music.<the name you own>.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

const PROGRESS_PATH: &str = "/run/keel/music.json";
const INSTALLED: &str = "/var/lib/navidrome/installed";

static OPENING: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
pub struct Status {
    pub ready: bool,
    pub address: String,
    pub message: String,
    pub state: String,
    pub percent: u8,
    pub allowed: bool,
}

#[derive(serde::Deserialize)]
struct Saved {
    state: String,
    percent: u8,
    message: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    ready: bool,
}

pub fn view() -> Status {
    if !cfg!(target_os = "linux") {
        return Status {
            ready: false,
            address: String::new(),
            message: "Music installs on the Keel computer.".into(),
            state: "unavailable".into(),
            percent: 0,
            allowed: true,
        };
    }
    if let Some(saved) = read_progress() {
        if saved.state == "running" && !OPENING.load(Ordering::SeqCst) {
            return idle();
        }
        if saved.state == "running" || saved.state == "error" || saved.ready {
            return Status {
                ready: saved.ready,
                address: saved.address,
                message: saved.message,
                state: saved.state,
                percent: saved.percent,
                allowed: true,
            };
        }
    }
    idle()
}

pub fn start() -> Result<Status, String> {
    if !cfg!(target_os = "linux") {
        return Err("Music installs on the Keel computer.".into());
    }
    crate::names::prepared()?;
    let owned = crate::owned::load().ok_or("Type the name you own, then press Open.")?;
    let address = crate::owned::app_address(&owned, "music")?;
    if OPENING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(view());
    }
    write_progress("running", 8, "Opening Music.", "", false);
    std::thread::spawn(move || {
        write_progress("running", 36, "Downloading Music. Songs stay in Media/Music.", "", false);
        if let Err(message) = crate::storage::host("exec /bin/bash -s", &[], Some(include_str!("music-setup.sh"))) {
            write_progress("error", 0, &message, "", false);
            OPENING.store(false, Ordering::SeqCst);
            return;
        }
        write_progress("running", 92, "Writing the name.", "", false);
        match crate::names::publish("music", "keel-music", 4533) {
            Ok(_) => write_progress("done", 100, "Press Open. Songs in Media/Music show up there.", &address, true),
            Err(message) => write_progress("error", 0, &message, "", false),
        }
        OPENING.store(false, Ordering::SeqCst);
    });
    Ok(view())
}

fn idle() -> Status {
    let installed = Path::new(INSTALLED).is_file();
    Status {
        ready: false,
        address: String::new(),
        message: if installed {
            "Music is on this computer. Press Open to start it.".into()
        } else {
            "Songs in Media/Music. Press Open. The first time downloads the program.".into()
        },
        state: "idle".into(),
        percent: 0,
        allowed: true,
    }
}

fn read_progress() -> Option<Saved> {
    let bytes = fs::read(PROGRESS_PATH).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_progress(state: &str, percent: u8, message: &str, address: &str, ready: bool) {
    let body = format!(
        "{{\"state\":\"{state}\",\"percent\":{percent},\"message\":{},\"address\":{},\"ready\":{ready}}}",
        serde_json::to_string(message).unwrap_or_else(|_| "\"\"".into()),
        serde_json::to_string(address).unwrap_or_else(|_| "\"\"".into()),
    );
    let _ = fs::create_dir_all("/run/keel");
    let tmp = format!("{PROGRESS_PATH}.tmp");
    if fs::write(&tmp, body).is_ok() {
        let _ = fs::rename(&tmp, PROGRESS_PATH);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn music_reads_media_music_and_stays_on_this_computer() {
        let script = include_str!("music-setup.sh");
        assert!(!script.contains('\r'));
        assert!(script.contains("docker.io/deluan/navidrome:latest"));
        assert!(script.contains("music=/srv/keel/files/Media/Music"));
        assert!(script.contains("install -d -m 0755 \"$cfg\" \"$music\" /run/keel"));
        assert!(script.contains("Music stays locked"));
        assert!(!script.contains("0777"));
        assert!(script.contains("-v \"$music:/music:ro\""));
        assert!(script.contains("-p 127.0.0.1:4533:4533"));
        // Watch skips the songs, so they show up in one place only.
        assert!(script.contains("$music/.ignore"));
        assert!(script.contains("/auth/createAdmin"));
        assert!(script.contains("chmod 0600 \"$signin\""));
        assert!(!script.contains("0.0.0.0"));
        assert!(!script.contains("9478"));
    }
}
