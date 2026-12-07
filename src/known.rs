//! Browsers on the house network that have already signed in.
//!
//! The day-long session lives in memory, so a restart used to make someone
//! walk to the Keel screen and press Allow again. This keeps a long-lived
//! cookie for that browser. The file stores a hash of the cookie, never the
//! cookie itself. The cookie is accepted only from this house network.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP: usize = 40;
const YEAR: u64 = 365 * 24 * 60 * 60;

#[derive(Serialize, Deserialize, Clone)]
struct Device {
    hash: String,
    who: String,
    at_ms: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct Book {
    #[serde(default)]
    devices: Vec<Device>,
}

fn file_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn known_path() -> PathBuf {
    PathBuf::from(std::env::var("KEEL_DATA").unwrap_or_else(|_| "data".into())).join("known.json")
}

fn load(path: &Path) -> Book {
    let Ok(bytes) = fs::read(path) else {
        return Book::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save(path: &Path, book: &Book) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "Keel could not remember this browser. Try again.".to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(book).map_err(|_| "Keel could not remember this browser. Try again.".to_string())?;
    fs::write(&tmp, &bytes).map_err(|_| "Keel could not remember this browser. Try again.".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|_| "Keel could not remember this browser. Try again.".to_string())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or(0)
}

fn fresh_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| "Keel could not remember this browser. Try again.".to_string())?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut token = String::with_capacity(64);
    for byte in bytes {
        token.push(HEX[(byte >> 4) as usize] as char);
        token.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(token)
}

fn valid_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn token_hash(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn same_hash(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

fn clip(who: &str) -> String {
    who.trim().chars().take(80).collect()
}

/// This house network: a private address on the same /24 as this computer.
/// When the house address is not known, any private address counts. Tailscale
/// (100.64/10), the screen (127.0.0.1), and the public internet do not.
pub fn on_this_network(client: IpAddr, house: Option<Ipv4Addr>) -> bool {
    let IpAddr::V4(ip) = client else {
        return false;
    };
    if !private_v4(ip) {
        return false;
    }
    match house.filter(|ip| private_v4(*ip)) {
        Some(house) => house.octets()[..3] == ip.octets()[..3],
        None => true,
    }
}

fn private_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 192 && b == 168) || (a == 172 && (16..=31).contains(&b))
}

fn remember_in(path: &Path, who: &str) -> Result<String, String> {
    let token = fresh_token()?;
    let mut book = load(path);
    book.devices.push(Device {
        hash: token_hash(&token),
        who: clip(who),
        at_ms: now_ms(),
    });
    book.devices.sort_by_key(|device| device.at_ms);
    if book.devices.len() > KEEP {
        let extra = book.devices.len() - KEEP;
        book.devices.drain(0..extra);
    }
    save(path, &book)?;
    Ok(token)
}

fn who_in(path: &Path, token: &str) -> Option<String> {
    if !valid_token(token) {
        return None;
    }
    let hash = token_hash(token);
    load(path)
        .devices
        .into_iter()
        .find(|device| same_hash(&device.hash, &hash))
        .map(|device| device.who)
}

fn forget_in(path: &Path, token: &str) {
    if !valid_token(token) {
        return;
    }
    let hash = token_hash(token);
    let mut book = load(path);
    let before = book.devices.len();
    book.devices.retain(|device| !same_hash(&device.hash, &hash));
    if book.devices.len() != before {
        let _ = save(path, &book);
    }
}

pub fn remember(who: &str) -> Result<String, String> {
    let _lock = file_lock();
    remember_in(&known_path(), who)
}

pub fn who(token: &str) -> Option<String> {
    let _lock = file_lock();
    who_in(&known_path(), token)
}

pub fn forget(token: &str) {
    let _lock = file_lock();
    forget_in(&known_path(), token);
}

pub fn house_cookie(token: &str) -> String {
    format!("keel_house={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={YEAR}")
}

pub fn clear_house_cookie() -> &'static str {
    "keel_house=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_book() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keel-known-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("known.json")
    }

    #[test]
    fn the_house_network_is_this_subnet_only() {
        let house = Some("192.168.0.20".parse().unwrap());
        assert!(on_this_network("192.168.0.50".parse().unwrap(), house));
        assert!(!on_this_network("192.168.1.50".parse().unwrap(), house));
        assert!(!on_this_network("10.1.1.1".parse().unwrap(), house));
        assert!(!on_this_network("100.113.90.33".parse().unwrap(), house));
        assert!(!on_this_network("8.8.8.8".parse().unwrap(), house));
        assert!(!on_this_network("127.0.0.1".parse().unwrap(), house));
        assert!(on_this_network("10.1.1.8".parse().unwrap(), None));
        assert!(!on_this_network("100.64.0.2".parse().unwrap(), None));
    }

    #[test]
    fn a_remembered_browser_is_stored_as_a_hash() {
        let path = temp_book();
        let token = remember_in(&path, "Robby").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&token));
        assert!(text.contains("Robby"));
        assert_eq!(who_in(&path, &token).as_deref(), Some("Robby"));
        assert!(who_in(&path, &"ab".repeat(32)).is_none());
        forget_in(&path, &token);
        assert!(who_in(&path, &token).is_none());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_oldest_browser_is_dropped_past_the_cap() {
        let path = temp_book();
        let mut first = String::new();
        for n in 0..KEEP + 1 {
            let token = remember_in(&path, &format!("browser {n}")).unwrap();
            if n == 0 {
                first = token;
            }
        }
        assert!(who_in(&path, &first).is_none());
        assert_eq!(load(&path).devices.len(), KEEP);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
