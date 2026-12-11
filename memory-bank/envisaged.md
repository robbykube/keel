# Envisaged (not v0)

Stay a curated appliance. Do not become TrueNAS, Unraid CA, or a second Proxmox.

## Pillars worth building

1. **Power advisor (while working)** — busy vs parked: CPU, disk I/O, Jitsi conferences, Immich jobs, backup window. Explain each save. Auto only if safe.
2. **Warm-on-demand catalog** — hitting `photos.*` starts Immich; empty Jitsi stays down. Idle floor remains Tailscale + keel so files still open from away.
3. **Intranet doctor** — one page: LAN IP:port, Tailscale IP, Technitium name, NPM name, hairpin test, 22/445/9478. The usual homelab failure, made obvious.
4. **Integrity without a science project** — snapshots on a clock, scrub on a clock, SMART as health, one “yesterday’s files” restore. Not every ZFS knob.
5. **Backup as a window** — the nightly copy runs, then stops. Same pattern as the power advisor. Proxmox Backup Server is not a Keel app.
6. **Shares that explain ACLs** — guest / user / group in words, copy-paste `\\lan-ip\share` **and** `\\tailscale-ip\share` (or MagicDNS). Same door at home and away.
7. **Watt + latency budget on the dashboard** — RAPL or a cheap meter if we have it; daemon RSS; API timing. Speed and energy as one product.
8. **One Update** — Omarchy-style: catalog + keel + host patches, rollback if the pool is fine.
9. **Presence** — phone on LAN or Tailscale → raise a small Active set; gone → decay back to floor. Not a full home-automation suite.
10. **Pool placement guard** — refuse NAS data on 81%-full `local`; want passthrough or a dedicated vdev.
11. **Overlay as the away file path** — tight Tailscale (or successor) relationship: join on first boot, show overlay address next to every share, Samba on that NIC. Swap the brand, keep the job.
12. **Optional sleep + Pi wake** — Rest stays default. Settings may offer sleep/soft-off on the EliteDesk while a Raspberry Pi keeps Away and sends WoL. Outages: BIOS power-on after AC. Plan: [wake-and-sleep.md](wake-and-sleep.md).
13. **Music that keeps playing on a phone** — Watch (Jellyfin web) on Android/Brave plays the current song with the screen off, then stops at the next song: the tab goes silent between tracks and gets frozen before Jellyfin starts the next one. No extra app for the user. Two paths: (a) our own full music player page — one `<audio>` element reused, whole queue fetched up front, next src set in `ended` with no network call, Media Session for lock-screen controls; the work is browsing/search/artwork, not playback. (b) Navidrome as the music app (light, music-only, web player built for music). **Chosen 2026-12-11:** the demo kept playing next songs with the screen off on Android/Brave. Move music out of Watch (music in Watch was confusing anyway); Watch stays films/shows.
13a. **Delete songs from Music** (asked 2026-12-11) — Navidrome cannot delete songs, and Keel mounts `Media/Music` read-only into it. Today: delete the file in Files (`Media/Music`); Music drops it at its next scan (hourly). Wanted: a Remove button in Keel's Music view that deletes the file on the host (to a trash folder first) and asks Navidrome to rescan.
14. **Music DJ** — step 1 built 2026-12-11 (`src/dj.rs`, `POST /api/music/dj`, "Make a list" on the Music card): reads every song from Navidrome's Subsonic API (genre, year, bpm tag, plays, hearts), scores for Party/Dinner/Focus, caps each artist, orders calm → peak → calm, saves as "Keel · Party" etc. (replaced each time). Untested against real Navidrome. Lists fill slot by slot along an energy curve (Party: warm 0.5 → peak 0.92 at 70% → slow 0.3 at the end, so calm danceable songs belong; only undanceable steady genres are left out). Step 2 built same day (`src/dj_listen.rs`, `dj-listen.sh`, `/api/music/listen`, "Listen to songs" on the card): Essentia (`mtgupf/essentia`, x86 only, `--network none`, nice, 1 CPU) measures tempo, danceability, loudness, key in batches of 20; notes in `/var/lib/keel/dj/heard.json` by path inside Media/Music (size+mtime, failures noted). Songs matched via Navidrome real paths (`ND_SUBSONIC_DEFAULTREPORTREALPATH=true`). Ordering also rewards close tempo and Camelot-neighbour keys. Music AI built same day (`src/dj_ai.py` + `dj-ai.sh`, run by Listen after Essentia): stock `python:3.11-slim` container, venv + models in `/var/lib/keel/dj/ai` (one-time `fetch` with network: torch CPU, `essentia-tensorflow`, `transformers`; Essentia Discogs-EffNet heads for happy/sad/relaxed/aggressive/party/danceable/instrumental + discogs400 styles; CLAP `laion/larger_clap_music`). Listening and typed-word lookups run `--network none`, offline env. Gate: x86_64 and ≥6 GB RAM. Lists: Party, Dinner, Focus, Romance, Sleep, or typed words (CLAP closeness picks the pool; words like sleep/love/party choose the curve, else held at the matches' energy). Model file names, head schemas and pip installs are from documentation — untested on the box. Not yet: nightly listen for new songs; lyrics (LRCLIB opt-in, local theme tagging). — playlists that flow instead of random shuffle. Navidrome already has hand-built playlists, smart playlists (`.nsp` rules on tags: genre, year, BPM, rating, play count, loved — check exact field names) and picks up `.m3u` files in the music folder. Tags are usually messy and lack tempo/energy, so: (1) Keel scans songs locally once in the background (tempo, energy, danceability, rough mood/key; open-source analysis, no outside service — skip Last.fm "similar" agents, they send listening off the house); only new songs after that. (2) Keel never touches `Media/Music` songs; it writes `.m3u` playlists that Navidrome imports. (3) Lists are ordered, not shuffled: Party = high energy, warm → peak → wind down, neighbouring songs close in tempo and compatible key; also Dinner, Focus. (4) A Music card asks in words: "Make a 2-hour party list", "more 90s". Step 1 is the real work (tool choice, speed on a small computer, where results live). Cheaper first version: tags + play counts only, noticeably less smart.

## AI Suite (later)

Optional bundle to Loom/Chef. Local Repair must work first. See health-and-repair.md.

## Explicitly not keel

Parked product thoughts live in `E:\Personal Projects\ideas` (video brand/SaaS, thin files app). They are not Keel work.

- Hypervisor UI (rok stays Proxmox)
- Plugin bazaar
- Second OpenCloud (SMB is the file path; a web files UI is an idea note, not the catalog)
- Host S3 **alone** as the energy strategy (no always-on Away helper / wake path). Optional sleep *with* a Pi wake floor is planned — see wake-and-sleep.md.
- TUI admin
- Running Chef/Loom on the NAS
