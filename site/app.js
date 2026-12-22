// Renver site: the replay buffer demo, copy buttons, and the newest release.

document.documentElement.classList.add("js");

// --- Replay buffer demo -----------------------------------------------------

const MAX_SECONDS = 300;
const NOTICE_MS = 5000;

const buffer = document.getElementById("buffer");
const slider = document.getElementById("length");
const lengthOut = document.getElementById("length-out");
const configLine = document.getElementById("config-line");
const toast = document.getElementById("toast");
const face = document.getElementById("face");

const pad = (number) => String(number).padStart(2, "0");
const clock = (seconds) => `${Math.floor(seconds / 60)}:${pad(seconds % 60)}`;

function setLength(seconds) {
  buffer.style.setProperty("--fill", `${(seconds / MAX_SECONDS) * 100}%`);
  lengthOut.textContent = clock(seconds);
  configLine.textContent = `duration_secs = ${seconds}`;
}

let noticeTimer;

function save() {
  const now = new Date();
  const stamp = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}_${pad(now.getHours())}-${pad(now.getMinutes())}-${pad(now.getSeconds())}`;

  const title = document.createElement("strong");
  title.textContent = `Demo. Replay saved, ${clock(Number(slider.value))} long`;
  const path = document.createElement("span");
  path.textContent = `~/Videos/clips/Your Game/Replay_${stamp}.mp4`;
  toast.replaceChildren(title, path);

  // Restart the outline when a second save comes before the first has faded.
  buffer.classList.remove("is-saved");
  void buffer.offsetWidth;
  buffer.classList.add("is-saved");
  toast.classList.add("is-on");
  face.textContent = "\\(^o^)/";

  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => {
    buffer.classList.remove("is-saved");
    toast.classList.remove("is-on");
    face.textContent = "(-_-)";
  }, NOTICE_MS);
}

slider.addEventListener("input", () => setLength(Number(slider.value)));
document.getElementById("save").addEventListener("click", save);
document.addEventListener("keydown", (event) => {
  if (event.key.toLowerCase() !== "s" || event.ctrlKey || event.metaKey || event.altKey || event.repeat) {
    return;
  }
  const target = event.target;
  const typing = target.isContentEditable || target.tagName === "TEXTAREA" || (target.tagName === "INPUT" && target.type !== "range");
  if (!typing) {
    save();
  }
});
setLength(Number(slider.value));

// --- Copy buttons -----------------------------------------------------------

for (const button of document.querySelectorAll(".copy")) {
  button.addEventListener("click", async () => {
    const code = button.closest(".cmd").querySelector("code");
    try {
      await navigator.clipboard.writeText(code.textContent);
      button.textContent = "Copied";
      button.classList.add("is-done");
    } catch {
      // No clipboard access: select the text so the reader can copy it by hand.
      getSelection().selectAllChildren(code);
      button.textContent = "Selected";
    }
    setTimeout(() => {
      button.textContent = "Copy";
      button.classList.remove("is-done");
    }, 1600);
  });
}

// --- Newest release ---------------------------------------------------------
// The page ships with the version it was written for. When GitHub answers, the
// download button and the commands follow the newest release instead.

fetch("https://api.github.com/repos/zParik/Renver/releases?per_page=1", { headers: { Accept: "application/vnd.github+json" } })
  .then((response) => (response.ok ? response.json() : Promise.reject(new Error(response.statusText))))
  .then(([release]) => {
    const archive = release?.assets.find((asset) => asset.name.endsWith(".tar.gz"));
    if (!archive) {
      return;
    }
    const version = release.tag_name.replace(/^v/, "");
    for (const element of document.querySelectorAll("[data-version]")) {
      element.textContent = version;
    }
    document.getElementById("download").href = archive.browser_download_url;
  })
  .catch(() => {});
