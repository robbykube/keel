const topics = {
  start: "Set up Keel",
  files: "Files and disks",
  away: "Connect from away",
  updates: "Updates",
  photos: "Photos",
  watch: "Watch",
  music: "Music",
  passwords: "Passwords",
  papers: "Papers",
  mail: "Mail",
  video: "Video calls",
  words: "Words Keel uses",
};

const article = document.querySelector("#guide-article");
const topic = new URLSearchParams(location.search).get("topic");
if (topics[topic]) {
  fetch(`/guides/${topic}.html`, { credentials: "same-origin" })
    .then((response) => {
      if (!response.ok) throw new Error("Guide could not be loaded.");
      return response.text();
    })
    .then((html) => {
      article.innerHTML = html;
      document.title = `keel · ${topics[topic]}`;
      document.querySelector("main header h1").textContent = topics[topic];
      document.querySelectorAll(".guide-index a").forEach((link) => {
        if (new URL(link.href).searchParams.get("topic") === topic) link.setAttribute("aria-current", "page");
      });
    })
    .catch(() => {
      article.innerHTML = '<h2>Guide unavailable</h2><p>Keel could not load this guide. <a href="/guide.html">Return to all guides</a>.</p>';
    });
}
