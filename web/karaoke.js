// Karaoke: the song list (ready, can be prepared, not ready) and the stage
// that plays a song without its singer while its lyrics light up.

const $ = (id) => document.getElementById(id);
let songs = [];
const tagged = new Set();
let upNext = [];
let lines = [];
let playing = null;
let statusTimer = 0;

function escapeHtml(value) {
  return String(value ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function minutes(seconds) {
  const s = Math.max(0, Math.round(Number(seconds) || 0));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function name(song) {
  return `<span class="k-song"><strong>${escapeHtml(song.title || song.path)}</strong> <span class="meta">${escapeHtml(song.artist)} · ${minutes(song.seconds)}</span></span>`;
}

const WAITING_WORDS = { queued: "Tagged, waiting", preparing: "Preparing now", failed: "Could not prepare" };

function shown() {
  const find = $("k-find").value.trim().toLowerCase();
  return find ? songs.filter((s) => `${s.title} ${s.artist}`.toLowerCase().includes(find)) : songs;
}

function paint() {
  const list = shown();
  const ready = list.filter((s) => s.state === "ready");
  const prepare = list.filter((s) => ["prepare", "queued", "preparing", "failed"].includes(s.state));
  const not = list.filter((s) => s.state === "none" || s.state === "plain");
  $("k-ready-count").textContent = ready.length ? `${ready.length}` : "";
  $("k-prepare-count").textContent = prepare.length ? `${prepare.length}` : "";
  $("k-not-count").textContent = not.length ? `${not.length}` : "";
  $("k-ready").innerHTML = ready.length
    ? ready.map((s) => `<li>${name(s)}<span class="k-acts"><button type="button" data-sing="${escapeHtml(s.path)}">Sing</button><button type="button" class="texty" data-queue="${escapeHtml(s.path)}">Sing next</button></span></li>`).join("")
    : `<li class="meta">None yet. Tag songs below to prepare them.</li>`;
  $("k-prepare-list").innerHTML = prepare.length
    ? prepare.map((s) => {
      if (s.state === "prepare" || s.state === "failed") {
        const on = tagged.has(s.path) ? " checked" : "";
        const failed = s.state === "failed" ? ` <span class="pill idle">${WAITING_WORDS.failed}</span>` : "";
        return `<li><label class="k-tag"><input type="checkbox" data-tag="${escapeHtml(s.path)}"${on} /> ${name(s)}</label>${failed}</li>`;
      }
      const untag = s.state === "queued" ? `<button type="button" class="texty" data-untag="${escapeHtml(s.path)}">Untag</button>` : "";
      return `<li>${name(s)}<span class="k-acts"><span class="pill">${WAITING_WORDS[s.state]}</span>${untag}</span></li>`;
    }).join("")
    : `<li class="meta">Nothing to prepare.</li>`;
  $("k-not").innerHTML = not.length
    ? not.map((s) => `<li aria-disabled="true">${name(s)}<span class="meta k-why">${escapeHtml(s.note)}</span></li>`).join("")
    : `<li class="meta">Every song has timed lyrics.</li>`;
  $("k-prepare").disabled = !tagged.size;
  $("k-prepare").textContent = tagged.size ? `Prepare ${tagged.size} tagged song${tagged.size === 1 ? "" : "s"}` : "Prepare tagged songs";
}

async function load() {
  try {
    const res = await fetch("/api/karaoke/songs", { credentials: "same-origin" });
    if (res.status === 401) {
      location.href = `/login.html?next=${encodeURIComponent(location.pathname)}`;
      return;
    }
    const data = await res.json();
    if (!data.ok) {
      $("k-status").textContent = data.message || "Keel could not read the songs.";
      return;
    }
    songs = data.songs || [];
    for (const path of [...tagged]) {
      if (!songs.some((s) => s.path === path && (s.state === "prepare" || s.state === "failed"))) tagged.delete(path);
    }
    paintStatus(data.status || {});
    paint();
  } catch (err) {
    $("k-status").textContent = String(err);
  }
}

function paintStatus(status) {
  $("k-status").textContent = status.message || (songs.length ? `${songs.length} songs in Music.` : "No songs in Music yet.");
  window.clearTimeout(statusTimer);
  // While Keel prepares, the list catches up every half minute.
  if (status.preparing) statusTimer = window.setTimeout(load, 30000);
}

async function post(path, body) {
  const res = await fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return res.json().catch(() => ({}));
}

$("k-find").addEventListener("input", paint);

$("k-prepare").addEventListener("click", async () => {
  const paths = [...tagged];
  if (!paths.length) return;
  $("k-prepare").disabled = true;
  const data = await post("/api/karaoke/prepare", { paths });
  $("k-status").textContent = data.message || "Keel could not tag those songs.";
  if (data.ok) tagged.clear();
  await load();
});

$("k-tag-all").addEventListener("click", () => {
  for (const s of shown()) if (s.state === "prepare") tagged.add(s.path);
  paint();
});

document.querySelector("main").addEventListener("change", (event) => {
  const box = event.target.closest("input[data-tag]");
  if (!box) return;
  if (box.checked) tagged.add(box.dataset.tag);
  else tagged.delete(box.dataset.tag);
  paint();
});

document.querySelector("main").addEventListener("click", async (event) => {
  const sing = event.target.closest("button[data-sing]");
  if (sing) return singSong(sing.dataset.sing);
  const queue = event.target.closest("button[data-queue]");
  if (queue) {
    upNext.push(queue.dataset.queue);
    queue.textContent = "Added";
    if (!playing) singSong(upNext.shift());
    return;
  }
  const untag = event.target.closest("button[data-untag]");
  if (untag) {
    await post("/api/karaoke/unqueue", { path: untag.dataset.untag });
    await load();
  }
});

// The stage.
const audio = $("k-audio");

async function singSong(path) {
  const song = songs.find((s) => s.path === path);
  if (!song) return;
  playing = song;
  $("k-stage").hidden = false;
  $("k-title").textContent = song.title || song.path;
  $("k-artist").textContent = song.artist || "";
  lines = [];
  showLines(-1);
  $("k-current").textContent = "Loading the words.";
  try {
    const res = await fetch(`/api/karaoke/lyrics?path=${encodeURIComponent(path)}`, { credentials: "same-origin" });
    const data = await res.json();
    lines = data.ok ? data.lines : [];
  } catch { lines = []; }
  paintUpNext();
  audio.src = `/api/karaoke/track?path=${encodeURIComponent(path)}`;
  try { await audio.play(); } catch { /* the Play button starts it */ }
  paintPlay();
  requestAnimationFrame(follow);
}

function lineAt(ms) {
  let at = -1;
  for (let i = 0; i < lines.length && lines[i].ms <= ms; i += 1) at = i;
  return at;
}

let lastLine = -2;
function showLines(at) {
  const text = (i) => (i >= 0 && i < lines.length ? lines[i].text || "♪" : "");
  $("k-past").textContent = text(at - 1);
  $("k-current").textContent = at < 0 ? (lines.length ? "…" : "") : text(at);
  $("k-next1").textContent = text(at + 1);
  $("k-next2").textContent = text(at + 2);
}

function follow() {
  if ($("k-stage").hidden) return;
  const ms = audio.currentTime * 1000;
  const at = lineAt(ms);
  if (at !== lastLine) {
    lastLine = at;
    showLines(at);
  }
  // The current line fills from left to right until the next one starts.
  const start = at >= 0 ? lines[at].ms : 0;
  const end = at + 1 < lines.length ? lines[at + 1].ms : start + 4000;
  const fill = Math.min(100, Math.max(0, ((ms - start) / Math.max(1, end - start)) * 100));
  $("k-current").style.setProperty("--fill", `${at >= 0 ? fill : 0}%`);
  requestAnimationFrame(follow);
}

function paintPlay() {
  $("k-play").textContent = audio.paused ? "Play" : "Pause";
}

function paintUpNext() {
  const next = upNext.map((p) => songs.find((s) => s.path === p)).filter(Boolean);
  $("k-up").textContent = next.length ? `Up next: ${next.map((s) => s.title).join(", ")}` : "";
  $("k-skip").hidden = !next.length;
}

function stop() {
  audio.pause();
  audio.removeAttribute("src");
  playing = null;
  lastLine = -2;
  $("k-stage").hidden = true;
}

audio.addEventListener("play", paintPlay);
audio.addEventListener("pause", paintPlay);
audio.addEventListener("ended", () => {
  if (upNext.length) singSong(upNext.shift());
  else stop();
});
audio.addEventListener("error", () => {
  if (playing) $("k-current").textContent = "Keel could not play this song. Prepare it again from the list.";
});

$("k-play").addEventListener("click", () => (audio.paused ? audio.play() : audio.pause()));
$("k-skip").addEventListener("click", () => { if (upNext.length) singSong(upNext.shift()); });
$("k-back").addEventListener("click", async () => {
  if (document.fullscreenElement) { try { await document.exitFullscreen(); } catch { /* already out */ } }
  stop();
});
$("k-full").addEventListener("click", async () => {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await $("k-stage").requestFullscreen();
  } catch { /* the stage fills the window anyway */ }
});
document.addEventListener("fullscreenchange", () => {
  $("k-full").textContent = document.fullscreenElement ? "Leave full screen" : "Full screen";
});

load();
