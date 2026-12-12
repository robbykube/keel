set -uo pipefail
cfg=/var/lib/navidrome
music=/srv/keel/files/Media/Music
log="$cfg/setup.log"
image=docker.io/deluan/navidrome:latest
fail() { echo "$1" >&2; exit 1; }
if [ ! -d /srv/keel/files/Media ]; then
  fail "Set up the Files disk first. Music lives in Media/Music."
fi
# Music stays locked. Another computer can look inside and cannot add or
# remove anything. The Files page deletes what is inside.
install -d -m 0755 "$cfg" "$music" /run/keel
# Songs belong to Music, not Watch: Watch (Jellyfin) skips a folder that holds
# a file named .ignore.
[ -f "$music/.ignore" ] || : > "$music/.ignore"
if ! command -v podman >/dev/null 2>&1 || ! command -v curl >/dev/null 2>&1 || ! command -v openssl >/dev/null 2>&1; then
  apt-get update -o Acquire::ForceIPv4=true >"$log" 2>&1 || fail "Keel could not download Music. Check the network and try again."
  DEBIAN_FRONTEND=noninteractive apt-get install -y -o Acquire::ForceIPv4=true podman curl openssl >"$log" 2>&1 || fail "Keel could not install Music. Try Open again."
fi
podman image exists "$image" >/dev/null 2>&1 || podman pull "$image" >"$log" 2>&1 || fail "Keel could not download Music. Check the network and try again."
podman network exists keel-music >/dev/null 2>&1 || podman network create keel-music >"$log" 2>&1 || fail "Keel could not start Music. Try Open again."
podman rm -f keel-music >/dev/null 2>&1 || true
podman run -d --name keel-music --memory=512m --restart unless-stopped \
  --network keel-music \
  -p 127.0.0.1:4533:4533 \
  -e ND_MUSICFOLDER=/music \
  -e ND_DATAFOLDER=/data \
  -e ND_SCANSCHEDULE=1h \
  -e ND_SESSIONTIMEOUT=720h \
  -e ND_ENABLEINSIGHTSCOLLECTOR=false \
  -e ND_SUBSONIC_DEFAULTREPORTREALPATH=true \
  -v "$cfg:/data" \
  -v "$music:/music:ro" \
  "$image" >"$log" 2>&1 || fail "Keel could not start Music. Try Open again."
podman network connect keel-music keel-door >"$log" 2>&1 || true
ok=0
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do
  code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 3 http://127.0.0.1:4533/ping || true)
  case "$code" in
    2*) ok=1; break ;;
  esac
  sleep 2
done
[ "$ok" = 1 ] || fail "Music did not answer. Try Open again."
# The first time, Keel makes the house account itself, so Open signs in.
# Navidrome takes its first account only while it has none.
signin=/var/lib/keel/signin/music.json
if [ ! -f "$signin" ]; then
  account=$(openssl rand -hex 12)
  code=$(curl -sS -o /dev/null --max-time 15 -w '%{http_code}' -X POST http://127.0.0.1:4533/auth/createAdmin \
    -H 'Content-Type: application/json' \
    -d "{\"username\":\"house\",\"password\":\"$account\"}" || true)
  case "$code" in
    2*)
      install -d -m 0700 /var/lib/keel/signin
      umask 077
      printf '{"user":"house","password":"%s"}\n' "$account" > "$signin"
      chmod 0600 "$signin"
      ;;
  esac
fi
cat > /etc/systemd/system/keel-music.service <<'EOF'
[Unit]
Description=Keel Music
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/bin/podman start keel-music
ExecStop=/usr/bin/podman stop -t 20 keel-music
[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload >>"$log" 2>&1 || fail "Keel could not load the Music service."
systemctl enable keel-music.service >>"$log" 2>&1 || fail "Keel could not enable Music to stay on."
podman stop -t 20 keel-music >>"$log" 2>&1 || true
systemctl restart keel-music.service >>"$log" 2>&1 || fail "Keel could not keep Music running. Check Logs."
touch "$cfg/installed"
