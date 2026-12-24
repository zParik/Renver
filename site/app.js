// Renver site: the replay buffer demo, the system picker, copy buttons, and the newest release.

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

// --- System picker ----------------------------------------------------------
// Without the script every system's steps show, one under the other. With it,
// the pills choose one. The first choice follows the visitor's system where the
// browser names it, and a link such as #install-windows opens that one.

const tabs = [...document.querySelectorAll(".pick__tab")];
const panelOf = (tab) => document.getElementById(tab.getAttribute("aria-controls"));

function choose(chosen, focus) {
  for (const tab of tabs) {
    const on = tab === chosen;
    tab.setAttribute("aria-selected", String(on));
    tab.tabIndex = on ? 0 : -1;
    panelOf(tab).hidden = !on;
  }
  if (focus) {
    chosen.focus();
  }
}

if (tabs.length) {
  for (const [index, tab] of tabs.entries()) {
    const panel = panelOf(tab);
    panel.setAttribute("role", "tabpanel");
    panel.setAttribute("aria-labelledby", tab.id);
    tab.addEventListener("click", () => choose(tab));
    tab.addEventListener("keydown", (event) => {
      const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
      const to = step ? (index + step + tabs.length) % tabs.length : { Home: 0, End: tabs.length - 1 }[event.key];
      if (to !== undefined) {
        event.preventDefault();
        choose(tabs[to], true);
      }
    });
  }
  const linked = () => tabs.find((tab) => `#${tab.getAttribute("aria-controls")}` === location.hash);
  const agent = navigator.userAgent;
  const guess = /Windows/.test(agent) ? "tab-windows" : /Ubuntu|Debian|Mint/.test(agent) ? "tab-debian" : "tab-arch";
  // A hidden panel is no scroll target, so the page goes to the pills instead.
  const follow = () => {
    const tab = linked();
    if (tab) {
      choose(tab);
      document.getElementById("pick").scrollIntoView();
    }
    return tab;
  };
  if (!follow()) {
    choose(document.getElementById(guess));
  }
  addEventListener("hashchange", follow);
}

// --- Newest release ---------------------------------------------------------
// The page ships with the version it was written for. When GitHub answers, the
// version numbers and the commands follow the newest release instead.

fetch("https://api.github.com/repos/zParik/Renver/releases?per_page=1", { headers: { Accept: "application/vnd.github+json" } })
  .then((response) => (response.ok ? response.json() : Promise.reject(new Error(response.statusText))))
  .then(([release]) => {
    if (!release?.assets.some((asset) => asset.name.endsWith(".tar.gz"))) {
      return;
    }
    const version = release.tag_name.replace(/^v/, "");
    for (const element of document.querySelectorAll("[data-version]")) {
      element.textContent = version;
    }
  })
  .catch(() => {});


// The gameplay reel. The page holds two copies of the video and shows one.
// On a screen with room for it, that is the copy pinned behind the hero
// picture, which shows after the picture has scrolled off it and until the
// hero has left the screen. On any other screen it is the copy behind the
// buffer demo. Either one plays only while it shows, and nothing is downloaded
// before that. With reduced motion or data saving it stays a still picture
// until the button is pressed, and the same goes when the browser refuses to
// autoplay.

const pinned = document.getElementById("reel");
const inline = document.getElementById("reel-inline");
if (pinned && inline) {
  const hero = document.querySelector(".hero");
  const stage = hero.querySelector(".hero__stage");
  const picture = hero.querySelector(".hero__media");
  const copy = hero.querySelector(".hero__copy");
  const bar = hero.querySelector(".buffer__bar");
  const toggle = document.getElementById("reel-toggle");
  const poster = pinned.getAttribute("poster");
  // The same condition as the layered hero in style.css.
  const layered = matchMedia("(min-width: 56rem) and (min-height: 40rem)");
  let held = matchMedia("(prefers-reduced-motion: reduce)").matches || Boolean(navigator.connection?.saveData);
  let queued = false;

  const dress = () => {
    // The video opens on a fade from black, so when it is about to play by
    // itself the still would only flash by.
    for (const video of [pinned, inline]) {
      if (held) {
        video.setAttribute("poster", poster);
      } else {
        video.removeAttribute("poster");
      }
    }
    toggle.setAttribute("aria-label", held ? "Play video" : "Pause video");
    toggle.classList.toggle("is-held", held);
  };
  const showing = () => {
    if (layered.matches) {
      return picture.getBoundingClientRect().bottom < innerHeight * 0.92 && hero.getBoundingClientRect().bottom > innerHeight * 0.08;
    }
    const box = inline.getBoundingClientRect();
    return Math.min(box.bottom, innerHeight) - Math.max(box.top, 0) > box.height * 0.4;
  };
  const update = () => {
    queued = false;
    const [video, other] = layered.matches ? [pinned, inline] : [inline, pinned];
    const shown = showing();
    hero.classList.toggle("is-reel", shown || document.activeElement === toggle);
    if (!other.paused) {
      other.pause();
    }
    const wanted = shown && !held;
    if (wanted && video.paused) {
      video.play().catch((error) => {
        if (error.name === "NotAllowedError") {
          held = true;
          dress();
        }
      });
    } else if (!wanted && !video.paused) {
      video.pause();
    }
  };
  const queue = () => {
    if (!queued) {
      queued = true;
      requestAnimationFrame(update);
    }
  };

  dress();
  toggle.addEventListener("click", () => {
    held = !held;
    dress();
    update();
  });
  toggle.addEventListener("blur", queue);
  layered.addEventListener("change", queue);
  addEventListener("scroll", queue, { passive: true });
  addEventListener("resize", queue);
  // style.css sizes the layers from the stage's height, and from how far the
  // bottom of the buffer bar is below the text block.
  const measure = new ResizeObserver(() => {
    hero.style.setProperty("--stage", `${stage.offsetHeight}px`);
    hero.style.setProperty("--reel", `${bar.getBoundingClientRect().bottom - copy.getBoundingClientRect().bottom}px`);
    queue();
  });
  measure.observe(stage);
  measure.observe(bar.parentElement);
}
