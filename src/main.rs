mod advisor;
mod apps;
mod assets;
mod auth;
mod bluetooth;
mod catalog;
mod config;
mod devices;
mod discover;
mod files;
mod galene;
mod firewall;
mod folders;
mod gallery;
mod github_connect;
mod installer;
mod inventory;
mod issues;
mod jitsi;
mod jellyfin;
mod music;
mod dj;
mod dj_listen;
mod karaoke;
mod dj_lyrics;
mod music_library;
mod known;
mod launch;
mod locked;
mod logs;
mod mail;
mod memory;
mod names;
mod model;
mod overlay;
mod owned;
mod papers;
mod passwords;
mod photos;
mod phone;
mod people;
mod picture_dates;
mod remote;
mod recordings;
mod router;
mod versions;
mod services;
mod copies;
mod diskhealth;
mod smb;
mod spindown;
mod storage;
mod store;
mod updates;
mod auto_updates;
mod wake;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::response::Redirect;
use axum::handler::Handler;
use axum::http::{HeaderValue, StatusCode};
use axum::body::Body;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use sysinfo::{Networks, Pid, ProcessesToUpdate, System};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower_http::services::ServeDir;

use crate::inventory::Inventory;
use crate::model::{
    Disk, Guest, Health, InstallerPlan, IssuesReport, NewNote, NewPool, NewShare, Note,
    Opportunity, Pool, Power, RepairRequest, RepairResult, ShareView, SystemSnapshot,
};
use crate::store::Store;

static STARTED: OnceLock<Instant> = OnceLock::new();
static IDLE: AtomicBool = AtomicBool::new(true);

#[derive(Clone)]
struct AppState {
    inventory: Inventory,
    store: Arc<Mutex<Store>>,
}

