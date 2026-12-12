//! Disks in this computer: which job each one has, getting an empty disk
//! ready for that job, and who may open the folders.
//!
//! Keel's own service is sandboxed (`ProtectSystem=full`), so it cannot write
//! `/etc/fstab`, and a disk it mounted would only exist inside its own mount
//! namespace, out of Samba's sight. Work that changes the host runs through
//! `systemd-run` as a one-off unit outside that sandbox.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::model::{Disk, Issue, Share};
use crate::store::Store;

pub const MOUNT_ROOT: &str = "/srv/keel";

pub struct Role {
    pub id: &'static str,
    pub title: &'static str,
    pub what: &'static str,
    /// Folders made on this disk and opened as shared folders.
    pub folders: &'static [&'static str],
}

pub const ROLES: &[Role] = &[
    Role {
        id: "files",
        title: "Files",
        what: "Documents, Work and Media.",
        folders: &["Documents", "Work", "Media"],
    },
    Role {
        id: "copy",
        title: "Nightly copy",
        what: "A copy of Files, made once a day. Older versions are kept for 30 days and open as the Copies folder.",
        folders: &[],
    },
    Role {
        id: "extra",
        title: "Third copy",
        what: "Another copy of Documents and Work only, the most important folders.",
        folders: &[],
    },
    Role {
        id: "software",
        title: "Software and Inbox",
        what: "Installers, games, and unsorted files. Not copied; all of it can be downloaded again.",
        folders: &["Software", "Inbox"],
    },
];

/// The read-only folder that shows the nightly copy, so a person can take
/// yesterday's version back without asking anyone.
const COPIES_SHARE: &str = "Copies";

pub fn role(id: &str) -> Option<&'static Role> {
    ROLES.iter().find(|role| role.id == id)
}

pub fn mount_point(role: &str) -> PathBuf {
    Path::new(MOUNT_ROOT).join(role)
}

