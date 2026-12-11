set -uo pipefail
# Keel listens to a batch of songs: Essentia measures each one on this
# computer, with no network, and writes what it heard to /out/<n>.json.
image=docker.io/mtgupf/essentia:latest
out=/var/lib/keel/dj/work
music=/srv/keel/files/Media/Music
case "$(uname -m)" in
  x86_64|amd64) ;;
  *) echo "Listening to songs needs a PC-type Keel computer. Lists here use the songs' tags." >&2; exit 2 ;;
esac
install -d -m 0700 /var/lib/keel/dj "$out"
rm -f "$out"/*.json
cat > "$out/todo.txt" <<'KEEL_DJ_TODO_END'
__KEEL_TODO__
KEEL_DJ_TODO_END
if ! podman image exists "$image" >/dev/null 2>&1; then
  podman pull "$image" >"$out/pull.log" 2>&1 || { echo "Keel could not download the listening program. Check the network and try again." >&2; exit 1; }
fi
nice -n 15 podman run --rm --replace --name keel-music-listen --network none --memory=1g --cpus=1 \
  -v "$music:/music:ro" -v "$out:/out" "$image" \
  sh -c 'tab=$(printf "\t"); while IFS="$tab" read -r n f; do [ -n "$n" ] || continue; timeout 300 essentia_streaming_extractor_music "/music/$f" "/out/$n.json" >/dev/null 2>&1 || true; done < /out/todo.txt' \
  >"$out/run.log" 2>&1 || { echo "The listening program stopped. Check Logs." >&2; exit 1; }
echo ok