#[tokio::main]
async fn main() {
    if let Some(command) = std::env::args().nth(1).as_deref() {
        match command {
            "update-apply" => {
                if let Err(error) = updates::apply_from_request().await {
                    eprintln!("keel: {error}");
                    std::process::exit(1);
                }
                return;
            }
            "sign-file" => {
                let Some(path) = std::env::args().nth(2) else {
                    eprintln!("keel: sign-file needs a file");
                    std::process::exit(2);
                };
                if let Err(error) = updates::sign_file(std::path::Path::new(&path)) {
                    eprintln!("keel: {error}");
                    std::process::exit(1);
                }
                return;
            }
            "keygen" => {
                let Some(path) = std::env::args().nth(2) else {
                    eprintln!("keel: keygen needs a path outside the repository");
                    std::process::exit(2);
                };
                if let Err(error) = updates::generate_release_key(std::path::Path::new(&path)) {
                    eprintln!("keel: {error}");
                    std::process::exit(1);
                }
                return;
            }
            _ => {}
        }
    }
    if let Err(error) = crate::config::ensure_supported() {
        eprintln!("keel: {error}");
        std::process::exit(1);
    }

    STARTED.set(Instant::now()).ok();

    let port: u16 = std::env::var("KEEL_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(9478);

    let web = std::env::current_dir().expect("cwd").join("web");
    crate::assets::serve_from(web.clone());

    let app = Router::new()
        .route("/api/health", get(health))
        .route(
            "/api/logs",
            get(logs_view).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/updates", get(updates_status).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/updates/progress", get(updates_progress).layer(axum::middleware::from_fn(auth::require_admin)))
        .route(
            "/api/updates/automatic",
            get(auto_updates::preference)
                .post(auto_updates::save_preference)
                .layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/updates/install",
            post(updates_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/updates/restore",
            post(updates_restore).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/settings/github-token",
            post(github_token_save).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/settings/github-client-id",
            post(github_client_id_save).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/settings/github-connect",
            get(github_connect_poll)
                .post(github_connect_start)
                .layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/settings/github-connect/cancel",
            post(github_connect_cancel).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/settings/github-app", get(github_app_setup))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/session", get(auth::session_state))
        .route("/api/auth/logout", post(auth::sign_out))
        .route(
            "/api/auth/people",
            get(auth::people_view)
                .post(auth::people_add)
                .layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/auth/people/remove",
            post(auth::people_remove).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/restart",
            post(restart).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/auth/requests",
            get(auth::sign_in_requests).post(auth::create_sign_in),
        )
        .route(
            "/api/auth/requests/{id}",
            get(auth::sign_in_status).post(auth::answer_sign_in),
        )
        .route("/api/system", get(system))
        .route("/api/disks", get(disks).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/storage", get(storage_view).layer(axum::middleware::from_fn(|r, n| visitors_without(DISK_PLACES, r, n))))
        .route(
            "/api/storage/prepare",
            post(storage_prepare).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/storage/owner",
            post(storage_owner).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/storage/keep",
            post(storage_keep).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/storage/copy-now",
            post(storage_copy_now).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/storage/copy-computer",
            post(storage_copy_computer).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/storage/sleep-try",
            post(storage_sleep_try).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/spare", get(spare_view))
        .route(
            "/api/spare/restore",
            post(spare_restore).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/installer", get(installer_status).layer(axum::middleware::from_fn(auth::require_admin)))
        .route(
            "/api/installer/progress",
            get(installer_progress).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/installer/plan",
            post(installer_plan).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/pools",
            get(pools)
                .layer(axum::middleware::from_fn(auth::require_admin))
                .post(pools_create.layer(axum::middleware::from_fn(auth::require_admin))),
        )
        .route(
            "/api/shares",
            get(shares)
                .layer(axum::middleware::from_fn(|r, n| visitors_without(SHARE_SECRETS, r, n)))
                .post(shares_create.layer(axum::middleware::from_fn(auth::require_admin))),
        )
        .route(
            "/api/folders",
            get(folders_home).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/list",
            get(folders_list).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/file",
            get(folders_file).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/picture",
            get(folders_picture).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/mkdir",
            post(folders_mkdir).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/section",
            post(folders_section).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/copy",
            post(folders_copy).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/move",
            post(folders_move).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/folders/delete",
            post(folders_delete).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/power", get(power).layer(axum::middleware::from_fn(auth::require_admin)))
        .route(
            "/api/power/wake",
            get(wake_view).post(wake_prepare).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/power/idle",
            post(power_idle).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/power/active",
            post(power_active).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/power/cancel",
            post(power_active).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/power/opportunities", get(power_opportunities).layer(axum::middleware::from_fn(auth::require_admin)))
        .route(
            "/api/shutdown",
            post(shutdown).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/overlay", get(overlay_status))
        .route("/api/services", get(services_status).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/network/ports", get(network_ports).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/overlay/progress", get(overlay_progress))
        .route(
            "/api/overlay/install",
            post(overlay_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/overlay/enroll",
            post(overlay_enroll).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/overlay/lock",
            post(overlay_lock).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/phone",
            get(phone_view).post(phone_on).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/catalog", get(catalog_list))
        .route("/api/name", get(owned_view).post(owned_save).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/apps", get(apps_list))
        .route(
            "/api/apps/choose",
            post(apps_choose).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/jitsi", get(jitsi_status))
        .route(
            "/api/versions",
            get(versions_view).post(versions_choose.layer(axum::middleware::from_fn(auth::require_admin))),
        )
        .route(
            "/api/apps/jitsi/install",
            post(jitsi_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/jitsi/close",
            post(jitsi_close).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/router",
            get(router_view).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/router/ask",
            post(router_ask).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/router/stop",
            post(router_stop).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/technitium", get(names_status))
        .route(
            "/api/apps/technitium/install",
            post(names_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/npm", get(door_status))
        .route(
            "/api/apps/npm/install",
            post(door_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/vaultwarden", get(passwords_status))
        .route(
            "/api/apps/vaultwarden/install",
            post(passwords_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/vaultwarden/close",
            post(passwords_close).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/immich", get(photos_status))
        .route(
            "/api/apps/immich/install",
            post(photos_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/photos/pictures",
            get(picture_album).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/photos/picture",
            get(picture_file).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/jellyfin", get(jellyfin_status))
        .route(
            "/api/apps/jellyfin/install",
            post(jellyfin_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/navidrome", get(music_status))
        .route(
            "/api/apps/navidrome/install",
            post(music_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/music/dj",
            post(music_dj).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/music/listen",
            get(music_listen_status)
                .post(music_listen)
                .layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/music/songs", get(music_songs).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/music/remove", post(music_remove).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/music/gather", post(music_gather).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/karaoke/songs", get(karaoke_songs).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/karaoke/status", get(karaoke_status).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/karaoke/prepare", post(karaoke_prepare).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/karaoke/unqueue", post(karaoke_unqueue).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/karaoke/lyrics", get(karaoke_lyrics).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/karaoke/track", get(karaoke_track).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/apps/papra", get(papers_status))
        .route(
            "/api/apps/papra/install",
            post(papers_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/apps/thunderbird", get(mail_status).layer(axum::middleware::from_fn(|r, n| visitors_without(SHARE_SECRETS, r, n))))
        .route(
            "/api/apps/thunderbird/install",
            post(mail_install).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/{id}/remember",
            post(app_remember).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/signins",
            get(app_signins).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/{id}/forget",
            post(app_forget).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/{id}/stop",
            post(app_stop).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/running",
            get(apps_running).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/{id}/launch",
            post(app_launch).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/apps/{id}/action",
            post(app_action).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/issues", get(issues_list).layer(axum::middleware::from_fn(|r, n| visitors_without(ISSUE_DETAILS, r, n))))
        .route(
            "/api/repair",
            post(repair_run).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/devices", get(devices_view).layer(axum::middleware::from_fn(auth::require_admin)))
        .route(
            "/api/devices/mark",
            post(devices_mark).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/devices/look",
            post(devices_look).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/bluetooth", get(bluetooth_view).layer(axum::middleware::from_fn(auth::require_admin)))
        .route(
            "/api/bluetooth/look",
            post(bluetooth_look).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/bluetooth/pair",
            post(bluetooth_pair).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/bluetooth/connect",
            post(bluetooth_connect).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/bluetooth/disconnect",
            post(bluetooth_disconnect).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/bluetooth/forget",
            post(bluetooth_forget).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/bluetooth/answer",
            post(bluetooth_answer).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/notes",
            get(notes_list)
                .layer(axum::middleware::from_fn(auth::require_admin))
                .post(notes_create.layer(axum::middleware::from_fn(auth::require_admin))),
        )
        .route(
            "/api/notes/{id}",
            axum::routing::put(notes_update)
                .delete(notes_delete)
                .layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/look",
            post(look_around).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route(
            "/api/look/login",
            post(look_login).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/look/saved", get(look_saved).layer(axum::middleware::from_fn(auth::require_admin)))
        .route(
            "/api/look/forget",
            post(look_forget).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .route("/api/look/session", get(look_session).layer(axum::middleware::from_fn(auth::require_admin)))
        .route("/api/look/files", get(look_files))
        .route(
            "/api/look/browse",
            post(look_browse).layer(axum::middleware::from_fn(auth::require_admin)),
        )
        .with_state({
            let mut store = Store::load();
            crate::storage::adopt_connected();
            crate::storage::ensure_shares(&mut store);
            crate::smb::bootstrap(&mut store);
            let state = AppState {
                inventory: Inventory::detect(),
                store: Arc::new(Mutex::new(store)),
            };
            tokio::spawn(watch_disks(state.clone()));
            // The router forgets a request after an hour; ask again while
            // Keel is asking at all.
            tokio::spawn(async {
                loop {
                    let _ = tokio::task::spawn_blocking(crate::router::renew).await;
                    tokio::time::sleep(crate::router::RENEW_EVERY).await;
                }
            });
            // Picture copies on the files disk: clean them a while after
            // start, then once a day.
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_secs(10 * 60)).await;
                loop {
                    let _ = tokio::task::spawn_blocking(crate::gallery::tidy_previews).await;
                    tokio::time::sleep(std::time::Duration::from_secs(24 * 60 * 60)).await;
                }
            });
            tokio::spawn(async {
                let _ = tokio::task::spawn_blocking(|| {
                    if let Err(message) = crate::memory::guard() {
                        eprintln!("keel: memory guard: {message}");
                    }
                    if crate::firewall::wanted() {
                        let _ = crate::firewall::enable(&local_addresses());
                    }
                })
                .await;
            });
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_secs(15 * 60)).await;
                loop {
                    crate::auto_updates::run().await;
                    tokio::time::sleep(std::time::Duration::from_secs(24 * 60 * 60)).await;
                }
            });
            crate::names::open_shared();
            state
        })
        .fallback_service(ServeDir::new(web))
        // Scripts and styles named by fingerprint may be kept for good; the
        // pages that name them are checked every time.
        .layer(axum::middleware::from_fn(crate::assets::versioned))
        // Everything else keel serves is local and live. A cached GUI is
        // always wrong here: after an update the appliance's own kiosk would
        // keep drawing the previous version's pages from disk cache.
        // "no-cache" still allows revalidation, so unchanged files come back
        // as 304.
        .layer(axum::middleware::from_fn(no_cache));

    let bind = std::env::var("KEEL_BIND").unwrap_or_else(|_| "127.0.0.1".into());
    let addr: SocketAddr = format!("{bind}:{port}")
        .parse()
        .unwrap_or_else(|_| panic!("invalid KEEL_BIND address: {bind}"));
    if !addr.ip().is_loopback() && !crate::auth::token_configured() {
        panic!("KEEL_ADMIN_TOKEN is required when KEEL_BIND is not loopback");
    }
    let listener = TcpListener::bind(addr).await.expect("bind");
    let tls_app = app.clone();
            tokio::spawn(crate::locked::serve(tls_app));
            tokio::spawn(crate::phone::serve());
            tokio::spawn(crate::recordings::serve());
    eprintln!("keel listening on http://{addr}");
    if crate::auth::loopback_trusted() {
        eprintln!("keel trusts loopback requests without a token (local console)");
    }
    // Connect info is what lets `auth::require_admin` tell a local kiosk request
    // from a LAN one. Without it every request looks remote and the console
    // kiosk is locked out of its own appliance.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .expect("serve");
}

async fn no_cache(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    // A picture copy asked for by version may be kept; it says so itself.
    if !response.headers().contains_key(axum::http::header::CACHE_CONTROL) {
        response.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        );
    }
    response
}

async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        name: "keel",
        version: env!("CARGO_PKG_VERSION"),
        uptime_ms: STARTED.get().map(|t| t.elapsed().as_millis()).unwrap_or(0),
        inventory: Inventory::detect().label(),
        can_install: crate::installer::available(),
    })
}

async fn system() -> (
    [(axum::http::header::HeaderName, HeaderValue); 1],
    Json<SystemSnapshot>,
) {
    let t0 = Instant::now();
    let snap = tokio::task::spawn_blocking(collect_system)
        .await
        .unwrap_or_else(|_| SystemSnapshot::empty());
    let ms = t0.elapsed();
    (timing_header(ms), Json(snap))
}

async fn disks(
    State(state): State<AppState>,
) -> (
    [(axum::http::header::HeaderName, HeaderValue); 1],
    Json<Vec<Disk>>,
) {
    let t0 = Instant::now();
    let list = state.inventory.disks().await;
    (timing_header(t0.elapsed()), Json(list))
}

async fn pools(State(state): State<AppState>) -> Json<Vec<Pool>> {
    Json(state.store.lock().await.pools.clone())
}

async fn pools_create(
    State(state): State<AppState>,
    Json(req): Json<NewPool>,
) -> Result<Json<Pool>, (StatusCode, String)> {
    state
        .store
        .lock()
        .await
        .add_pool(req)
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

async fn shares(State(state): State<AppState>) -> Json<Vec<ShareView>> {
    let shares = state.store.lock().await.shares.clone();
    Json(
        tokio::task::spawn_blocking({
            let shares = shares.clone();
            move || crate::smb::decorate(&shares)
        })
        .await
        .unwrap_or_else(|_| crate::smb::decorate(&shares)),
    )
}

async fn shares_create(
    State(state): State<AppState>,
    Json(req): Json<NewShare>,
) -> Result<Json<ShareView>, (StatusCode, String)> {
    let mut store = state.store.lock().await;
    let share = store
        .add_share(req)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let shares = store.shares.clone();
    drop(store);
    let views = tokio::task::spawn_blocking({
        let shares = shares.clone();
        move || {
            crate::smb::apply(&shares);
            crate::smb::decorate(&shares)
        }
    })
    .await
    .unwrap_or_else(|_| crate::smb::decorate(&shares));
    let view = views
        .into_iter()
        .find(|item| item.name == share.name)
        .ok_or_else(|| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "share was saved but not listed".into(),
            )
        })?;
    Ok(Json(view))
}

async fn folders_home(
    State(state): State<AppState>,
) -> Json<crate::folders::FolderHome> {
    let shares = state.store.lock().await.shares.clone();
    Json(
        tokio::task::spawn_blocking(move || crate::folders::home(&shares))
            .await
            .expect("folder list"),
    )
}

async fn folders_list(
    State(state): State<AppState>,
    Query(query): Query<crate::folders::ListQuery>,
) -> Result<Json<crate::folders::Listing>, (StatusCode, Json<serde_json::Value>)> {
    let shares = state.store.lock().await.shares.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::folders::list(&shares, &query.share, &query.path)
    })
    .await
    .unwrap_or_else(|_| Err("Keel could not open that folder. Reload the page.".into()));
    match result {
        Ok(listing) => Ok(Json(listing)),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

#[derive(Deserialize)]
struct SectionRequest {
    name: String,
}

async fn folders_section(
    State(state): State<AppState>,
    Json(req): Json<SectionRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let created = tokio::task::spawn_blocking(move || crate::storage::add_section(&req.name))
        .await
        .unwrap_or_else(|_| Err("Keel could not make that section. Try again.".into()));
    let share = match created {
        Ok(share) => share,
        Err(message) => return storage_reply(Err(message)),
    };
    let saved = {
        let mut store = state.store.lock().await;
        store.insert_share(share.clone())
    };
    if let Err(message) = saved {
        let path = share.path;
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir(path)).await;
        return storage_reply(Err(message));
    }
    let shares = state.store.lock().await.shares.clone();
    let message = format!(
        "{} is ready. A computer opens it the same way as Documents.",
        share.name
    );
    let _ = tokio::task::spawn_blocking(move || crate::smb::apply(&shares)).await;
    storage_reply(Ok(message))
}

async fn folders_file(
    State(state): State<AppState>,
    Query(query): Query<crate::folders::ListQuery>,
) -> Result<Response, (StatusCode, String)> {
    let shares = state.store.lock().await.shares.clone();
    let opened = tokio::task::spawn_blocking(move || {
        crate::folders::open_download(&shares, &query.share, &query.path)
    })
    .await
    .unwrap_or_else(|_| Err("Keel could not download that file. Try again.".into()))
    .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    let header = crate::folders::attachment_header(&opened.name);
    let file = tokio::fs::File::from_std(opened.file);
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
    Response::builder()
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(CONTENT_DISPOSITION, header)
        .header(CONTENT_LENGTH, opened.len.to_string())
        .body(body)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Keel could not download that file. Try again.".into()))
}

async fn folders_mkdir(
    State(state): State<AppState>,
    Json(req): Json<crate::folders::MakeRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let shares = state.store.lock().await.shares.clone();
    let name = req.name.clone();
    let result = tokio::task::spawn_blocking(move || {
        let path = crate::folders::make_folder(&shares, &req.share, &req.path, &req.name)?;
        crate::storage::give_to_owner(&path);
        Ok(format!("{name} is ready."))
    })
    .await
    .unwrap_or_else(|_| Err("Keel could not make that folder. Try again.".into()));
    storage_reply(result)
}

async fn folders_copy(
    State(state): State<AppState>,
    Json(req): Json<crate::folders::TransferRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    folder_transfer(state, req, false).await
}

async fn folders_move(
    State(state): State<AppState>,
    Json(req): Json<crate::folders::TransferRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    folder_transfer(state, req, true).await
}

async fn folders_delete(
    State(state): State<AppState>,
    Json(req): Json<crate::folders::DeleteRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let shares = state.store.lock().await.shares.clone();
    let music = in_music_library(&req.share, &req.path);
    let result = tokio::task::spawn_blocking(move || crate::folders::delete_item(&shares, &req.share, &req.path))
        .await
        .unwrap_or_else(|_| Err("Keel could not delete that. Try again.".into()));
    if result.is_ok() && music {
        tokio::spawn(crate::dj::rescan());
    }
    storage_reply(result)
}

/// Songs live in a folder named Music, on its own or inside Media.
fn in_music_library(share: &str, path: &str) -> bool {
    let path = path.trim().trim_matches('/');
    share == "Music"
        || path == "Music"
        || path.starts_with("Music/")
        || path == "Media/Music"
        || path.starts_with("Media/Music/")
}

async fn folder_transfer(
    state: AppState,
    req: crate::folders::TransferRequest,
    remove_source: bool,
) -> (StatusCode, Json<serde_json::Value>) {
    let shares = state.store.lock().await.shares.clone();
    let verb = if remove_source { "Moved." } else { "Copied." };
    let result = tokio::task::spawn_blocking(move || {
        let path = if remove_source {
            crate::folders::move_item(
                &shares,
                &req.from_share,
                &req.from_path,
                &req.to_share,
                &req.to_path,
            )
        } else {
            crate::folders::copy_item(
                &shares,
                &req.from_share,
                &req.from_path,
                &req.to_share,
                &req.to_path,
            )
        }?;
        crate::storage::give_to_owner(&path);
        Ok(verb.to_string())
    })
    .await
    .unwrap_or_else(|_| Err("Keel could not finish that. Try again.".into()));
    storage_reply(result)
}

fn power_state() -> Power {
    let idle = IDLE.load(Ordering::Relaxed);
    Power {
        policy: "overlay-floor",
        mode: if idle { "idle" } else { "active" },
        host_sleep_allowed: false,
        services_stopped: idle,
        overlay_required: true,
        why: "Idle keeps the host on and the selected overlay running so you can open files and the GUI when you are not at home. The rest of the catalog is installed, not running — like an OS with apps closed. keel stays up as the small control plane. Host S3 is off: that would kill the overlay and the file path.",
    }
}

async fn wake_view() -> Json<serde_json::Value> {
    Json(crate::wake::view())
}

async fn wake_prepare() -> Json<serde_json::Value> {
    let result = tokio::task::spawn_blocking(crate::wake::prepare)
        .await
        .unwrap_or_else(|_| Err("Wake stayed as it was.".into()));
    match result {
        Ok(message) => Json(serde_json::json!({ "ok": true, "message": message })),
        Err(message) => Json(serde_json::json!({ "ok": false, "message": message })),
    }
}

async fn power() -> Json<Power> {
    Json(power_state())
}

async fn power_idle() -> Json<Power> {
    IDLE.store(true, Ordering::Relaxed);
    Json(power_state())
}

async fn power_active() -> Json<Power> {
    IDLE.store(false, Ordering::Relaxed);
    Json(power_state())
}

fn power_command(verb: &str, done: &str, word: &str) -> (StatusCode, Json<serde_json::Value>) {
    if !cfg!(target_os = "linux") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": format!("{word} is available on the Keel Linux appliance, not this development host.") })),
        );
    }
    match std::process::Command::new("systemctl").arg(verb).spawn() {
        Ok(_) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": done }))),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": format!("Could not start {}: {error}", word.to_lowercase()) }))),
    }
}

async fn shutdown() -> (StatusCode, Json<serde_json::Value>) {
    power_command("poweroff", "Keel is shutting down.", "Shutdown")
}

async fn restart() -> (StatusCode, Json<serde_json::Value>) {
    power_command("reboot", "Keel is restarting. This page comes back in about a minute.", "Restart")
}

/// Once a minute: offer or hide folders when a disk comes or goes, and start
/// the daily copy when it is due.
async fn watch_disks(state: AppState) {
    let mut seen: Vec<bool> = Vec::new();
    loop {
        let _ = tokio::task::spawn_blocking(crate::storage::adopt_connected).await;
        let now: Vec<bool> = crate::storage::ROLES
            .iter()
            .map(|role| crate::storage::mounted(role.id))
            .collect();
        if now != seen {
            seen = now;
            let shares = {
                let mut store = state.store.lock().await;
                crate::storage::ensure_shares(&mut store);
                store.shares.clone()
            };
            let _ = tokio::task::spawn_blocking(move || crate::smb::apply(&shares)).await;
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
        if crate::copies::due() {
            let _ = tokio::task::spawn_blocking(crate::copies::run_now).await;
        }
        let _ = tokio::task::spawn_blocking(crate::storage::keep_run_roomy).await;
        let _ = tokio::task::spawn_blocking(crate::jitsi::close_if_quiet).await;
        let _ = tokio::task::spawn_blocking(crate::recordings::tidy).await;
        let _ = tokio::task::spawn_blocking(crate::devices::look_if_due).await;
        let _ = tokio::task::spawn_blocking(crate::dj_listen::nightly).await;
        if crate::copies::computer_due() {
            let _ = tokio::task::spawn_blocking(crate::copies::copy_computer).await;
        }
        if crate::phone::wanted() {
            let text = tokio::task::spawn_blocking(|| {
                let reds: Vec<crate::phone::Note> = crate::storage::issues()
                    .into_iter()
                    .filter(|issue| issue.severity == "red")
                    .map(|issue| crate::phone::note(&issue.title, &issue.why, &issue.evidence))
                    .collect();
                crate::phone::take_new(&reds)
            })
            .await
            .ok()
            .flatten();
            if let Some(text) = text {
                crate::phone::publish(&text);
            }
        }
    }
}

async fn storage_view(State(state): State<AppState>) -> Json<crate::storage::StorageView> {
    let disks = state.inventory.disks().await;
    Json(
        tokio::task::spawn_blocking(move || crate::storage::view(disks))
            .await
            .expect("storage view"),
    )
}

fn storage_reply(result: Result<String, String>) -> (StatusCode, Json<serde_json::Value>) {
    match result {
        Ok(message) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message }))),
        Err(message) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        ),
    }
}

async fn storage_keep(
    State(state): State<AppState>,
    Json(req): Json<crate::storage::KeepRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let result = tokio::task::spawn_blocking(move || crate::storage::keep(&req.path, &req.kind))
        .await
        .unwrap_or_else(|_| Err("The disk job stopped unexpectedly.".into()));
    if result.is_ok() {
        let mut store = state.store.lock().await;
        crate::storage::ensure_shares(&mut store);
        let shares = store.shares.clone();
        drop(store);
        let _ = tokio::task::spawn_blocking(move || crate::smb::apply(&shares)).await;
    }
    storage_reply(result)
}

async fn storage_prepare(
    State(state): State<AppState>,
    Json(req): Json<crate::storage::PrepareRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let disks = state.inventory.disks().await;
    let result = tokio::task::spawn_blocking(move || crate::storage::prepare(&req, &disks))
        .await
        .unwrap_or_else(|_| Err("The disk job stopped unexpectedly.".into()));
    if result.is_ok() {
        let mut store = state.store.lock().await;
        crate::storage::ensure_shares(&mut store);
        let shares = store.shares.clone();
        drop(store);
        let _ = tokio::task::spawn_blocking(move || crate::smb::apply(&shares)).await;
    }
    storage_reply(result)
}

async fn storage_owner(
    State(state): State<AppState>,
    Json(req): Json<crate::storage::OwnerRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let shares = state.store.lock().await.shares.clone();
    let result = tokio::task::spawn_blocking(move || {
        let dirs: Vec<String> = shares
            .iter()
            .filter(|share| !share.read_only && crate::smb::available(share))
            .map(|share| share.path.clone())
            .filter(|path| path.starts_with('/'))
            .collect();
        let result = crate::storage::set_owner(&req, &dirs);
        if result.is_ok() {
            crate::smb::apply(&shares);
        }
        result
    })
    .await
    .unwrap_or_else(|_| Err("Setting the name stopped unexpectedly.".into()));
    storage_reply(result)
}

async fn storage_sleep_try(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    let disks = state.inventory.disks().await;
    let result = tokio::task::spawn_blocking(move || crate::spindown::try_once(&disks))
        .await
        .unwrap_or_else(|_| Err("The sleep try stopped. The disks stay spinning.".into()));
    storage_reply(result)
}

async fn storage_copy_computer() -> (StatusCode, Json<serde_json::Value>) {
    let result = tokio::task::spawn_blocking(crate::copies::copy_computer)
        .await
        .unwrap_or_else(|_| Err("The copy of this computer stopped.".into()));
    storage_reply(result)
}

async fn storage_copy_now() -> (StatusCode, Json<serde_json::Value>) {
    if !crate::copies::can_run() {
        return storage_reply(Err(
            "Copy needs the Files disk and at least one copy disk connected.".into(),
        ));
    }
    if crate::copies::running() {
        return storage_reply(Err("A copy is already running.".into()));
    }
    tokio::task::spawn_blocking(crate::copies::run_now);
    storage_reply(Ok("Copy started. This page shows when it is done.".into()))
}

async fn catalog_list() -> Json<Vec<Guest>> {
    let idle = IDLE.load(Ordering::Relaxed);
    Json(crate::catalog::guests(idle))
}

async fn issues_list(State(state): State<AppState>) -> Json<IssuesReport> {
    let idle = IDLE.load(Ordering::Relaxed);
    let store = state.store.lock().await;
    let mut report = crate::issues::report(
        idle,
        state.inventory,
        store.pools.len() + crate::storage::prepared_roles().len(),
        store.shares.len(),
    );
    let mut extra = crate::storage::issues();
    extra.extend(crate::devices::issues());
    report.red |= extra.iter().any(|issue| issue.severity == "red");
    report.items.splice(0..0, extra);
    Json(report)
}

#[derive(Deserialize)]
struct DeviceMark {
    key: String,
    label: Option<String>,
    known: Option<bool>,
    watched: Option<bool>,
}

async fn devices_mark(Json(ask): Json<DeviceMark>) -> (StatusCode, Json<serde_json::Value>) {
    let done = tokio::task::spawn_blocking(move || crate::devices::mark(&ask.key, ask.label.as_deref(), ask.known, ask.watched)).await;
    match done {
        Ok(Ok(report)) => (StatusCode::OK, Json(serde_json::to_value(report).unwrap_or_default())),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "message": "Keel could not keep that." }))),
    }
}

async fn devices_view() -> Json<crate::devices::Report> {
    Json(crate::devices::saved())
}

#[derive(serde::Deserialize)]
struct BluetoothMac {
    mac: String,
}

#[derive(serde::Deserialize)]
struct BluetoothAnswer {
    answer: String,
}

fn bluetooth_ok(report: crate::bluetooth::Report) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(serde_json::to_value(report).unwrap_or_else(|_| serde_json::json!({ "message": "Bluetooth did not answer." }))),
    )
}

fn bluetooth_err(message: String) -> (StatusCode, Json<serde_json::Value>) {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "message": message })))
}

async fn bluetooth_view() -> Json<crate::bluetooth::Report> {
    Json(tokio::task::spawn_blocking(crate::bluetooth::view).await.unwrap_or_else(|_| crate::bluetooth::Report {
        message: "Bluetooth did not answer.".into(),
        state: "idle".into(),
        code: String::new(),
        ask: String::new(),
        mac: String::new(),
        devices: Vec::new(),
    }))
}

async fn bluetooth_look() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    bluetooth_call(tokio::task::spawn_blocking(crate::bluetooth::look).await)
}