/// Where this job's folders are. A disk Keel opened by looking at it keeps
/// its own place; a job that was prepared still uses `/srv/keel/<job>`.
pub fn role_root(id: &str) -> PathBuf {
    let custom = state()
        .roles
        .get(id)
        .map(|record| record.root.clone())
        .unwrap_or_default();
    if custom.is_empty() {
        mount_point(id)
    } else {
        PathBuf::from(custom)
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct RoleRecord {
    pub model: String,
    pub size: u64,
    pub prepared_ms: u64,
    /// Where the folders are. Empty means `/srv/keel/<job>`.
    /// Everyday folders may share one disk, so two jobs can use the same root.
    #[serde(default)]
    pub root: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct CopyStatus {
    pub last_run_ms: u64,
    pub last_ok_ms: u64,
    pub ok: bool,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct State {
    owner: Option<String>,
    roles: BTreeMap<String, RoleRecord>,
    copies: CopyStatus,
    #[serde(default)]
    computer_copy: CopyStatus,
}

fn state() -> std::sync::MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(load()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn state_path() -> PathBuf {
    let dir = std::env::var("KEEL_DATA").unwrap_or_else(|_| "data".into());
    PathBuf::from(dir).join("storage.json")
}

fn load() -> State {
    std::fs::read(state_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(state: &State) {
    let path = state_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(body) = serde_json::to_vec_pretty(state) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn owner() -> Option<String> {
    state().owner.clone()
}

pub fn copy_status() -> CopyStatus {
    state().copies.clone()
}

pub fn set_copy_status(status: CopyStatus) {
    let mut state = state();
    state.copies = status;
    save(&state);
}

pub fn computer_copy_status() -> CopyStatus {
    state().computer_copy.clone()
}

pub fn set_computer_copy_status(status: CopyStatus) {
    let mut state = state();
    state.computer_copy = status;
    save(&state);
}

pub fn prepared_roles() -> Vec<String> {
    state().roles.keys().cloned().collect()
}

/// Whether the disk for `role` is mounted where Keel expects it. Read from
/// Keel's own mount table: host mounts propagate into the service.
pub fn mounted(role: &str) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let target = role_root(role);
    let target = target.to_string_lossy();
    std::fs::read_to_string("/proc/self/mounts")
        .map(|mounts| {
            mounts
                .lines()
                .any(|line| line.split_whitespace().nth(1) == Some(target.as_ref()))
        })
        .unwrap_or(false)
}

/// The role a share's folder lives on, if it lives on one of Keel's disks.
pub fn share_role(path: &str) -> Option<String> {
    let path = Path::new(path);
    ROLES.iter().find_map(|role| {
        let root = role_root(role.id);
        (path == root || path.starts_with(&root)).then(|| role.id.to_string())
    })
}

/// A shared folder is shown only while its disk is actually open.
pub fn path_ready(path: &str) -> bool {
    if let Some(role) = share_role(path) {
        return mounted(&role);
    }
    if let Some(root) = open_mount_root(path) {
        return mount_listed(&root);
    }
    true
}

#[derive(Serialize)]
pub struct DiskView {
    #[serde(flatten)]
    pub disk: Disk,
    /// What is on this disk, in words.
    pub holds: String,
    pub role: Option<String>,
    /// Top folders, when the disk is open.
    pub folders: Vec<String>,
    /// Jobs this disk can take without erasing it: `files`, `software`, `everyday`.
    pub offers: Vec<String>,
    pub can_use: bool,
}

#[derive(Serialize)]
pub struct RoleView {
    pub id: &'static str,
    pub title: &'static str,
    pub what: &'static str,
    pub disk: Option<String>,
    pub ready: bool,
}

#[derive(Serialize)]
pub struct StorageView {
    pub disks: Vec<DiskView>,
    pub roles: Vec<RoleView>,
    pub owner: Option<String>,
    pub copies: CopyStatus,
    pub copy_running: bool,
    pub can_copy: bool,
    pub computer_copy: CopyStatus,
    pub can_copy_computer: bool,
}

pub fn view(mut disks: Vec<Disk>) -> StorageView {
    crate::diskhealth::annotate(&mut disks);
    let taken: Vec<String> = prepared_roles();
    let mut disks: Vec<DiskView> = disks
        .into_iter()
        .filter(|disk| disk.kind == "disk")
        .map(describe)
        .collect();
    for disk in &mut disks {
        if !disk.disk.mount.is_empty() {
            disk.folders = folder_names(&disk.disk.mount);
        }
        disk.offers = offers_for(&disk.disk, &disk.folders, &taken);
        let jobs: Vec<&str> = ROLES
            .iter()
            .filter(|role| {
                taken.iter().any(|id| id == role.id)
                    && !disk.disk.mount.is_empty()
                    && Path::new(&disk.disk.mount) == role_root(role.id)
            })
            .map(|role| role.title)
            .collect();
        if !jobs.is_empty() {
            disk.holds = jobs.join(". ");
            disk.can_use = false;
        } else if disk.role.is_none() && !disk.folders.is_empty() {
            disk.holds = folder_summary(&disk.folders);
        }
    }
    let roles = ROLES
        .iter()
        .map(|role| RoleView {
            id: role.id,
            title: role.title,
            what: role.what,
            disk: disks
                .iter()
                .find(|disk| {
                    disk.role.as_deref() == Some(role.id)
                        || (taken.iter().any(|id| id == role.id)
                            && !disk.disk.mount.is_empty()
                            && Path::new(&disk.disk.mount) == role_root(role.id))
                })
                .map(|disk| disk_words(&disk.disk)),
            ready: mounted(role.id),
        })
        .collect();
    StorageView {
        disks,
        roles,
        owner: owner(),
        copies: copy_status(),
        copy_running: crate::copies::running(),
        can_copy: crate::copies::can_run(),
        computer_copy: crate::copies::computer_status(),
        can_copy_computer: crate::copies::can_copy_computer(),
    }
}

fn disk_words(disk: &Disk) -> String {
    let model = if disk.model.is_empty() { "Disk" } else { disk.model.as_str() };
    format!("{model} ({})", disk.name)
}

fn describe(disk: Disk) -> DiskView {
    let role = disk
        .label
        .strip_prefix("keel-")
        .filter(|id| role(id).is_some())
        .map(str::to_string);
    let holds = if disk.system {
        "Keel itself".to_string()
    } else if let Some(id) = role.as_deref() {
        let title = self::role(id).map(|r| r.title).unwrap_or(id);
        if disk.mount.is_empty() {
            format!("{title}. The files are already on this disk.")
        } else {
            title.to_string()
        }
    } else if !disk.mount.is_empty() {
        "In use by this computer".to_string()
    } else if disk.empty {
        "Empty".to_string()
    } else {
        "Old data. Using it erases that.".to_string()
    };
    let can_use = !disk.system && role.is_none() && !disk.path.is_empty();
    DiskView {
        disk,
        holds,
        role,
        folders: Vec::new(),
        offers: Vec::new(),
        can_use,
    }
}

#[derive(Deserialize)]
pub struct PrepareRequest {
    pub path: String,
    pub role: String,
    pub confirm: String,
}

pub fn prepare(request: &PrepareRequest, disks: &[Disk]) -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err("Disks are set up on the Keel computer, not on this Windows copy.".into());
    }
    let job = role(&request.role).ok_or_else(|| "Choose what this disk is for.".to_string())?;
    let view = view(disks.to_vec());
    let target = view
        .disks
        .iter()
        .find(|d| d.disk.path == request.path)
        .ok_or_else(|| "That disk is no longer connected. Reload the page.".to_string())?;
    if !target.can_use {
        return Err(format!("{} cannot be used: {}.", target.disk.name, target.holds));
    }
    if request.confirm.trim() != target.disk.name {
        return Err(format!(
            "Type {} exactly to erase that disk.",
            target.disk.name
        ));
    }
    if let Some(other) = view.disks.iter().find(|d| d.role.as_deref() == Some(job.id)) {
        return Err(format!(
            "{} already holds {}. Each job uses one disk.",
            disk_words(&other.disk),
            job.title
        ));
    }
    host(
        PREPARE_SCRIPT,
        &[&target.disk.path, job.id],
        None,
    )?;
    {
        let mut state = state();
        state.roles.insert(
            job.id.to_string(),
            RoleRecord {
                model: target.disk.model.clone(),
                size: target.disk.size,
                prepared_ms: now_ms(),
                root: String::new(),
            },
        );
        save(&state);
    }
    if let Some(name) = owner() {
        let dir = mount_point(job.id).to_string_lossy().to_string();
        let _ = host(CHOWN_SCRIPT, &[&name, &dir], None);
    }
    Ok(format!("{} is ready for {}.", disk_words(&target.disk), job.title))
}

/// Open disks that already have a Keel job, without erasing them.
/// A disk labeled `keel-files` and the other job labels came from the
/// previous computer. This one only mounts that filesystem.
pub fn adopt_connected() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let disks = crate::inventory::lsblk_disks();
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for disk in &disks {
        if let Some(id) = known_role_label(&disk.label) {
            *count.entry(id).or_insert(0) += 1;
        }
    }
    for disk in &disks {
        if disk.system || disk.path.is_empty() {
            continue;
        }
        let Some(id) = known_role_label(&disk.label) else {
            continue;
        };
        if count.get(id).copied().unwrap_or(0) != 1 {
            continue;
        }
        if mounted(id) {
            remember_role(id, disk);
            continue;
        }
        if host(ADOPT_SCRIPT, &[&disk.path, id], None).is_ok() {
            remember_role(id, disk);
        }
    }
    open_unlabeled(&disks);
    recognize_unique();
}

fn known_role_label(label: &str) -> Option<&str> {
    let id = label.strip_prefix("keel-")?;
    role(id).map(|role| role.id)
}

fn remember_role(id: &str, disk: &Disk) {
    let mut state = state();
    if state.roles.contains_key(id) {
        return;
    }
    state.roles.insert(
        id.to_string(),
        RoleRecord {
            model: disk.model.clone(),
            size: disk.size,
            prepared_ms: now_ms(),
            root: String::new(),
        },
    );
    save(&state);
}

const ADOPT_SCRIPT: &str = r#"set -uo pipefail
dev="$1"; role="$2"; mp="/srv/keel/$role"
fail() { echo "$1" >&2; exit 1; }
case "$role" in
  files|copy|extra|software) ;;
  *) fail "That is not a Keel disk job." ;;
esac
[ -b "$dev" ] || fail "That disk is no longer connected."
mountpoint -q "$mp" && exit 0
part=""
while read -r name label fstype; do
  if [ "$label" = "keel-$role" ] && [ "$fstype" = "ext4" ]; then
    part="$name"
    break
  fi
done < <(lsblk -lnpo NAME,LABEL,FSTYPE "$dev")
[ -n "$part" ] && [ -b "$part" ] || fail "That disk does not have the old Keel files."
uuid=$(blkid -s UUID -o value "$part")
[ -n "$uuid" ] || fail "Keel could not read that disk."
mkdir -p "$mp"
if [ -n "$(ls -A "$mp" 2>/dev/null)" ]; then
  fail "The folder for that disk is not empty. Keel did not open it."
fi
tmp=$(mktemp)
grep -v "[[:space:]]$mp[[:space:]]" /etc/fstab > "$tmp" || true
printf 'UUID=%s %s ext4 defaults,nofail,x-systemd.device-timeout=10s 0 2\n' "$uuid" "$mp" >> "$tmp"
cat "$tmp" > /etc/fstab
rm -f "$tmp"
systemctl daemon-reload >/dev/null 2>&1 || true
mount "$mp" >/dev/null 2>&1 || fail "Keel could not open the files already on that disk."
exit 0
"#;

/// Open an ext4 disk that has no Keel name yet. The files stay where they are.
const OPEN_SCRIPT: &str = r#"set -uo pipefail
dev="$1"
fail() { echo "$1" >&2; exit 1; }
[ -b "$dev" ] || fail "That disk is no longer connected."
part=""
while read -r name label fstype; do
  case "$label" in
    keel-*) continue ;;
  esac
  if [ "$fstype" = "ext4" ]; then
    part="$name"
    break
  fi
done < <(lsblk -lnpo NAME,LABEL,FSTYPE "$dev")
[ -n "$part" ] && [ -b "$part" ] || exit 0
uuid=$(blkid -s UUID -o value "$part")
case "$uuid" in
  ""|*[!0-9a-fA-F-]*) fail "Keel could not read that disk." ;;
