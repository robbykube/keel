set -uo pipefail
# Keel's music helper (dj_ai.py) in a container. fetch downloads the program
# and its models once, with the network. listen and text never use it.
mode='__KEEL_MODE__'
image=docker.io/library/python:3.11-slim
ai=/var/lib/keel/dj/ai
out=/var/lib/keel/dj/work
music=/srv/keel/files/Media/Music
case "$(uname -m)" in
  x86_64|amd64) ;;
  *) echo "The music AI needs a PC-type Keel computer." >&2; exit 2 ;;
esac
install -d -m 0700 /var/lib/keel/dj "$ai" "$ai/models" "$ai/hf" "$out"
cat > "$ai/dj_ai.py" <<'KEEL_DJ_AI_END'
__KEEL_HELPER__
KEEL_DJ_AI_END
if ! podman image exists "$image" >/dev/null 2>&1; then
  podman pull "$image" >"$ai/pull.log" 2>&1 || { echo "Keel could not download the music AI. Check the network and try again." >&2; exit 1; }
fi
offline="-e HF_HUB_OFFLINE=1 -e TRANSFORMERS_OFFLINE=1 --network none"
install -d -m 0700 "$ai/torch"
case "$mode" in
  karaoke-fetch)
    [ -f "$ai/ready" ] || { echo "Press Listen to songs on the Music card first; Karaoke uses the same music AI." >&2; exit 1; }
    nice -n 15 podman run --rm --replace --name keel-music-karaoke-fetch --memory=3g -v "$ai:/ai" -e TORCH_HOME=/ai/torch "$image" \
      sh -c '/ai/venv/bin/pip install -q --disable-pip-version-check torchaudio --index-url https://download.pytorch.org/whl/cpu &&
        /ai/venv/bin/pip install -q --disable-pip-version-check demucs lameenc &&
        /ai/venv/bin/python /ai/dj_ai.py karaoke-fetch' >"$ai/karaoke-fetch.log" 2>&1 \
      || { tail -n 3 "$ai/karaoke-fetch.log" >&2; echo "Keel could not download the Karaoke part of the music AI. Try again." >&2; exit 1; }
    touch "$ai/karaoke-ready"
    echo ok
    ;;
  karaoke)
    [ -f "$ai/karaoke-ready" ] || { echo "The Karaoke part of the music AI is not downloaded yet." >&2; exit 1; }
    # Its own work folder, so Karaoke and Listen can run at the same time.
    out=/var/lib/keel/karaoke/work
    install -d -m 0700 /var/lib/keel/karaoke "$out"
    rm -f "$out"/*.mp3 "$out"/*.part
    cat > "$out/todo.txt" <<'KEEL_DJ_TODO_END'
__KEEL_TODO__
KEEL_DJ_TODO_END
    # shellcheck disable=SC2086
    nice -n 15 podman run --rm --replace --name keel-music-karaoke $offline --memory=4g --cpus=2 \
      -v "$ai:/ai:ro" -v "$music:/music:ro" -v "$out:/out" -e TORCH_HOME=/ai/torch "$image" \
      /ai/venv/bin/python /ai/dj_ai.py karaoke >"$out/karaoke.log" 2>&1 \
      || { tail -n 3 "$out/karaoke.log" >&2; echo "Taking the singer out stopped. Check Logs." >&2; exit 1; }
    echo ok
    ;;
  fetch)
    nice -n 15 podman run --rm --replace --name keel-music-ai-fetch --memory=3g -v "$ai:/ai" -e HF_HOME=/ai/hf -e KEEL_MODELS=/ai/models "$image" \
      sh -c '[ -x /ai/venv/bin/python ] || python -m venv /ai/venv
        /ai/venv/bin/pip install -q --disable-pip-version-check torch --index-url https://download.pytorch.org/whl/cpu &&
        /ai/venv/bin/pip install -q --disable-pip-version-check "numpy<2" essentia-tensorflow transformers &&
        /ai/venv/bin/python /ai/dj_ai.py fetch' >"$ai/fetch.log" 2>&1 \
      || { tail -n 3 "$ai/fetch.log" >&2; echo "Keel could not download the music AI. Try Listen again." >&2; exit 1; }
    touch "$ai/ready"
    echo ok
    ;;
  listen)
    [ -f "$ai/ready" ] || { echo "The music AI is not downloaded yet." >&2; exit 1; }
    rm -f "$out"/*.json
    cat > "$out/todo.txt" <<'KEEL_DJ_TODO_END'
__KEEL_TODO__
KEEL_DJ_TODO_END
    # shellcheck disable=SC2086
    nice -n 15 podman run --rm --replace --name keel-music-ai $offline --memory=3g --cpus=1 \
      -v "$ai:/ai:ro" -v "$music:/music:ro" -v "$out:/out" -e HF_HOME=/ai/hf -e KEEL_MODELS=/ai/models "$image" \
      /ai/venv/bin/python /ai/dj_ai.py listen >"$out/ai.log" 2>&1 \
      || { tail -n 3 "$out/ai.log" >&2; echo "The music AI stopped. Check Logs." >&2; exit 1; }
    echo ok
    ;;
  text)
    [ -f "$ai/ready" ] || { echo "The music AI is not downloaded yet. Press Listen to songs first." >&2; exit 1; }
    cat > "$out/query.txt" <<'KEEL_DJ_QUERY_END'
__KEEL_QUERY__
KEEL_DJ_QUERY_END
    # shellcheck disable=SC2086
    nice -n 5 podman run --rm --replace --name keel-music-words $offline --memory=3g \
      -v "$ai:/ai:ro" -v "$out:/out" -e HF_HOME=/ai/hf -e KEEL_MODELS=/ai/models "$image" \
      /ai/venv/bin/python /ai/dj_ai.py text 2>"$out/text.log" | grep '^place ' | tail -n 1 \
      || { tail -n 3 "$out/text.log" >&2; exit 1; }
    ;;
esac