async fn bluetooth_pair(Json(body): Json<BluetoothMac>) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    bluetooth_call(tokio::task::spawn_blocking(move || crate::bluetooth::pair(&body.mac)).await)
}

async fn bluetooth_connect(Json(body): Json<BluetoothMac>) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    bluetooth_call(tokio::task::spawn_blocking(move || crate::bluetooth::connect(&body.mac)).await)
}

async fn bluetooth_disconnect(Json(body): Json<BluetoothMac>) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    bluetooth_call(tokio::task::spawn_blocking(move || crate::bluetooth::disconnect(&body.mac)).await)
}

async fn bluetooth_forget(Json(body): Json<BluetoothMac>) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    bluetooth_call(tokio::task::spawn_blocking(move || crate::bluetooth::forget(&body.mac)).await)
}

async fn bluetooth_answer(Json(body): Json<BluetoothAnswer>) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match tokio::task::spawn_blocking(move || crate::bluetooth::answer(&body.answer)).await {
        Ok(Ok(())) => Ok((StatusCode::OK, Json(serde_json::json!({ "ok": true })))),
        Ok(Err(message)) => Err(bluetooth_err(message)),
        Err(_) => Err(bluetooth_err("Bluetooth did not answer.".into())),
    }
}

fn bluetooth_call(
    done: Result<Result<crate::bluetooth::Report, String>, tokio::task::JoinError>,
) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match done {
        Ok(Ok(report)) => Ok(bluetooth_ok(report)),
        Ok(Err(message)) => Err(bluetooth_err(message)),
        Err(_) => Err(bluetooth_err("Bluetooth did not answer.".into())),
    }
}