esac
mp="/srv/keel/open/$uuid"
mountpoint -q "$mp" && { printf '%s\n' "$uuid"; exit 0; }
mkdir -p "$mp"
if [ -n "$(ls -A "$mp" 2>/dev/null)" ]; then
  fail "The folder for that disk is not empty. Keel did not open it."
fi
tmp=$(mktemp)
grep -v "[[:space:]]$mp[[:space:]]" /etc/fstab > "$tmp" || true
printf 'UUID=%s %s ext4 defaults,nofail,x-systemd.device-timeout=10s 0 2\n' "$uuid" "$mp" >> "$tmp"
cat "$tmp" > /etc/fstab
rm -f "$tmp"
systemctl daemon-reload >/dev/null 2>&1 || true
mount "$mp" >/dev/null 2>&1 || fail "Keel could not open the files on that disk."
printf '%s\n' "$uuid"
exit 0
"#;

fn open_unlabeled(disks: &[Disk]) {
    for disk in disks {
        if disk.system || disk.path.is_empty() || !disk.mount.is_empty() || disk.empty {
            continue;
        }
        if known_role_label(&disk.label).is_some() || disk.fstype != "ext4" {
            continue;
        }
        let _ = host_text(OPEN_SCRIPT, &[&disk.path], None);
    }
}

fn recognize_unique() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let disks = crate::inventory::lsblk_disks();
    for id in ["files", "software"] {
        if state().roles.contains_key(id) {
            continue;
        }
        let matches: Vec<&Disk> = disks
            .iter()
            .filter(|disk| unlabeled_match(disk, id))
            .collect();
        if matches.len() == 1 {
            let _ = claim(matches[0], &[id]);
        }
    }
}

fn unlabeled_match(disk: &Disk, id: &str) -> bool {
    if disk.system || disk.mount.is_empty() || known_role_label(&disk.label).is_some() {
        return false;
    }
    matching_roles(&folder_names(&disk.mount))
        .iter()
        .any(|role| *role == id)
}

#[derive(Deserialize)]
pub struct KeepRequest {
    pub path: String,
    pub kind: String,
}

/// Use the folders already on a disk. Nothing is erased.
/// `kind` is `files`, `software`, or `everyday` (Files and Software together).
pub fn keep(path: &str, kind: &str) -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err("Disks are opened on the Keel computer, not on this Windows copy.".into());
    }
    let roles: Vec<&str> = match kind {
        "files" => vec!["files"],
        "software" => vec!["software"],
        "everyday" => vec!["files", "software"],
        _ => return Err("Choose what to keep on this disk.".into()),
    };
    let disks = crate::inventory::lsblk_disks();
    let disk = disks
        .iter()
        .find(|disk| disk.path == path)
        .ok_or_else(|| "That disk is no longer connected. Reload the page.".to_string())?;
    if disk.system {
        return Err("That disk is Keel itself.".into());
    }
    if disk.mount.is_empty() || !safe_data_mount(&disk.mount) {
        return Err("Keel has not opened that disk yet.".into());
    }
    claim(disk, &roles)?;
    let titles: Vec<&str> = roles
        .iter()
        .filter_map(|id| role(id).map(|role| role.title))
        .collect();
    Ok(format!(
        "{} now holds {}.",
        disk_words(disk),
        titles.join(" and ")
    ))
}

fn claim(disk: &Disk, roles: &[&str]) -> Result<(), String> {
    for id in roles {
        let job = role(id).ok_or_else(|| "Choose what to keep on this disk.".to_string())?;
        if let Some(existing) = state().roles.get(*id) {
            let root = if existing.root.is_empty() {
                mount_point(id)
            } else {
                PathBuf::from(&existing.root)
            };
            if root != Path::new(&disk.mount) {
                return Err(format!("{} is already on another disk.", job.title));
            }
        }
    }
    for id in roles {
        let mut stored = state();
        let record = stored.roles.entry((*id).to_string()).or_insert(RoleRecord {
            model: disk.model.clone(),
            size: disk.size,
            prepared_ms: now_ms(),
            root: String::new(),
        });
        if record.root.is_empty() {
            record.root = disk.mount.clone();
        }
        record.model = disk.model.clone();
        record.size = disk.size;
        save(&stored);
    }
    for id in roles {
        let Some(job) = role(id) else { continue };
        for folder in job.folders {
            let dir = Path::new(&disk.mount).join(folder);
            if !dir.exists() {
                std::fs::create_dir(&dir)
                    .map_err(|_| "Keel could not make a folder on that disk.".to_string())?;
            }
            give_to_owner(&dir);
        }
    }
    Ok(())
}

fn safe_data_mount(mount: &str) -> bool {
    let path = Path::new(mount);
    path.starts_with(MOUNT_ROOT) && path != Path::new(MOUNT_ROOT) && !mount.contains("..")
}

/// Folder names that say what a disk already is.
fn matching_roles(folders: &[String]) -> Vec<&'static str> {
    let has = |name: &str| folders.iter().any(|folder| folder == name);
    let mut roles = Vec::new();
    if has("Documents") && has("Work") && has("Media") {
        roles.push("files");
    }
    if has("Software") && has("Inbox") {
        roles.push("software");
    }
    roles
}

