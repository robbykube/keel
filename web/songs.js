// Songs: find a song in Music and remove it (to a trash folder), and bring
// songs kept elsewhere in Media into Music.

const $ = (id) => document.getElementById(id);
let songs = [];
const SHOW = 200;

function escapeHtml(value) {
  return String(value ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function minutes(seconds) {
  const s = Math.max(0, Math.round(Number(seconds) || 0));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function paint() {
  const find = $("s-find").value.trim().toLowerCase();
  const list = find ? songs.filter((s) => `${s.title} ${s.artist} ${s.path}`.toLowerCase().includes(find)) : songs;
  const more = list.length > SHOW ? `<li class="meta">${list.length - SHOW} more. Type to find a song.</li>` : "";
  $("s-list").innerHTML = list.length
    ? list.slice(0, SHOW).map((s) => `<li><span class="k-song"><strong>${escapeHtml(s.title || s.path)}</strong> <span class="meta">${escapeHtml(s.artist)} · ${minutes(s.seconds)} · ${escapeHtml(s.path)}</span></span><span class="k-acts"><button type="button" class="danger" data-remove="${escapeHtml(s.path)}">Remove</button></span></li>`).join("") + more
    : `<li class="meta">${songs.length ? "No song matches." : "No songs in Music yet."}</li>`;
}

async function load() {
  try {
    const res = await fetch("/api/music/songs", { credentials: "same-origin" });
    if (res.status === 401) {
      location.href = `/login.html?next=${encodeURIComponent(location.pathname)}`;
      return;
    }
    const data = await res.json();
    songs = data.songs || [];
    const elsewhere = Number(data.elsewhere) || 0;
    $("s-gather-row").hidden = !elsewhere;
    const away = elsewhere ? ` ${elsewhere} song${elsewhere === 1 ? " is" : "s are"} elsewhere in Media, where Music does not look.` : "";
    $("s-status").textContent = data.ok ? `${songs.length} songs in Music.${away}` : `${data.message || "Keel could not read the songs."}${away}`;
    paint();
  } catch (err) {
    $("s-status").textContent = String(err);
  }
}

async function post(path, body) {
  const res = await fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body || {}),
  });
  return res.json().catch(() => ({}));
}

$("s-find").addEventListener("input", paint);

$("s-list").addEventListener("click", async (event) => {
  const button = event.target.closest("button[data-remove]");
  if (!button) return;
  const song = songs.find((s) => s.path === button.dataset.remove);
  if (!window.confirm(`Remove ${song?.title || button.dataset.remove} from Music? It goes to Media/Music/.trash.`)) return;
  button.disabled = true;
  const data = await post("/api/music/remove", { path: button.dataset.remove });
  $("s-status").textContent = data.message || "Keel could not remove that song.";
  if (data.ok) {
    songs = songs.filter((s) => s.path !== button.dataset.remove);
    paint();
  } else {
    button.disabled = false;
  }
});

$("s-gather").addEventListener("click", async () => {
  $("s-gather").disabled = true;
  const data = await post("/api/music/gather");
  $("s-gather").disabled = false;
  await load();
  $("s-status").textContent = data.message || "Keel could not move the songs.";
});

load();