fn devices_problem(message: String) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "ok": false, "message": message })),
    )
}

async fn devices_look() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    let result = tokio::task::spawn_blocking(crate::devices::look).await;
    match result {
        Ok(Ok(report)) => {
            let value = serde_json::to_value(report).unwrap_or_else(|_| {
                serde_json::json!({ "message": "Keel could not see the house network." })
            });
            Ok((StatusCode::OK, Json(value)))
        }
        Ok(Err(message)) => Err(devices_problem(message)),
        Err(_) => Err(devices_problem("Keel could not see the house network.".into())),
    }
}

async fn repair_run(Json(req): Json<RepairRequest>) -> Json<RepairResult> {
    if req.id == "house-only" {
        let addresses = local_addresses();
        return Json(
            tokio::task::spawn_blocking(move || match crate::firewall::enable(&addresses) {
                Ok(message) => RepairResult {
                    ok: true,
                    id: "house-only".into(),
                    message,
                },
                Err(message) => RepairResult {
                    ok: false,
                    id: "house-only".into(),
                    message,
                },
            })
            .await
            .unwrap_or_else(|_| RepairResult {
                ok: false,
                id: "house-only".into(),
                message: "The firewall did not change. The page stays as it was.".into(),
            }),
        );
    }
    if req.id == "empty-run" {
        let (ok, message) = tokio::task::spawn_blocking(crate::storage::empty_run)
            .await
            .unwrap_or_else(|_| (false, "Keel could not empty the temporary space.".into()));
        return Json(RepairResult {
            ok,
            id: "empty-run".into(),
            message,
        });
    }
    if req.id.starts_with("restart-") {
        return Json(
            tokio::task::spawn_blocking(move || crate::services::restart(&req.id))
                .await
                .unwrap_or_else(|_| RepairResult {
                    ok: false,
                    id: "restart".into(),
                    message: "Could not start the service restart.".into(),
                }),
        );
    }
    Json(crate::issues::apply(&req.id))
}