fn offers_for(disk: &Disk, folders: &[String], taken_roles: &[String]) -> Vec<String> {
    if disk.system || !safe_data_mount(&disk.mount) {
        return Vec::new();
    }
    let taken = |id: &str| taken_roles.iter().any(|role| role == id);
    let mut offers = Vec::new();
    for id in matching_roles(folders) {
        if !taken(id) && known_role_label(&disk.label).is_none() {
            offers.push((*id).to_string());
        }
    }
    let copy_name = matches!(known_role_label(&disk.label), Some("copy" | "extra"));
    if !taken("files") && !offers.iter().any(|id| id == "files") && !disk.empty && !copy_name && known_role_label(&disk.label).is_none()
    {
        offers.push("everyday".into());
    }
    offers
}

fn folder_names(mount: &str) -> Vec<String> {
    let mut names = Vec::new();
    let Ok(entries) = std::fs::read_dir(mount) else {
        return names;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "lost+found" {
            continue;
        }
        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            names.push(name);
        }
    }
    names.sort();
    names
}

fn open_mount_root(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/srv/keel/open/")?;
    let id = rest.split('/').next().unwrap_or("");
    if id.is_empty() {
        return None;
    }
    Some(format!("/srv/keel/open/{id}"))
}

fn mount_listed(mount: &str) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    std::fs::read_to_string("/proc/self/mounts")
        .map(|mounts| {
            mounts
                .lines()
                .any(|line| line.split_whitespace().nth(1) == Some(mount))
        })
        .unwrap_or(false)
}

/// A section beside Documents, Work, and Media. It lives on the Files disk,
/// so the nightly copy includes it, and a computer opens it by this name.
pub fn add_section(name: &str) -> Result<Share, String> {
    let name = name.trim();
    if !crate::folders::valid_entry_name(name) || !crate::smb::valid_share_name(name) {
        return Err("Use a name with letters, numbers, and spaces. Leave out symbols.".into());
    }
    if name.eq_ignore_ascii_case("files") || name.eq_ignore_ascii_case("copies") {
        return Err("That name is already used.".into());
    }
    if !cfg!(target_os = "linux") {
        return Err("New sections are added on the Keel computer.".into());
    }
    if !mounted("files") {
        return Err("Set up the Files disk first. Documents, Work, and Media live there.".into());
    }
    let dir = mount_point("files").join(name);
    if dir.exists() {
        return Err("That section is already there.".into());
    }
    std::fs::create_dir(&dir).map_err(|_| "Keel could not make that section. Try again.".to_string())?;
    give_to_owner(&dir);
    Ok(Share {
        name: name.to_string(),
        path: dir.to_string_lossy().into(),
        protocol: "smb".into(),
        pool: "Files".into(),
        read_only: false,
    })
}

/// Shares for every prepared disk. Existing shares with the same name are
/// left alone, so a renamed or removed folder does not come back by itself.
pub fn ensure_shares(store: &mut Store) {
    for id in prepared_roles() {
        let Some(job) = role(&id) else { continue };
        for folder in job.folders {
            store.ensure_default_share(Share {
                name: (*folder).to_string(),
                path: role_root(job.id).join(folder).to_string_lossy().into(),
                protocol: "smb".into(),
                pool: job.title.into(),
                read_only: false,
            });
        }
        if job.id == "copy" {
            store.ensure_default_share(Share {
                name: COPIES_SHARE.into(),
                path: role_root(job.id).to_string_lossy().into(),
                protocol: "smb".into(),
                pool: job.title.into(),
                read_only: true,
            });
        }
    }
    remember_open_disks(store);
    retire_starter_files(store);
}

/// The share named files is only the starter folder, from before a disk had a
/// job. Once real folders exist, it goes away. A folder the person named files
/// themselves, at some other path, stays.
fn retire_starter_files(store: &mut Store) {
    let others = store.shares.iter().any(|share| share.name != "files");
    if !others {
        return;
    }
    let automatic = store.shares.iter().find(|share| share.name == "files").is_some_and(|share| {
        let path = share.path.trim_end_matches('/');
        path == crate::smb::starter_files_path().to_string_lossy().trim_end_matches('/')
            || path == role_root("files").to_string_lossy().trim_end_matches('/')
    });
    if automatic {
        store.drop_share("files");
    }
}

fn remember_open_disks(store: &mut Store) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let roots: Vec<PathBuf> = ROLES.iter().map(|role| role_root(role.id)).collect();
    for disk in crate::inventory::lsblk_disks() {
        if disk.system || disk.mount.is_empty() || !disk.mount.starts_with("/srv/keel/open/") {
            continue;
        }
        let mount = Path::new(&disk.mount);
        if roots.iter().any(|root| root == mount) {
            continue;
        }
        let name = browse_name(&disk.model, &disk.name);
        if store.shares.iter().any(|share| share.name == name) {
            continue;
        }
        store.ensure_default_share(Share {
            name,
            path: disk.mount,
            protocol: "smb".into(),
            pool: "On this disk".into(),
            read_only: false,
        });
    }
}

fn browse_name(model: &str, dev: &str) -> String {
    let candidate = if model.is_empty() {
        format!("Disk {dev}")
    } else {
        model.trim().to_string()
    };
    let plain = candidate.len() <= 80
        && !candidate.is_empty()
        && !candidate.ends_with('.')
        && !candidate.contains("  ")
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ');
    if plain {
        candidate
    } else {
        format!("Disk {dev}")
    }
}

#[derive(Deserialize)]
pub struct OwnerRequest {
    pub name: String,
    pub password: String,
}

const RESERVED_NAMES: &[&str] = &[
    "root", "keel", "nobody", "daemon", "bin", "sys", "admin", "guest", "samba", "sshd",
    "keel-kiosk", "user", "live",
];

pub fn valid_owner_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && name.len() >= 2
        && name.len() <= 31
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !RESERVED_NAMES.contains(&name)
}

/// Set (or change the password of) the one name that opens every folder.
/// `share_dirs` are the writable folders that should belong to that name.
pub fn set_owner(request: &OwnerRequest, share_dirs: &[String]) -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err("Folder sign-in is set on the Keel computer, not on this Windows copy.".into());
    }
    let name = request.name.trim().to_lowercase();
    if let Some(current) = owner() {
        if current != name {
            return Err(format!(
                "These folders already open with {current}. Change the password for {current}."
            ));
        }
    }
    if !valid_owner_name(&name) {
        return Err(
            "Use 2 to 31 small letters or numbers, starting with a letter. A dash is fine.".into(),
        );
    }
    let password = &request.password;
    if password.chars().count() < 8 {
        return Err("Use at least 8 characters for the password.".into());
    }
    if password.contains('\n') || password.contains('\r') {
        return Err("The password cannot contain a line break.".into());
    }
    let mut args: Vec<&str> = vec![&name];
    args.extend(share_dirs.iter().map(String::as_str));
    host(OWNER_SCRIPT, &args, Some(&format!("{password}\n")))?;
    {
        let mut state = state();
        state.owner = Some(name.clone());
        save(&state);
    }
    Ok(format!("The folders now open only with {name} and your password."))
}

