use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static RUNNING: AtomicBool = AtomicBool::new(false);

fn pending_path() -> PathBuf {
    PathBuf::from(std::env::var("KEEL_DATA").unwrap_or_else(|_| "data".into()))
        .join("automatic-app-restarts.json")
}

fn pending_restarts() -> Vec<String> {
    fs::read(pending_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| matches!(id.as_str(), "names" | "photos" | "watch" | "music" | "papers" | "mail" | "passwords" | "video"))
        .collect()
}

fn save_pending_restarts(ids: &[String]) -> Result<(), String> {
    let path = pending_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, serde_json::to_vec(ids).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())?;
    fs::rename(temp, path).map_err(|error| error.to_string())
}

#[derive(Serialize, Deserialize)]
pub struct Preference {
    pub enabled: bool,
}

#[derive(Deserialize)]
pub struct PreferenceRequest {
    pub enabled: bool,
}

fn path() -> PathBuf {
    PathBuf::from(std::env::var("KEEL_DATA").unwrap_or_else(|_| "data".into()))
        .join("automatic-updates.json")
}

pub fn enabled() -> bool {
    if !cfg!(target_os = "linux") || std::path::Path::new("/run/live/medium").exists() {
        return false;
    }
    fs::read(path())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Preference>(&bytes).ok())
        .map_or(true, |preference| preference.enabled)
}

pub async fn preference() -> axum::Json<Preference> {
    axum::Json(Preference { enabled: enabled() })
}

pub async fn save_preference(
    axum::Json(request): axum::Json<PreferenceRequest>,
) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    let result = (|| {
        let file = path();
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let temp = file.with_extension("json.tmp");
        fs::write(
            &temp,
            serde_json::to_vec(&Preference {
                enabled: request.enabled,
            })
            .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        fs::rename(temp, file).map_err(|error| error.to_string())?;
        Ok::<_, String>(if request.enabled {
            "Automatic updates are on. Keel checks daily."
        } else {
            "Automatic updates are off. Check Settings when you want to update."
        })
    })();
    match result {
        Ok(message) => (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({"message": message, "enabled": request.enabled})),
        ),
        Err(message) => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({"message": message})),
        ),
    }
}

/// Pulls the newest stable vendor images for installed apps, then recreates
/// only apps that were already running. Parked apps use the pulled image the
/// next time they open. Keel itself is installed last from a signed release.
pub async fn run() {
    if !enabled() || RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let result = run_inner().await;
    if let Err(message) = result {
        crate::updates::write_update_progress("error", "automatic", 0, &message);
    }
    RUNNING.store(false, Ordering::Release);
}