async fn installer_status(State(state): State<AppState>) -> Json<crate::model::InstallerStatus> {
    Json(crate::installer::status(state.inventory.disks().await))
}

async fn updates_status() -> Json<crate::updates::UpdateStatus> {
    Json(crate::updates::check().await)
}

async fn updates_progress() -> Json<crate::updates::UpdateProgress> {
    Json(crate::updates::progress())
}

async fn updates_install(
    Json(request): Json<crate::updates::UpdateRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    update_reply(crate::updates::queue_apply(&request.confirmation).await)
}

async fn updates_restore(
    Json(request): Json<crate::updates::UpdateRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    update_reply(crate::updates::queue_restore(&request.confirmation).await)
}

async fn github_token_save(
    Json(request): Json<crate::updates::GithubTokenRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    update_reply(crate::updates::save_github_token(&request.token))
}

async fn github_client_id_save(
    Json(request): Json<crate::updates::GithubClientIdRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    update_reply(crate::updates::save_github_client_id(&request.client_id))
}

async fn github_connect_start() -> Result<Json<crate::github_connect::GithubConnectStatus>, (StatusCode, Json<serde_json::Value>)>
{
    crate::github_connect::start()
        .await
        .map(Json)
        .map_err(|message| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "message": message })),
            )
        })
}

async fn github_connect_poll() -> Result<Json<crate::github_connect::GithubConnectStatus>, (StatusCode, Json<serde_json::Value>)>
{
    crate::github_connect::poll()
        .await
        .map(Json)
        .map_err(|message| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "message": message })),
            )
        })
}

async fn github_connect_cancel() -> Json<crate::github_connect::GithubConnectStatus> {
    Json(crate::github_connect::cancel())
}

#[derive(Deserialize)]
struct GithubAppQuery {
    code: Option<String>,
}

async fn github_app_setup(Query(query): Query<GithubAppQuery>) -> Redirect {
    let Some(code) = query.code.filter(|value| !value.trim().is_empty()) else {
        return Redirect::to("/settings.html?github=missing");
    };
    match crate::github_connect::finish_app(&code).await {
        Ok(_) => Redirect::to("/settings.html?github=ready"),
        Err(_) => Redirect::to("/settings.html?github=failed"),
    }
}

fn update_reply(result: Result<String, String>) -> (StatusCode, Json<serde_json::Value>) {
    match result {
        Ok(message) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "message": message })),
        ),
        Err(message) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        ),
    }
}

async fn installer_progress() -> Json<crate::installer::InstallProgress> {
    Json(crate::installer::progress())
}

async fn installer_plan(
    State(state): State<AppState>,
    Json(plan): Json<InstallerPlan>,
) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    let disks = state.inventory.disks().await;
    crate::installer::start(&plan, &disks)
        .map(|message| {
            (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({ "ok": true, "message": message })),
            )
        })
        .map_err(|message| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "message": message })),
            )
        })
}

async fn jitsi_status() -> Json<crate::jitsi::Status> {
    Json(tokio::task::spawn_blocking(video_view).await.unwrap_or_else(|_| crate::jitsi::view()))
}

/// Video is Galène or Jitsi, by the choice in Settings.
fn video_view() -> crate::jitsi::Status {
    if crate::versions::light("video") {
        crate::galene::view()
    } else {
        crate::jitsi::view()
    }
}

async fn versions_view() -> Json<Vec<crate::versions::Choice>> {
    Json(tokio::task::spawn_blocking(crate::versions::list).await.unwrap_or_default())
}

#[derive(Deserialize)]
struct VersionAsk {
    app: String,
    version: String,
}

async fn versions_choose(Json(ask): Json<VersionAsk>) -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(move || crate::versions::choose(&ask.app, &ask.version)).await {
        Ok(Ok(message)) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message }))),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": "Keel could not keep that." }))),
    }
}

async fn jitsi_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    let started = if crate::versions::light("video") { crate::galene::start() } else { crate::jitsi::start() };
    match started {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

async fn jitsi_close() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    let closed = tokio::task::spawn_blocking(|| if crate::versions::light("video") { crate::galene::close() } else { crate::jitsi::close() }).await;
    match closed {
        Ok(Ok(status)) => Ok((
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
            })),
        )),
        Ok(Err(message)) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
        Err(_) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": "Keel could not close Video. Try Close again." })),
        )),
    }
}

/// Passwords never go to a visitor who has not signed in.
const SHARE_SECRETS: &[&str] = &["password"];
/// Disk names and sizes stay for Home; where they sit on the system does not.
const DISK_PLACES: &[&str] = &["path", "mount", "uuid"];
/// Repair's titles stay for Home; the details behind them do not.
const ISSUE_DETAILS: &[&str] = &["evidence"];

/// For a visitor who has not signed in, the answer is sent without `keys`,
/// wherever they sit in it. A signed-in person gets it whole.
async fn visitors_without(keys: &'static [&'static str], request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let allowed = auth::allowed(&request);
    let response = next.run(request).await;
    if allowed {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024 * 1024).await else {
        return axum::response::IntoResponse::into_response((StatusCode::INTERNAL_SERVER_ERROR, "Keel could not read that."));
    };
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    without_keys(&mut value, keys);
    parts.headers.remove(CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(serde_json::to_vec(&value).unwrap_or_default()))
}

fn without_keys(value: &mut serde_json::Value, keys: &[&str]) {
    match value {
        serde_json::Value::Object(map) => {
            for key in keys {
                map.remove(*key);
            }
            for inner in map.values_mut() {
                without_keys(inner, keys);
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|inner| without_keys(inner, keys)),
        _ => {}
    }
}

async fn spare_view() -> Json<crate::copies::Spare> {
    Json(tokio::task::spawn_blocking(crate::copies::spare).await.unwrap_or_default())
}

async fn spare_restore() -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(crate::copies::restore).await {
        Ok(Ok(message)) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message }))),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": "Keel could not bring this computer back. Try again." }))),
    }
}

async fn router_view() -> Json<crate::router::View> {
    let public = crate::router::public_address().await;
    Json(
        tokio::task::spawn_blocking(move || crate::router::check(public))
            .await
            .unwrap_or_default(),
    )
}

/// After the router changes, the firewall follows, when it is on.
async fn refresh_firewall() {
    if crate::firewall::wanted() {
        let addresses = local_addresses();
        let _ = tokio::task::spawn_blocking(move || crate::firewall::enable(&addresses)).await;
    }
}

async fn router_ask() -> (StatusCode, Json<serde_json::Value>) {
    let asked = tokio::task::spawn_blocking(crate::router::ask)
        .await
        .unwrap_or_else(|_| Err("Keel could not ask the router. Try again.".into()));
    refresh_firewall().await;
    match asked {
        Ok(view) => (StatusCode::OK, Json(serde_json::json!({ "ok": view.asked, "message": view.note, "forwarded": view.forwarded }))),
        Err(message) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
    }
}

async fn router_stop() -> (StatusCode, Json<serde_json::Value>) {
    let stopped = tokio::task::spawn_blocking(crate::router::stop)
        .await
        .unwrap_or_else(|_| Err("Keel could not reach the router. Try again.".into()));
    refresh_firewall().await;
    match stopped {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": "Keel stopped asking the router. The ports close at the router." }))),
        Err(message) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
    }
}

async fn logs_view() -> Json<serde_json::Value> {
    let text = tokio::task::spawn_blocking(crate::logs::recent)
        .await
        .unwrap_or_else(|_| "Keel could not read the logs.".into());
    Json(serde_json::json!({ "text": text }))
}

async fn names_status() -> Json<crate::names::Status> {
    Json(crate::names::names_view())
}