pub fn issues() -> Vec<Issue> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    let mut items = Vec::new();
    let missing: Vec<String> = prepared_roles()
        .into_iter()
        .filter(|id| !mounted(id))
        .map(|id| role(&id).map(|r| r.title.to_string()).unwrap_or(id))
        .collect();
    if !missing.is_empty() {
        items.push(Issue {
            id: "disk-missing",
            severity: "red",
            title: "A Keel disk is not connected",
            why: "Its folders are hidden until it is back, so nothing is written to the wrong disk. Check the Yottamaster's power and cable. Keel opens the disk again by itself.",
            evidence: missing.join(", "),
            repair: None,
        });
    }
    let mut checked = crate::inventory::lsblk_disks();
    crate::diskhealth::annotate(&mut checked);
    let failing = crate::diskhealth::failing(&checked);
    if !failing.is_empty() {
        let names: Vec<String> = failing
            .iter()
            .map(|disk| {
                if disk.model.is_empty() {
                    disk.name.clone()
                } else {
                    format!("{} ({})", disk.model, disk.name)
                }
            })
            .collect();
        items.push(Issue {
            id: "disk-failing",
            severity: "red",
            title: "A disk is failing",
            why: "Copy the files off it, then replace that disk. Keel will not erase it from here.",
            evidence: names.join(", "),
            repair: None,
        });
    }
    let copies = copy_status();
    let day = 24 * 60 * 60 * 1000;
    if crate::copies::can_run() && copies.last_run_ms > 0 && !copies.ok {
        items.push(Issue {
            id: "copy-failed",
            severity: "yellow",
            title: "The last copy had problems",
            why: "Some files were not copied. The next copy tries again. Disks shows Copy now.",
            evidence: copies.message.clone(),
            repair: None,
        });
    } else if crate::copies::can_run()
        && copies.last_ok_ms > 0
        && now_ms().saturating_sub(copies.last_ok_ms) > 2 * day
    {
        items.push(Issue {
            id: "copy-late",
            severity: "yellow",
            title: "Copies have not finished for two days",
            why: "Keel copies once a day. Open Disks and press Copy now.",
            evidence: copies.message.clone(),
            repair: None,
        });
    }
    items
}

/// Run a script outside Keel's sandbox and wait for it. The script's last
/// line on stderr is the sentence shown when it fails.
pub(crate) fn host(script: &str, args: &[&str], input: Option<&str>) -> Result<(), String> {
    let output = host_output(script, args, input, false)?;
    if output.status.success() {
        return Ok(());
    }
    Err(host_error(&output.stderr))
}

/// Like `host`, but the script's stdout is the result. Use this when the
/// script must print a word Keel turns into a sentence. A script with `$`
/// goes on stdin (`exec /bin/bash -s`), because systemd expands `$` on the
/// command line.
pub(crate) fn host_text(script: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let output = host_output(script, args, input, true)?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        return Ok(text.lines().map(str::trim).filter(|line| !line.is_empty()).last().unwrap_or("").to_string());
    }
    Err(host_error(&output.stderr))
}

/// Like `host_text`, but the whole stdout is the result, newest text kept
/// when it is long. Use this for logs. A script with `$` goes on stdin.
pub(crate) fn host_all(script: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let output = host_output(script, args, input, true)?;
    if output.status.success() {
        return Ok(tail_text(&output.stdout, 24_000));
    }
    Err(host_error(&output.stderr))
}

/// Runs the script once. When systemd could not even start it, because the
/// temporary space in /run is full, Keel makes room itself and tries again.
/// The cleanup inside the scripts cannot help then: they never start.
fn host_output(script: &str, args: &[&str], input: Option<&str>, capture: bool) -> Result<std::process::Output, String> {
    let output = host_once(script, args, input, capture)?;
    if output.status.success() || !could_not_start(&output.stderr) {
        return Ok(output);
    }
    make_room_in_run(true);
    host_once(script, args, input, capture)
}