async fn run_inner() -> Result<(), String> {
    if !cfg!(target_os = "linux") || std::path::Path::new("/run/live/medium").exists() {
        return Ok(());
    }
    crate::updates::write_update_progress(
        "running",
        "applications",
        4,
        "Checking installed apps for vendor updates.",
    );
    let video_update = if crate::versions::light("video") {
        ""
    } else {
        "update_app video /var/lib/jitsi/installed ghcr.io/jitsi/web:stable ghcr.io/jitsi/prosody:stable ghcr.io/jitsi/jicofo:stable ghcr.io/jitsi/jvb:stable"
    };
    let mail_update = if crate::versions::light("mail") {
        "update_app mail /var/lib/snappymail/installed docker.io/djmaze/snappymail:latest"
    } else {
        "update_app mail /var/lib/thunderbird/installed lscr.io/linuxserver/thunderbird:latest"
    };
    let pull_script = format!(
        r#"set -u
failed=0
changed_apps=""
update_app() {{
  app=$1; marker=$2; shift 2
  [ -f "$marker" ] || return 0
  changed=0
  for image in "$@"; do
    old=$(podman image inspect --format '{{{{.Id}}}}' "$image" 2>/dev/null || true)
    if ! podman pull "$image" >/var/lib/keel/app-update.log 2>&1; then failed=1; continue; fi
    new=$(podman image inspect --format '{{{{.Id}}}}' "$image" 2>/dev/null || true)
    [ "$old" = "$new" ] || changed=1
  done
  [ "$changed" = 1 ] && changed_apps="$changed_apps $app"
}}
update_app passwords /var/lib/vaultwarden/installed docker.io/vaultwarden/server:latest
{video_update}
update_app photos /var/lib/immich/installed ghcr.io/immich-app/immich-server:v3 ghcr.io/immich-app/immich-machine-learning:v3
update_app watch /var/lib/jellyfin/installed docker.io/jellyfin/jellyfin:latest
update_app music /var/lib/navidrome/installed docker.io/deluan/navidrome:latest
update_app papers /var/lib/papra/installed ghcr.io/papra-hq/papra:latest-root
update_app names /var/lib/technitium/installed docker.io/technitium/dns-server:latest
{mail_update}
if command -v tailscale >/dev/null 2>&1 && systemctl is-active --quiet tailscaled; then
  tailscale update --track=stable --yes >/var/lib/keel/app-update.log 2>&1 || failed=1
fi
if [ -x /usr/local/bin/caddy ] && systemctl is-active --quiet keel-door.service; then
  old_caddy=$(/usr/local/bin/caddy version 2>/dev/null | awk '{{print $1}}')
  if ! /usr/local/bin/caddy upgrade --keep-backup >/var/lib/keel/app-update.log 2>&1; then
    failed=1
  else
    new_caddy=$(/usr/local/bin/caddy version 2>/dev/null | awk '{{print $1}}')
    if [ -n "$old_caddy" ] && [ "$old_caddy" != "$new_caddy" ]; then
      systemctl restart keel-door.service >/var/lib/keel/app-update.log 2>&1 || failed=1
      systemctl is-active --quiet keel-door.service || failed=1
    fi
  fi
fi
if [ "$failed" = 1 ]; then echo "failed$changed_apps"; else echo "ready$changed_apps"; fi
"#
    );
    let script = pull_script;
    let pulled = tokio::task::spawn_blocking(move || {
        crate::storage::host_text("exec /bin/bash -s", &[], Some(&script))
    })
    .await
    .map_err(|error| error.to_string())??;
    let result_line = pulled.trim();
    let partial_failure = result_line.starts_with("failed");
    let changed: Vec<&str> = result_line.split_whitespace().skip(1).collect();
    let active = crate::launch::running();
    let mut to_restart: Vec<String> = active
        .iter()
        .filter(|app| changed.contains(app))
        .map(|app| (*app).to_string())
        .collect();
    for app in pending_restarts() {
        if !to_restart.contains(&app) {
            to_restart.push(app);
        }
    }
    let mut app_failures = Vec::new();
    let mut retry_restarts = Vec::new();
    for (index, app) in to_restart.iter().enumerate() {
        let percent = 12 + (index as u8 * 8).min(64);
        crate::updates::write_update_progress(
            "running",
            "restarting-apps",
            percent,
            &format!("Installing the vendor update for {}.", app_title(app)),
        );
        let started = match app.as_str() {
            "photos" => crate::photos::start().map(|_| ()),
            "names" => crate::names::names_start().map(|_| ()),
            "watch" => crate::jellyfin::start().map(|_| ()),
            "music" => crate::music::start().map(|_| ()),
            "papers" => crate::papers::start().map(|_| ()),
            "mail" => crate::mail::start().map(|_| ()),
            "passwords" => {
                crate::passwords::start(!crate::passwords::view().signups_open).map(|_| ())
            }
            "video" if crate::versions::light("video") => crate::galene::start().map(|_| ()),
            "video" => crate::jitsi::start().map(|_| ()),
            _ => continue,
        };
        if started.is_err() || !wait_for_app(app).await {
            app_failures.push(app_title(app));
            retry_restarts.push(app.clone());
        }
    }
    save_pending_restarts(&retry_restarts)?;
    if !app_failures.is_empty() {
        return Err(format!(
            "Could not finish updates for {}. Keel will try again tomorrow.",
            app_failures.join(", ")
        ));
    }
    if partial_failure {
        return Err("Some vendor updates could not be downloaded. Keel installed the updates it could and will try again tomorrow.".into());
    }

    crate::updates::write_update_progress(
        "running",
        "checking-keel",
        82,
        "Checking GitHub for a signed Keel update.",
    );
    let status = crate::updates::check().await;
    if status.state != "checked" {
        return Err(format!(
            "App images were checked, but Keel could not check its GitHub release: {}",
            status.message
        ));
    }
    if status.update_available && status.can_apply {
        crate::updates::queue_automatic().await?;
        return Ok(());
    }
    if status.update_available {
        return Err(status.message);
    }
    crate::updates::write_update_progress(
        "done",
        "complete",
        100,
        "Installed apps are up to date. Keel checked its signed GitHub release.",
    );
    Ok(())
}

async fn wait_for_app(app: &str) -> bool {
    for _ in 0..900 {
        let state = match app {
            "photos" => crate::photos::view().state,
            "names" => crate::names::names_view().state,
            "watch" => crate::jellyfin::view().state,
            "music" => crate::music::view().state,
            "papers" => crate::papers::view().state,
            "mail" => crate::mail::view().state,
            "passwords" => crate::passwords::view().state,
            "video" if crate::versions::light("video") => crate::galene::view().state,
            "video" => crate::jitsi::view().state,
            _ => return true,
        };
        if state == "done" {
            return true;
        }
        if state == "error" || state == "idle" {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    false
}

fn app_title(id: &str) -> &'static str {
    match id {
        "names" => "Names",
        "photos" => "Photos",
        "watch" => "Watch",
        "music" => "Music",
        "papers" => "Papers",
        "mail" => "Mail",
        "passwords" => "Passwords",
        "video" => "Video",
        _ => "app",
    }
}