async fn names_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    open_program(crate::names::names_start())
}

async fn door_status() -> Json<crate::names::Status> {
    Json(crate::names::door_view())
}

async fn door_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    open_program(crate::names::door_start())
}

async fn passwords_status() -> Json<crate::passwords::Status> {
    Json(crate::passwords::view())
}

async fn passwords_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    password_program(crate::passwords::start(false))
}

async fn passwords_close() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    password_program(crate::passwords::start(true))
}

async fn owned_view() -> Json<crate::owned::Owned> {
    Json(crate::owned::view())
}

async fn owned_save(
    Json(body): Json<crate::owned::SaveRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match crate::owned::save(&body.name) {
        Ok(owned) => Ok((
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "name": owned.name,
                "photos": owned.photos,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

async fn mail_status() -> Json<crate::mail::Status> {
    Json(crate::mail::view())
}

async fn mail_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match crate::mail::start() {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
                "password": status.password,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

async fn papers_status() -> Json<crate::papers::Status> {
    Json(crate::papers::view())
}

async fn papers_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match crate::papers::start() {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

async fn photos_status() -> Json<crate::photos::Status> {
    Json(crate::photos::view())
}

async fn picture_album(Query(query): Query<AlbumQuery>) -> Json<crate::gallery::Album> {
    Json(tokio::task::spawn_blocking(move || {
        if query.category.is_empty() {
            crate::gallery::album()
        } else {
            crate::gallery::open_category(&query.category)
        }
    })
    .await
    .unwrap_or_else(|_| crate::gallery::Album {
        categories: Vec::new(),
        pictures: Vec::new(),
        message: "Keel could not open the pictures.".into(),
    }))
}

#[derive(Deserialize, Default)]
struct AlbumQuery {
    #[serde(default)]
    category: String,
}

#[derive(Deserialize)]
struct PictureQuery {
    path: String,
    #[serde(default)]
    small: String,
    #[serde(default)]
    size: String,
    /// The picture's version. With it, the browser may keep the copy.
    #[serde(default)]
    v: String,
    /// Save the picture or video itself, instead of showing a copy.
    #[serde(default)]
    download: String,
}

async fn picture_file(
    Query(query): Query<PictureQuery>,
    request: axum::extract::Request,
) -> Result<Response, (StatusCode, String)> {
    use crate::gallery::Size;
    let refused = |message: String| (StatusCode::BAD_REQUEST, message);
    let size = if query.small == "1" || query.size == "small" {
        Some(Size::Small)
    } else if query.size == "grid" {
        Some(Size::Grid)
    } else if query.size == "screen" {
        Some(Size::Screen)
    } else {
        None
    };
    let asked = Instant::now();
    let Some(size) = size else {
        // The picture or video itself. Videos need to start part way through.
        let path = query.path.clone();
        if query.download == "1" {
            let saved = tokio::task::spawn_blocking(move || crate::gallery::open_original(&path))
                .await
                .unwrap_or_else(|_| Err("Keel could not download that picture.".into()))
                .map_err(refused)?;
            let header = crate::folders::attachment_header(&saved.name);
            let file = tokio::fs::File::from_std(saved.file);
            let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
            return Response::builder()
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(CONTENT_DISPOSITION, header)
                .header(CONTENT_LENGTH, saved.len.to_string())
                .body(body)
                .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Keel could not download that picture.".to_string()));
        }
        let full = tokio::task::spawn_blocking(move || crate::gallery::original(&path))
            .await
            .unwrap_or_else(|_| Err("Keel could not open that picture.".into()))
            .map_err(refused)?;
        let response = tower::ServiceExt::oneshot(tower_http::services::ServeFile::new(full), request)
            .await
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Keel could not open that picture.".to_string()))?;
        return Ok(response.map(Body::new));
    };
    let path = query.path.clone();
    let plan = tokio::task::spawn_blocking(move || crate::gallery::plan_copy(&path, size))
        .await
        .unwrap_or_else(|_| Err("Keel could not open that picture.".into()))
        .map_err(refused)?;
    answer_copy(plan, &query.v, asked).await
}

#[derive(Deserialize)]
struct FolderPictureQuery {
    share: String,
    path: String,
    #[serde(default)]
    size: String,
    #[serde(default)]
    v: String,
}

/// A preview of a picture anywhere in Files.
async fn folders_picture(
    State(state): State<AppState>,
    Query(query): Query<FolderPictureQuery>,
) -> Result<Response, (StatusCode, String)> {
    use crate::gallery::Size;
    let asked = Instant::now();
    let size = match query.size.as_str() {
        "screen" => Size::Screen,
        "small" => Size::Small,
        _ => Size::Grid,
    };
    let shares = state.store.lock().await.shares.clone();
    let (share, path) = (query.share.clone(), query.path.clone());
    let plan = tokio::task::spawn_blocking(move || {
        let full = crate::folders::file_path(&shares, &share, &path)?;
        crate::gallery::plan_copy_file(full, &format!("{share}/{path}"), size)
    })
    .await
    .unwrap_or_else(|_| Err("Keel could not open that picture.".into()))
    .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    answer_copy(plan, &query.v, asked).await
}

/// Makes the copy if it is not there yet, then sends it. If the page stops
/// waiting, this request is dropped and so is its place in the line.
async fn answer_copy(
    plan: crate::gallery::CopyPlan,
    v: &str,
    asked: Instant,
) -> Result<Response, (StatusCode, String)> {
    let refused = |message: String| (StatusCode::BAD_REQUEST, message);
    let written = if plan.ready {
        false
    } else {
        crate::gallery::queue_copies(&plan)
            .await
            .unwrap_or_else(|_| Err("Keel could not make a small copy of that picture.".into()))
            .map_err(refused)?
    };
    let opened = tokio::task::spawn_blocking(move || crate::gallery::finish_copy(&plan, written))
        .await
        .unwrap_or_else(|_| Err("Keel could not open that picture.".into()))
        .map_err(refused)?;
    let keep = if v.is_empty() {
        "no-cache"
    } else {
        "private, max-age=31536000, immutable"
    };
    let file = tokio::fs::File::from_std(opened.file);
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
    // How long this copy took, waiting included, for anyone measuring.
    let took = format!("copy;dur={:.1};desc=\"{}\"", asked.elapsed().as_secs_f64() * 1000.0, if written { "made" } else { "kept" });
    Response::builder()
        .header(CONTENT_TYPE, opened.kind)
        .header(CONTENT_LENGTH, opened.len.to_string())
        .header(axum::http::header::CACHE_CONTROL, keep)
        .header("server-timing", took)
        .body(body)
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Keel could not open that picture.".into(),
            )
        })
}

async fn music_status() -> Json<crate::music::Status> {
    Json(crate::music::view())
}

async fn music_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match crate::music::start() {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
                "allowed": status.allowed,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

/// The DJ: a Party, Dinner, or Focus list in Music.
async fn music_dj(Json(ask): Json<crate::dj::Ask>) -> (StatusCode, Json<serde_json::Value>) {
    match crate::dj::make(ask).await {
        Ok(made) => (StatusCode::OK, Json(serde_json::json!(made))),
        Err(message) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
    }
}

#[derive(Deserialize)]
struct SongQuery {
    path: String,
}

#[derive(Deserialize)]
struct SongsAsk {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    path: String,
}

/// The Songs page: every song in Music, and how many wait elsewhere in Media.
async fn music_songs() -> (StatusCode, Json<serde_json::Value>) {
    let strays = tokio::task::spawn_blocking(crate::music_library::strays).await.unwrap_or_default();
    match crate::dj::library().await {
        Ok(songs) => {
            let mut list: Vec<serde_json::Value> = songs
                .into_iter()
                .filter(|s| !s.path.is_empty())
                .map(|s| serde_json::json!({ "path": s.path, "title": s.title, "artist": s.artist, "seconds": s.seconds }))
                .collect();
            list.sort_by_key(|s| (s["artist"].as_str().unwrap_or("").to_lowercase(), s["title"].as_str().unwrap_or("").to_lowercase()));
            (StatusCode::OK, Json(serde_json::json!({ "ok": true, "songs": list, "elsewhere": strays.len() })))
        }
        Err(message) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message, "elsewhere": strays.len() }))),
    }
}

/// Moves a song out of Music into Media/Music/.trash.
async fn music_remove(Json(ask): Json<SongsAsk>) -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(move || crate::music_library::remove(&ask.path)).await {
        Ok(Ok(message)) => {
            crate::dj::rescan().await;
            (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message })))
        }
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": "Keel could not remove that song." }))),
    }
}