fn host_once(script: &str, args: &[&str], input: Option<&str>, capture: bool) -> Result<std::process::Output, String> {
    let mut command = if Path::new("/usr/bin/systemd-run").exists() || Path::new("/bin/systemd-run").exists() {
        let mut c = Command::new("systemd-run");
        c.args(["--quiet", "--wait", "--pipe", "--collect", "--", "/bin/bash", "-c", script, "keel-host"]);
        c
    } else {
        let mut c = Command::new("/bin/bash");
        c.args(["-c", script, "keel-host"]);
        c
    };
    command
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(if capture { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Keel could not start the disk helper: {error}"))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }
    child
        .wait_with_output()
        .map_err(|error| format!("The disk helper stopped: {error}"))
}

/// systemd's answer when it could not write the one-off task, which is what
/// happens when /run is full.
fn could_not_start(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr);
    text.contains("Failed to start transient service unit")
        || text.contains("Failed to start transient scope unit")
}

fn host_error(stderr: &[u8]) -> String {
    if could_not_start(stderr) {
        return "Keel could not start the task, because the temporary space on this computer is full. Open Repair and press Empty the temporary space.".into();
    }
    last_stderr(stderr)
}

/// Below this much free in /run, Keel empties it by itself (minute loop).
const RUN_LOW_KB: u64 = 32 * 1024;
/// Below this, starting tasks is about to fail: the screen restarts too.
const RUN_FULL_KB: u64 = 8 * 1024;

/// The minute loop: empty /run before it is full, so tasks never fail.
/// The screen restarts (a blink) only when /run is nearly full.
pub(crate) fn keep_run_roomy() {
    let Some(free) = free_in_run() else {
        return;
    };
    if free < RUN_LOW_KB {
        make_room_in_run(free < RUN_FULL_KB && screen_restart_allowed(now_secs()));
    }
}

/// When the minute loop last restarted the screen, in seconds since 1970.
static LAST_SCREEN_RESTART: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The minute loop restarts the screen at most once an hour, so something
/// else filling /run cannot make the screen blink every minute.
fn screen_restart_allowed(now: u64) -> bool {
    use std::sync::atomic::Ordering;
    let last = LAST_SCREEN_RESTART.load(Ordering::Relaxed);
    if last != 0 && now.saturating_sub(last) < 3600 {
        return false;
    }
    LAST_SCREEN_RESTART.store(now, Ordering::Relaxed);
    true
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Repair → Empty the temporary space. Says what it freed.
pub(crate) fn empty_run() -> (bool, String) {
    let before = free_in_run();
    make_room_in_run(true);
    let after = free_in_run();
    run_result(before, after)
}

fn run_result(before: Option<u64>, after: Option<u64>) -> (bool, String) {
    match (before, after) {
        (Some(b), Some(a)) if a >= RUN_LOW_KB => (
            true,
            format!("Keel emptied the temporary space: {} MB free now (was {} MB).", a / 1024, b / 1024),
        ),
        (Some(_), Some(a)) => (
            false,
            format!(
                "Only {} MB of temporary space is free, even after emptying it. Logs shows what takes it. Restarting the computer empties all of it.",
                a / 1024
            ),
        ),
        _ => (false, "Keel could not measure the temporary space.".into()),
    }
}

/// What takes /run, largest first: "keel-kiosk 120 MB, log 9 MB".
pub(crate) fn run_tenants() -> String {
    tenants_in(Path::new("/run"))
}

fn tenants_in(root: &Path) -> String {
    let Ok(entries) = std::fs::read_dir(root) else {
        return String::new();
    };
    let mut sizes: Vec<(String, u64)> = entries
        .flatten()
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            let size = if kind.is_dir() {
                size_of_dir(&entry.path(), 0)
            } else if kind.is_file() {
                entry.metadata().ok()?.len()
            } else {
                return None;
            };
            Some((entry.file_name().to_string_lossy().into_owned(), size))
        })
        .filter(|(_, size)| *size >= 1024 * 1024)
        .collect();
    sizes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    sizes
        .iter()
        .take(4)
        .map(|(name, size)| format!("{name} {} MB", size / (1024 * 1024)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Bytes under `dir`. Symlinks are not followed, and no deeper than 12
/// folders.
fn size_of_dir(dir: &Path, depth: usize) -> u64 {
    if depth > 12 {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size_of_dir(&entry.path(), depth + 1),
            Ok(kind) if kind.is_file() => entry.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

/// Frees /run without systemd's help. Keel's sandbox leaves /run writable.
/// First the screen's browser caches and the kept logs. When that is not
/// enough and `screen` is true, the screen restarts: systemd empties its
/// whole folder in /run when it stops, which is what a restart of the
/// computer would have freed there.
fn make_room_in_run(screen: bool) {
    let before = free_in_run();
    // The screen's browser keeps its profile in /run. Its caches are the
    // usual tenant: pictures seen on the screen. They are safe to drop.
    drop_screen_caches(Path::new("/run/keel-kiosk"));
    let _ = Command::new("journalctl")
        .args(["--vacuum-size=8M"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if free_in_run().is_some_and(|kb| kb < RUN_LOW_KB) {
        let _ = Command::new("journalctl")
            .args(["--rotate", "--vacuum-size=1M"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if screen && free_in_run().is_some_and(|kb| kb < RUN_LOW_KB) && Path::new("/run/keel-kiosk").is_dir() {
        let _ = Command::new("systemctl")
            .args(["restart", "keel-kiosk.service"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    eprintln!(
        "keel: temporary space was full; freed /run from {} KB to {} KB free. Largest: {}",
        before.map(|kb| kb.to_string()).unwrap_or_else(|| "?".into()),
        free_in_run().map(|kb| kb.to_string()).unwrap_or_else(|| "?".into()),
        run_tenants()
    );
}

/// Removes the browser caches under each screen profile in `root`.
fn drop_screen_caches(root: &Path) {
    let Ok(profiles) = std::fs::read_dir(root) else {
        return;
    };
    for profile in profiles.flatten() {
        if !profile.file_name().to_string_lossy().starts_with("profile") {
            continue;
        }
        let base = profile.path();
        for cache in ["Default/Cache", "Default/Code Cache", "Default/GPUCache", "GrShaderCache", "GraphiteDawnCache", "ShaderCache", "Default/Service Worker/CacheStorage"] {
            let path = base.join(cache);
            // A link points at the disk (kiosk-caches), which /run does not pay for.
            if path.is_symlink() {
                continue;
            }
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// Free kilobytes in /run, read with df.
fn free_in_run() -> Option<u64> {
    let output = Command::new("df").args(["-Pk", "/run"]).stderr(Stdio::null()).output().ok()?;
    free_from_df(&String::from_utf8_lossy(&output.stdout))
}

fn free_from_df(text: &str) -> Option<u64> {
    text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()
}

fn tail_text(bytes: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

fn last_stderr(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .last()
        .unwrap_or("The disk helper failed without saying why.")
        .to_string()
}

const PREPARE_SCRIPT: &str = r#"set -uo pipefail
dev="$1"; role="$2"; mp="/srv/keel/$role"
fail() { echo "$1" >&2; exit 1; }
[ -b "$dev" ] || fail "That disk is no longer connected."
while read -r _ mp; do
  case "$mp" in
    /srv/keel/open/*) umount "$mp" || fail "Keel could not close that disk before erasing it." ;;
  esac
done < <(lsblk -lnpo NAME,MOUNTPOINT "$dev")
if lsblk -nro MOUNTPOINT "$dev" | grep -q .; then fail "That disk is in use. Keel did not change it."; fi
for p in $(lsblk -lnpo NAME,TYPE "$dev" | awk '$2=="part"{print $1}'); do wipefs -aq "$p" >/dev/null 2>&1 || true; done
wipefs -aq "$dev" >/dev/null 2>&1 || fail "Keel could not clear that disk."
parted -s "$dev" mklabel gpt mkpart "keel-$role" ext4 1MiB 100% >/dev/null 2>&1 || fail "Keel could not make a new layout on that disk."
partprobe "$dev" >/dev/null 2>&1 || true
udevadm settle >/dev/null 2>&1 || true
part=""
for _ in $(seq 1 20); do
  part=$(lsblk -lnpo NAME,TYPE "$dev" | awk '$2=="part"{print $1; exit}')
  [ -n "$part" ] && [ -b "$part" ] && break
  sleep 0.5
done
[ -n "$part" ] && [ -b "$part" ] || fail "The new space on that disk did not appear. Unplug it, plug it back in, and try again."
wipefs -aq "$part" >/dev/null 2>&1 || true
mkfs.ext4 -F -q -m 0 -L "keel-$role" "$part" >/dev/null 2>&1 || fail "Keel could not format that disk."
uuid=$(blkid -s UUID -o value "$part")
[ -n "$uuid" ] || fail "Keel formatted the disk but could not read its id."
mkdir -p "$mp"
tmp=$(mktemp)
grep -v "[[:space:]]$mp[[:space:]]" /etc/fstab > "$tmp" || true
printf 'UUID=%s %s ext4 defaults,nofail,x-systemd.device-timeout=10s 0 2\n' "$uuid" "$mp" >> "$tmp"
cat "$tmp" > /etc/fstab
rm -f "$tmp"
systemctl daemon-reload >/dev/null 2>&1 || true
mount "$mp" >/dev/null 2>&1 || fail "Keel formatted the disk but could not open it."
chmod 0755 "$mp"
"#;

const OWNER_SCRIPT: &str = r#"set -uo pipefail
name="$1"; shift
fail() { echo "$1" >&2; exit 1; }
IFS= read -r pw || true
[ -n "$pw" ] || fail "No password was given."
if ! id "$name" >/dev/null 2>&1; then
  useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin --user-group "$name" >/dev/null 2>&1 || fail "Keel could not add that name."
fi
printf '%s\n%s\n' "$pw" "$pw" | smbpasswd -a -s "$name" >/dev/null 2>&1 || fail "The file sharing service did not accept that password."
smbpasswd -e "$name" >/dev/null 2>&1 || true
for d in "$@"; do
  [ -d "$d" ] && chown -R "$name:$name" "$d"
done
exit 0
"#;

const CHOWN_SCRIPT: &str = r#"set -uo pipefail
name="$1"; shift
for d in "$@"; do [ -d "$d" ] && chown "$name:$name" "$d"; done
exit 0
"#;

/// Folders another computer adds files to. Documents, Work, Media, Software
/// and Inbox stay, because the disk needs them. Music and any new folder
/// inside those can change.
pub fn open_for_writing(path: &Path) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let text = path.to_string_lossy();
    if share_role(&text).is_none() {
        return;
    }
    let name = owner().unwrap_or_default();
    let _ = host(WRITABLE_SCRIPT, &[&name, text.as_ref()], None);
}

const WRITABLE_SCRIPT: &str = r#"set -uo pipefail
name="$1"
path="$2"
[ -d "$path" ] || exit 0
case "$path" in
  /srv/keel/*) ;;
  *) exit 0 ;;
esac
# lost+found stays as the disk made it. Everything else, including Music,
# can be changed from another computer.
if [ -n "$name" ]; then
  find "$path" -type d ! -name lost+found ! -user "$name" -exec chown "$name:$name" {} +
  find "$path" -type d ! -name lost+found ! -perm -u+w -exec chmod u+rwx {} +
else
  find "$path" -type d ! -name lost+found ! -perm -o+w -exec chmod a+rwx {} +
fi
# The disk needs these folders. What is inside them can still change.
base=$(basename "$path")
parent=$(dirname "$path")
hold() {
  [ -d "$1" ] || return 0
  chown root:root "$1"
  chmod 0777 "$1"
}
stick() {
  [ -d "$1" ] || return 0
  chown root:root "$1"
  chmod 1777 "$1"
}
case "$base" in
  files)
    stick "$path"
    hold "$path/Documents"
    hold "$path/Work"
    hold "$path/Media"
    ;;
  software)
    stick "$path"
    hold "$path/Software"
    hold "$path/Inbox"
    ;;
  Documents|Work|Media)
    hold "$path"
    if [ "$(basename "$parent")" = "files" ]; then stick "$parent"; fi
    ;;
  Software|Inbox)
    hold "$path"
    if [ "$(basename "$parent")" = "software" ]; then stick "$parent"; fi
    ;;
esac
exit 0
"#;

/// A new file or folder should belong to the person who opens the shares.
/// With no name chosen yet, it stays writable the same way the open share is.
pub fn give_to_owner(path: &Path) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let text = path.to_string_lossy();
    if share_role(&text).is_none() {
        return;
    }
    let name = owner().unwrap_or_default();
    let _ = host(GRANT_SCRIPT, &[&name, text.as_ref()], None);
}

const GRANT_SCRIPT: &str = r#"set -uo pipefail
name="$1"
path="$2"
[ -e "$path" ] || exit 0
case "$path" in
  /srv/keel/*) ;;
  *) exit 0 ;;
esac
if [ -n "$name" ]; then
  chown -R -- "$name:$name" "$path"
else
  chmod -R a+rwX "$path"
fi
exit 0
"#;

/// What a disk holds, in a line: a few of its folders and how many more.
fn folder_summary(folders: &[String]) -> String {
    const SHOWN: usize = 4;
    if folders.len() <= SHOWN + 1 {
        return format!("Folders: {}.", folders.join(", "));
    }
    format!("Folders: {}, and {} more.", folders[..SHOWN].join(", "), folders.len() - SHOWN)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_screen_caches_go_and_the_profile_stays() {
        let root = std::env::temp_dir().join(format!("keel-kiosk-{}", std::process::id()));
        let cache = root.join("profile-0/Default/Cache/Cache_Data");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("f_000001"), vec![0u8; 1024]).unwrap();
        std::fs::write(root.join("profile-0/Default/Preferences"), "{}").unwrap();
        std::fs::create_dir_all(root.join("sway")).unwrap();
        super::drop_screen_caches(&root);
        assert!(!root.join("profile-0/Default/Cache").exists());
        assert!(root.join("profile-0/Default/Preferences").exists());
        assert!(root.join("sway").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_full_run_folder_is_recognised_and_said_plainly() {
        let systemd = b"Failed to start transient service unit: Unit run-p14506-i14806.service not found.\n";
        assert!(super::could_not_start(systemd));
        assert!(!super::could_not_start(b"That disk is no longer connected.\n"));
        let said = super::host_error(systemd);
        assert!(said.contains("temporary space"));
        assert!(!said.contains("transient"));
        assert_eq!(super::host_error(b"That disk is no longer connected.\n"), "That disk is no longer connected.");
        let df = "Filesystem     1024-blocks  Used Available Capacity Mounted on\ntmpfs               388460 388428        32     100% /run\n";
        assert_eq!(super::free_from_df(df), Some(32));
        assert_eq!(super::free_from_df(""), None);
    }

    #[test]
    fn the_screen_restarts_at_most_once_an_hour() {
        assert!(super::screen_restart_allowed(10_000));
        assert!(!super::screen_restart_allowed(10_060));
        assert!(!super::screen_restart_allowed(13_500));
        assert!(super::screen_restart_allowed(13_600));
    }

    #[test]
    fn emptying_the_run_folder_says_what_it_freed() {
        let (ok, said) = super::run_result(Some(4 * 1024), Some(150 * 1024));
        assert!(ok);
        assert!(said.contains("150 MB free now (was 4 MB)"));
        let (ok, said) = super::run_result(Some(4 * 1024), Some(10 * 1024));
        assert!(!ok);
        assert!(said.contains("Only 10 MB"));
        assert!(!super::run_result(None, None).0);
    }

    #[test]
    fn the_largest_tenants_of_the_run_folder_are_named() {
        let root = std::env::temp_dir().join(format!("keel-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("keel-kiosk/profile-1/Default/Cache")).unwrap();
        std::fs::write(root.join("keel-kiosk/profile-1/Default/Cache/data_1"), vec![0u8; 3 * 1024 * 1024]).unwrap();
        std::fs::create_dir_all(root.join("log/journal")).unwrap();
        std::fs::write(root.join("log/journal/system.journal"), vec![0u8; 2 * 1024 * 1024]).unwrap();
        std::fs::create_dir_all(root.join("tiny")).unwrap();
        std::fs::write(root.join("tiny/pid"), "1").unwrap();
        assert_eq!(super::tenants_in(&root), "keel-kiosk 3 MB, log 2 MB");
        let _ = std::fs::remove_dir_all(&root);
    }

    use super::*;

    #[test]
    fn extra_section_names_stay_plain() {
        let rejected = |name| match add_section(name) {
            Err(message) => message,
            Ok(_) => panic!("{name} was accepted"),
        };
        assert!(rejected("").contains("letters"));
        assert!(rejected("files").contains("already used"));
        assert!(rejected("Copies").contains("already used"));
        assert!(rejected("A/B").contains("letters"));
    }

    #[test]
    fn owner_names_are_plain_and_not_system_accounts() {
        assert!(valid_owner_name("robby"));
        assert!(valid_owner_name("ro-by2"));
        assert!(!valid_owner_name("Robby"));
        assert!(!valid_owner_name("2robby"));
        assert!(!valid_owner_name("r"));
        assert!(!valid_owner_name("root"));
        assert!(!valid_owner_name("keel"));
        assert!(!valid_owner_name("rob by"));
    }

    #[test]
    fn share_role_reads_the_disk_from_the_path() {
        assert_eq!(share_role("/srv/keel/files/Documents").as_deref(), Some("files"));
        assert_eq!(share_role("/srv/keel/copy").as_deref(), Some("copy"));
        assert_eq!(share_role("/var/lib/keel/files"), None);
        assert!(WRITABLE_SCRIPT.contains("find \"$path\" -type d"));
        assert!(WRITABLE_SCRIPT.contains("hold \"$path/Media\""));
        assert!(WRITABLE_SCRIPT.contains("lost+found"));
        assert!(!WRITABLE_SCRIPT.contains("chown -R root:root \"$music\""));
    }

    #[test]
    fn system_and_role_disks_cannot_be_reused() {
        let system = describe(Disk { name: "sda".into(), path: "/dev/sda".into(), kind: "disk".into(), system: true, mount: "/".into(), ..Disk::default() });
        assert!(!system.can_use);
        assert_eq!(system.holds, "Keel itself");
        let files = describe(Disk { name: "sdb".into(), path: "/dev/sdb".into(), kind: "disk".into(), label: "keel-files".into(), mount: "/srv/keel/files".into(), ..Disk::default() });
        assert!(!files.can_use);
        assert_eq!(files.role.as_deref(), Some("files"));
        let empty = describe(Disk { name: "sdc".into(), path: "/dev/sdc".into(), kind: "disk".into(), empty: true, ..Disk::default() });
        assert!(empty.can_use);
        assert_eq!(empty.holds, "Empty");
        let names: Vec<String> = ["Documents", "Media", "Work", "Backups", "Old", "Scans"].iter().map(|n| n.to_string()).collect();
        assert_eq!(super::folder_summary(&names), "Folders: Documents, Media, Work, Backups, and 2 more.");
        assert_eq!(super::folder_summary(&names[..3]), "Folders: Documents, Media, Work.");
        let old = describe(Disk { name: "sdd".into(), path: "/dev/sdd".into(), kind: "disk".into(), fstype: "ntfs".into(), ..Disk::default() });
        assert!(old.can_use);
        let waiting = describe(Disk { name: "sde".into(), path: "/dev/sde".into(), kind: "disk".into(), label: "keel-files".into(), ..Disk::default() });
        assert!(!waiting.can_use);
        assert!(waiting.holds.contains("already on this disk"));
    }

    #[test]
    fn opening_an_old_disk_does_not_erase_it() {
        assert!(ADOPT_SCRIPT.contains("mount \"$mp\""));
        assert!(ADOPT_SCRIPT.contains("keel-$role"));
        assert!(!ADOPT_SCRIPT.contains("wipefs"));
        assert!(!ADOPT_SCRIPT.contains("mkfs"));
        assert!(!ADOPT_SCRIPT.contains("parted"));
        assert!(OPEN_SCRIPT.contains("mount \"$mp\""));
        assert!(!OPEN_SCRIPT.contains("wipefs"));
        assert!(!OPEN_SCRIPT.contains("mkfs"));
        assert!(!OPEN_SCRIPT.contains("parted"));
    }

    #[test]
    fn folders_say_which_jobs_can_share_one_disk() {
        let names = |list: &[&str]| list.iter().map(|name| (*name).to_string()).collect::<Vec<_>>();
        assert_eq!(matching_roles(&names(&["Documents", "Work", "Media"])), vec!["files"]);
        assert_eq!(
            matching_roles(&names(&["Documents", "Media", "Software", "Inbox", "Work"])),
            vec!["files", "software"]
        );
        assert!(matching_roles(&names(&["Photos"])).is_empty());
        let disk = Disk {
            name: "sdd".into(),
            path: "/dev/sdd".into(),
            kind: "disk".into(),
            mount: "/srv/keel/open/abc".into(),
            fstype: "ext4".into(),
            ..Disk::default()
        };
        let offers = offers_for(&disk, &names(&["Notes"]), &[]);
        assert_eq!(offers, vec!["everyday".to_string()]);
        let offers = offers_for(&disk, &names(&["Documents", "Work", "Media"]), &[]);
        assert_eq!(offers, vec!["files".to_string()]);
        let offers = offers_for(&disk, &names(&["Documents", "Work", "Media"]), &["files".into()]);
        assert!(offers.is_empty());
    }
}