/// Brings songs kept elsewhere in Media into Media/Music.
async fn music_gather() -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(crate::music_library::gather).await {
        Ok(Ok(message)) => {
            crate::dj::rescan().await;
            (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message })))
        }
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": "Keel could not move the songs." }))),
    }
}

/// Karaoke's list: every song, and whether it can be sung yet.
async fn karaoke_songs() -> (StatusCode, Json<serde_json::Value>) {
    match crate::karaoke::songs().await {
        Ok(songs) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "songs": songs, "status": crate::karaoke::status() }))),
        Err(message) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
    }
}

async fn karaoke_status() -> Json<crate::karaoke::Status> {
    Json(tokio::task::spawn_blocking(crate::karaoke::status).await.unwrap_or_default())
}

/// Tag songs to prepare: Keel takes the singer out in the background.
async fn karaoke_prepare(Json(ask): Json<SongsAsk>) -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(move || crate::karaoke::prepare(&ask.paths)).await {
        Ok(Ok(message)) => (StatusCode::ACCEPTED, Json(serde_json::json!({ "ok": true, "message": message }))),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": "Keel could not tag those songs." }))),
    }
}

async fn karaoke_unqueue(Json(ask): Json<SongsAsk>) -> Json<serde_json::Value> {
    let _ = tokio::task::spawn_blocking(move || crate::karaoke::unqueue(&ask.path)).await;
    Json(serde_json::json!({ "ok": true }))
}

async fn karaoke_lyrics(Query(query): Query<SongQuery>) -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(move || crate::karaoke::lyrics(&query.path)).await.ok().flatten() {
        Some(lines) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "lines": lines }))),
        None => (StatusCode::NOT_FOUND, Json(serde_json::json!({ "ok": false, "message": "This song has no timed lyrics." }))),
    }
}

/// The song without its singer. Served in parts, so the player can skip.
async fn karaoke_track(Query(query): Query<SongQuery>, request: axum::extract::Request) -> Result<Response, (StatusCode, String)> {
    let file = tokio::task::spawn_blocking(move || crate::karaoke::track_file(&query.path))
        .await
        .ok()
        .flatten()
        .ok_or((StatusCode::NOT_FOUND, "This song is not prepared for Karaoke yet.".to_string()))?;
    let response = tower::ServiceExt::oneshot(tower_http::services::ServeFile::new(file), request)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Keel could not open that song.".to_string()))?;
    Ok(response.map(Body::new))
}

/// How far Keel has got listening to the songs in Media/Music.
async fn music_listen_status() -> Json<crate::dj_listen::Status> {
    Json(tokio::task::spawn_blocking(crate::dj_listen::view).await.unwrap_or_default())
}

/// Listen: measure the songs not heard yet, in the background.
async fn music_listen() -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(crate::dj_listen::start).await {
        Ok(Ok(status)) => (StatusCode::ACCEPTED, Json(serde_json::json!(status))),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "state": "error", "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "state": "error", "message": "Keel could not start listening." }))),
    }
}

async fn jellyfin_status() -> Json<crate::jellyfin::Status> {
    Json(crate::jellyfin::view())
}

async fn jellyfin_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match crate::jellyfin::start() {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
                "allowed": status.allowed,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

async fn photos_install() -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match crate::photos::start() {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
                "local": status.local,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

fn password_program(
    result: Result<crate::passwords::Status, String>,
) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match result {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
                "signups_open": status.signups_open,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

fn open_program(
    result: Result<crate::names::Status, String>,
) -> Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match result {
        Ok(status) => Ok((
            if status.ready { StatusCode::OK } else { StatusCode::ACCEPTED },
            Json(serde_json::json!({
                "ok": true,
                "ready": status.ready,
                "address": status.address,
                "message": status.message,
                "state": status.state,
                "percent": status.percent,
            })),
        )),
        Err(message) => Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )),
    }
}

async fn apps_list() -> Json<Vec<crate::apps::AppManifest>> {
    let idle = IDLE.load(Ordering::Relaxed);
    Json(crate::apps::manifests(idle))
}

async fn apps_choose(
    Json(req): Json<crate::apps::ChooseRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    tokio::task::spawn_blocking(move || crate::apps::choose(&req.ids))
        .await
        .unwrap_or_else(|_| Err("Keel could not save that choice.".into()))
        .map(|ids| Json(serde_json::json!({ "ok": true, "ids": ids })))
        .map_err(|message| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "message": message })),
            )
        })
}

#[derive(Deserialize)]
struct RememberAsk {
    user: String,
    password: String,
}

/// "Sign in once": Keel keeps an app's sign-in when the app accepts it.
async fn app_remember(Path(id): Path<String>, Json(ask): Json<RememberAsk>) -> (StatusCode, Json<serde_json::Value>) {
    match crate::launch::remember(&id, &ask.user, &ask.password).await {
        Ok(message) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message }))),
        Err(message) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
    }
}

async fn app_signins() -> Json<Vec<crate::launch::RememberedSignIn>> {
    Json(crate::launch::remembered_signins())
}

async fn app_forget(Path(id): Path<String>) -> (StatusCode, Json<serde_json::Value>) {
    match crate::launch::forget_signin(&id) {
        Ok(message) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message }))),
        Err(message) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": message }))),
    }
}

/// Close: stop an app until Open.
async fn app_stop(Path(id): Path<String>) -> (StatusCode, Json<serde_json::Value>) {
    match tokio::task::spawn_blocking(move || crate::launch::stop(&id)).await {
        Ok(Ok(message)) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "message": message }))),
        Ok(Err(message)) => (StatusCode::CONFLICT, Json(serde_json::json!({ "ok": false, "message": message }))),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": "Keel could not close that app." }))),
    }
}

async fn apps_running() -> Json<Vec<&'static str>> {
    Json(tokio::task::spawn_blocking(crate::launch::running).await.unwrap_or_default())
}

/// Open: the address the Keel window loads for an app that is running.
async fn app_launch(Path(id): Path<String>, headers: axum::http::HeaderMap) -> (StatusCode, Json<crate::launch::Launch>) {
    let Some(host) = crate::launch::browser_host(&headers) else {
        return (StatusCode::BAD_REQUEST, Json(crate::launch::Launch { message: "Keel could not tell which address this page is on.".into(), ..Default::default() }));
    };
    let answer = tokio::task::spawn_blocking(move || {
        let (ready, address) = match id.as_str() {
            "photos" => { let s = crate::photos::view(); (s.ready, s.address) }
            "watch" => { let s = crate::jellyfin::view(); (s.ready, s.address) }
            "music" => { let s = crate::music::view(); (s.ready, s.address) }
            "papers" => { let s = crate::papers::view(); (s.ready, s.address) }
            "mail" => { let s = crate::mail::view(); (s.ready, s.address) }
            "passwords" => { let s = crate::passwords::view(); (s.ready, s.address) }
            "video" => { let s = video_view(); (s.ready, s.address) }
            _ => (false, String::new()),
        };
        if !ready {
            let title = crate::launch::app(&id).map(|a| a.title).unwrap_or("That app");
            return crate::launch::Launch { message: format!("{title} is not open yet."), ..Default::default() };
        }
        crate::launch::launch(&id, &host, &address)
    })
    .await
    .unwrap_or_default();
    let code = if answer.ok { StatusCode::OK } else { StatusCode::CONFLICT };
    (code, Json(answer))
}

async fn app_action(
    Path(id): Path<String>,
    Json(req): Json<crate::apps::ActionRequest>,
) -> Json<RepairResult> {
    let fallback_id = id.clone();
    Json(
        tokio::task::spawn_blocking(move || crate::apps::action(&id, &req.action))
            .await
            .unwrap_or_else(|_| RepairResult {
                ok: false,
                id: fallback_id,
                message: "Could not start the app action.".into(),
            }),
    )
}

async fn notes_list(State(state): State<AppState>) -> Json<Vec<Note>> {
    Json(state.store.lock().await.notes.clone())
}

async fn notes_create(
    State(state): State<AppState>,
    Json(req): Json<NewNote>,
) -> Result<Json<Note>, (StatusCode, String)> {
    state
        .store
        .lock()
        .await
        .add_note(req)
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

async fn notes_update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<NewNote>,
) -> Result<Json<Note>, (StatusCode, String)> {
    state
        .store
        .lock()
        .await
        .update_note(&id, req)
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

async fn notes_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .store
        .lock()
        .await
        .delete_note(&id)
        .map(|_| StatusCode::NO_CONTENT)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

async fn look_around(
    State(state): State<AppState>,
    Json(req): Json<crate::discover::LookRequest>,
) -> Result<Json<crate::discover::LookReport>, (StatusCode, String)> {
    let mut report = crate::discover::look(&req.host)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    report.note = match state
        .store
        .lock()
        .await
        .remember_look(&report.host, &report.why, &report.hits)
    {
        Ok(()) => "Saved. This page shows what answered, so you do not look again.".into(),
        Err(err) => format!("Keel saw that computer but could not save it. {err}"),
    };
    Ok(Json(report))
}

async fn look_saved(State(state): State<AppState>) -> Json<crate::remote::SavedRemotes> {
    Json(state.store.lock().await.saved_remote.clone())
}

async fn look_forget(
    State(state): State<AppState>,
    Json(req): Json<crate::remote::ForgetHost>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .store
        .lock()
        .await
        .forget_host(&req)
        .map(|_| StatusCode::NO_CONTENT)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

async fn look_login(
    State(state): State<AppState>,
    Json(req): Json<crate::remote::LoginRequest>,
) -> Result<Json<crate::remote::LoginReport>, (StatusCode, String)> {
    let (report, session) = crate::remote::login(&req)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let mut store = state.store.lock().await;
    store.remember_remote(&req);
    store.live = session;
    Ok(Json(report))
}

async fn look_session(State(state): State<AppState>) -> Json<crate::files::SessionStatus> {
    Json(crate::files::session_status(
        state.store.lock().await.live.as_ref(),
    ))
}

async fn look_files(
    State(state): State<AppState>,
) -> Result<Json<crate::files::FilesReport>, (StatusCode, String)> {
    let session = state.store.lock().await.live.clone().ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            "sign in to Proxmox on Pools first".to_string(),
        )
    })?;
    crate::files::inventory(&session)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

async fn look_browse(
    State(state): State<AppState>,
    Json(req): Json<crate::files::BrowseRequest>,
) -> Result<Json<crate::files::BrowseReport>, (StatusCode, String)> {
    let session = state.store.lock().await.live.clone();
    crate::files::browse(session.as_ref(), &req)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

async fn power_opportunities() -> Json<Vec<Opportunity>> {
    let idle = IDLE.load(Ordering::Relaxed);
    let snap = tokio::task::spawn_blocking(collect_system)
        .await
        .unwrap_or_else(|_| SystemSnapshot::empty());
    Json(crate::advisor::opportunities(idle, snap.cpu_pct))
}

async fn overlay_status() -> Json<crate::overlay::Status> {
    Json(
        tokio::task::spawn_blocking(crate::overlay::status)
            .await
            .unwrap_or_else(|_| crate::overlay::Status {
                provider: crate::overlay::Provider::Unknown,
                state: crate::overlay::State::Unavailable,
                control_url: None,
                overlay_ip: None,
                dns_name: None,
                client_installed: false,
                why: "Could not collect overlay status.".into(),
                locked_page: None,
            }),
    )
}

async fn services_status() -> Json<Vec<crate::services::ServiceStatus>> {
    Json(
        tokio::task::spawn_blocking(crate::services::core_status)
            .await
            .unwrap_or_default(),
    )
}

async fn network_ports() -> Json<Vec<crate::services::PortStatus>> {
    Json(
        tokio::task::spawn_blocking(crate::services::port_status)
            .await
            .unwrap_or_default(),
    )
}

async fn overlay_progress() -> Json<crate::overlay::InstallProgress> {
    Json(crate::overlay::install_progress())
}

async fn overlay_install() -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    tokio::task::spawn_blocking(crate::overlay::install_client)
        .await
        .unwrap_or_else(|_| Err("Keel could not install the Away program.".into()))
        .map(|message| Json(serde_json::json!({ "ok": true, "message": message })))
        .map_err(|message| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "message": message })),
            )
        })
}

async fn phone_view() -> Json<serde_json::Value> {
    Json(crate::phone::view())
}

async fn phone_on() -> Json<serde_json::Value> {
    let setup = tokio::task::spawn_blocking(crate::phone::enable)
        .await
        .unwrap_or_else(|_| Err("The phone stayed as it was.".into()));
    match setup {
        Ok(message) => {
            crate::phone::kick();
            if crate::firewall::wanted() {
                let addresses = local_addresses();
                let _ = tokio::task::spawn_blocking(move || crate::firewall::enable(&addresses)).await;
            }
            let pending = tokio::task::spawn_blocking(|| {
                let reds: Vec<crate::phone::Note> = crate::storage::issues()
                    .into_iter()
                    .filter(|issue| issue.severity == "red")
                    .map(|issue| crate::phone::note(&issue.title, &issue.why, &issue.evidence))
                    .collect();
                crate::phone::take_new(&reds)
            })
            .await
            .ok()
            .flatten();
            if let Some(text) = pending {
                crate::phone::publish(&text);
            }
            Json(serde_json::json!({ "ok": true, "message": message }))
        }
        Err(message) => Json(serde_json::json!({ "ok": false, "message": message })),
    }
}

async fn overlay_lock() -> Json<serde_json::Value> {
    let locked = tokio::task::spawn_blocking(crate::locked::lock)
        .await
        .unwrap_or_else(|_| Err("The page stayed as it was.".into()));
    match locked {
        Ok(message) => {
            crate::locked::kick();
            if crate::firewall::wanted() {
                let addresses = local_addresses();
                let _ = tokio::task::spawn_blocking(move || crate::firewall::enable(&addresses)).await;
            }
            Json(serde_json::json!({ "ok": true, "message": message }))
        }
        Err(message) => Json(serde_json::json!({ "ok": false, "message": message })),
    }
}

async fn overlay_enroll(
    Json(req): Json<crate::overlay::EnrollRequest>,
) -> Json<crate::overlay::EnrollResult> {
    Json(
        tokio::task::spawn_blocking(|| crate::overlay::enroll(req))
            .await
            .unwrap_or_else(|_| crate::overlay::EnrollResult {
                ok: false,
                provider: crate::overlay::Provider::Unknown,
                message: "Could not start overlay enrollment.".into(),
            }),
    )
}

fn timing_header(d: Duration) -> [(axum::http::header::HeaderName, HeaderValue); 1] {
    let val = HeaderValue::from_str(&format!("{}ms", d.as_millis().max(1)))
        .unwrap_or(HeaderValue::from_static("1ms"));
    [(
        axum::http::header::HeaderName::from_static("server-timing"),
        val,
    )]
}

/// One reader kept between calls. CPU use is the change since the last
/// reading, so a fresh reader always says 0%; keeping it gives a real figure.
static SYSTEM_READER: std::sync::Mutex<Option<(System, Instant)>> = std::sync::Mutex::new(None);

fn collect_system() -> SystemSnapshot {
    let mut guard = SYSTEM_READER.lock().unwrap_or_else(|poison| poison.into_inner());
    let (sys, last) = guard.get_or_insert_with(|| {
        // Two readings must be a moment apart; only the very first call waits.
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        let at = Instant::now() - sysinfo::MINIMUM_CPU_UPDATE_INTERVAL;
        (sys, at)
    });
    // Calls close together share the last reading.
    if last.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
        sys.refresh_cpu_usage();
        *last = Instant::now();
    }
    sys.refresh_memory();
    // Only Keel's own entry, not every program on the computer.
    let pid = Pid::from_u32(std::process::id());
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    let rss = sys.process(pid).map(|p| p.memory()).unwrap_or(0);

    let addresses = local_addresses();
    let port = std::env::var("KEEL_PORT").ok().and_then(|value| value.parse().ok()).unwrap_or(9478);
    let others: Vec<std::net::Ipv4Addr> = addresses.iter().filter_map(|text| text.parse().ok()).collect();
    SystemSnapshot {
        hostname: System::host_name().unwrap_or_else(|| "keel".into()),
        os: System::long_os_version().unwrap_or_else(|| std::env::consts::OS.into()),
        platform: std::env::consts::OS,
        addresses,
        page: crate::router::page_address(crate::router::house_address(), &others, port).unwrap_or_default(),
        cpu_pct: sys.global_cpu_usage(),
        mem_used: sys.used_memory(),
        mem_total: sys.total_memory(),
        daemon_rss: rss,
        cores: sys.cpus().len() as u32,
    }
}

/// The addresses another computer on the house network can use to reach this
/// machine. Link-local and loopback are dropped: they are noise to the owner,
/// who is being told "type this into your browser".
fn local_addresses() -> Vec<String> {
    let networks = Networks::new_with_refreshed_list();
    let mut found: Vec<String> = networks
        .iter()
        .flat_map(|(_, data)| data.ip_networks())
        .filter_map(|net| match net.addr {
            IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified() => {
                Some(v4.to_string())
            }
            _ => None,
        })
        .collect();
    found.sort();
    found.dedup();
    found
}
