// The middle of the page as one scene: a boombox, the game behind its speaker,
// the frames that Renver holds, the key, what is in the file, and its folder.
// Everything follows the scroll position, so scrolling back plays it backwards.

{
  const film = document.getElementById("how");
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  const canvas = film.querySelector(".film__print");
  const gl = calm.matches ? null : canvas.getContext("webgl2", { alpha: false, antialias: false, powerPreference: "high-performance" });

  const clamp = (x, low = 0, high = 1) => Math.min(high, Math.max(low, x));
  const mix = (a, b, t) => a + (b - a) * t;
  // How far x is from a to b, eased at both ends or only at the end.
  const span = (x, a, b) => clamp((x - a) / (b - a));
  const soft = (x, a, b) => {
    const t = span(x, a, b);
    return t * t * t * (t * (t * 6 - 15) + 10);
  };
  const land = (x, a, b) => 1 - (1 - span(x, a, b)) ** 3;

  // --- The print -------------------------------------------------------------
  // Draws the photo as a halftone of its own, so that the dots can grow while
  // the camera moves into the speaker, until they are the game.

  const SPEAKER = [0.538, 0.663];
  const SPEAKER_SIZE = 0.056;
  const PRINT = [800, 522];

  const vertex = `#version 300 es
    void main() { gl_Position = vec4(vec2((gl_VertexID << 1) & 2, gl_VertexID & 2) * 2.0 - 1.0, 0.0, 1.0); }`;
  const fragment = `#version 300 es
    precision highp float;
    uniform vec2 size, off, speaker, game;
    uniform float scale, cell, open, ring, lod, beat, whole, near, big;
    uniform sampler2D print, clip;
    out vec4 color;
    const mat2 turn = mat2(0.7071, 0.7071, -0.7071, 0.7071);
    void main() {
      vec2 p = vec2(gl_FragCoord.x, size.y - gl_FragCoord.y);
      // Fills the screen at first, and is the whole picture once it is a frame.
      vec2 room = size / game;
      vec2 cover = (p - size / 2.0) / mix(max(room.x, room.y), min(room.x, room.y), whole) / game + 0.5;
      // Or goes close to the corner that the input overlay is in.
      vec2 close = vec2(p.x / big, 1.0 - (size.y - p.y) / big * game.x / game.y);
      cover = mix(cover, close, near);
      vec3 play = texture(clip, cover).rgb;
      if (open >= 1.0) { color = vec4(play, 1.0); return; }
      vec2 q = turn * (p - size / 2.0);
      vec2 c = (floor(q / cell) + 0.5) * cell;
      vec2 from = c * turn - off;
      float far = length(from) / ring;
      // The cone moves with the beat.
      from *= 1.0 - beat * (1.0 - smoothstep(0.0, 3.4, far));
      vec2 at = speaker + from / scale * vec2(1.0, 1600.0 / 1044.0);
      float tone = textureLod(print, at, lod).r;
      // The photo ends in the dark, not at a straight edge.
      vec2 edge = smoothstep(vec2(0.0), vec2(0.16, 0.1), at) * smoothstep(vec2(0.0), vec2(0.16, 0.1), 1.0 - at);
      tone *= edge.x * edge.y;
      float inside = (1.0 - smoothstep(0.86, 1.04, far)) * open;
      float r = mix(cell * 0.6 * sqrt(tone), cell * 0.78, smoothstep(0.0, 1.0, inside));
      float dot = smoothstep(r + 0.8, r - 0.8, length(q - c)) * step(0.02, r / cell);
      color = vec4(mix(vec3(0.0196), mix(vec3(1.0, 0.18, 0.533), play, smoothstep(0.1, 0.7, inside)), dot), 1.0);
    }`;

  let uniforms;
  const textures = [];

  function compile() {
    const program = gl.createProgram();
    for (const [kind, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
      const shader = gl.createShader(kind);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      return false;
    }
    gl.useProgram(program);
    uniforms = Object.fromEntries(["size", "off", "speaker", "game", "scale", "cell", "open", "ring", "lod", "beat", "whole", "near", "big", "print", "clip"].map((name) => [name, gl.getUniformLocation(program, name)]));
    for (const unit of [0, 1]) {
      textures[unit] = gl.createTexture();
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, textures[unit]);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, unit ? gl.LINEAR : gl.LINEAR_MIPMAP_LINEAR);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, 1, 1, 0, gl.RGB, gl.UNSIGNED_BYTE, new Uint8Array([5, 5, 5]));
    }
    gl.uniform1i(uniforms.print, 0);
    gl.uniform1i(uniforms.clip, 1);
    gl.uniform2fv(uniforms.speaker, SPEAKER);
    gl.uniform2f(uniforms.game, 1280, 720);
    return true;
  }

  function upload(unit, source) {
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, textures[unit]);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, source);
    if (!unit) {
      gl.generateMipmap(gl.TEXTURE_2D);
    }
  }

  function start() {
    const stage = film.querySelector(".film__stage");
    const world = film.querySelector(".film__world");
    const group = film.querySelector(".film__group");
    const keys = film.querySelector(".film__keys");
    const saved = film.querySelector(".film__saved");
    const voice = film.querySelector(".film__voice");
    const bars = Array.from({ length: 34 }, () => voice.appendChild(document.createElement("i")));
    // Three words: "clip it now".
    const syllables = (x) => Math.max(0.05, 0.75 * Math.exp(-(((x - 0.17) / 0.085) ** 2)), 0.5 * Math.exp(-(((x - 0.42) / 0.06) ** 2)), Math.exp(-(((x - 0.75) / 0.14) ** 2))) * (0.72 + 0.28 * Math.sin(x * 91));
    const shade = film.querySelector(".film__shade");
    const note = film.querySelector(".film__toast");
    const held = film.querySelector(".held output");
    const layers = [...film.querySelectorAll(".film__layer")];
    const parts = [...film.querySelectorAll(".parts li")];
    const thumbs = [...film.querySelectorAll(".shelf .thumb")];
    const beats = Object.fromEntries([...film.querySelectorAll(".beat")].map((beat) => [beat.dataset.beat, beat]));
    const still = Boolean(navigator.connection?.saveData);

    film.classList.add("is-live");
    if (/Windows/.test(navigator.userAgent)) {
      keys.querySelector("span").textContent = "Ctrl";
    }

    // --- The game --------------------------------------------------------------
    // A montage with the input overlay in it, and which game each part is from.

    const GAMES = [[0, "War Thunder"], [2.5, "Star Wars Battlefront 2"], [4.1, "War Thunder"], [6.5, "Star Wars Battlefront 2"], [9.83, "Hollow Knight"], [11.83, "Black Ops 3"], [13.53, "Hollow Knight Silksong"]];
    const POSTER = 3.5;
    // The parts from here on have no input overlay in the picture.
    const BARE = 9.7;
    const video = document.createElement("video");
    Object.assign(video, { muted: true, playsInline: true, preload: "none", loop: true });
    let fresh = false;
    let picture = null;
    const poster = new Image();
    poster.src = "media/game.webp";
    poster.decode().then(() => {
      picture ??= poster;
      fresh = true;
    }, () => {});

    let photo = null;
    canvas.addEventListener("webglcontextlost", (event) => event.preventDefault());
    canvas.addEventListener("webglcontextrestored", () => {
      compile();
      if (photo) {
        upload(0, photo);
      }
      fresh = true;
    });

    let loaded = false;
    function load() {
      if (loaded) {
        return;
      }
      loaded = true;
      const print = new Image();
      print.src = "art/boombox.png";
      // Half the size is enough for dots, and it is made off the main thread.
      print.decode().then(() => createImageBitmap(print, { resizeWidth: PRINT[0], resizeHeight: PRINT[1], resizeQuality: "high" })).then((small) => {
        photo = small;
        upload(0, photo);
        fresh = true;
      }, () => {});
      if (!still) {
        // With 8 bits, as Vivaldi draws a video with 10 bits black in WebGL.
        // The ending keeps the first one, which had 10, out of the cache.
        video.src = video.canPlayType('video/webm; codecs="av01.0.08M.08"') ? "media/montage.webm?8" : "media/montage.mp4";
        video.preload = "auto";
        video.addEventListener("loadeddata", () => {
          picture = video;
          fresh = true;
          // After a jump the key is down before there is a picture to name.
          if (pressed) {
            press(true);
          }
        }, { once: true });
        // It plays on for a moment after the key, maybe into the next game.
        video.addEventListener("pause", () => {
          if (pressed) {
            fresh = true;
            press(true);
          }
        });
      }
    }

    function run(on) {
      if (!loaded || still) {
        return;
      }
      if (on && video.paused && video.readyState > 1) {
        video.play().catch(() => {});
      } else if (!on && !video.paused) {
        video.pause();
        fresh = true;
      }
    }

    // --- The frames ------------------------------------------------------------

    const COUNT = stage.clientWidth < 900 ? 9 : 15;
    const frames = Array.from({ length: COUNT }, (_, i) => {
      const frame = document.createElement("div");
      frame.className = "film__frame";
      frame.style.backgroundPosition = `${(i % 5) * 25}% ${Math.floor(i / 5) * 50}%`;
      group.append(frame);
      return frame;
    });

    // --- The sound layers --------------------------------------------------------

    const loud = {
      // Bursts for the game, a beat for the music, words for the people.
      game: (x) => 0.12 + 0.88 * Math.max(0, Math.sin(x * 9.4) * Math.sin(x * 23 + 1)) ** 0.7,
      music: (x) => 0.3 + 0.7 * (1 - ((x * 14) % 1)) ** 2.4,
      voice: (x) => 0.1 + 0.75 * Math.max(0, Math.sin(x * 17 + 2)) * (0.55 + 0.45 * Math.sin(x * 90)),
      mic: (x) => 0.1 + 0.7 * Math.max(0, Math.sin(x * 11 - 1)) * (0.6 + 0.4 * Math.sin(x * 70 + 1)),
    };
    for (const layer of layers) {
      const wave = layer.querySelector("canvas");
      if (!wave) {
        continue;
      }
      Object.assign(wave, { width: 960, height: 540 });
      const ink = wave.getContext("2d");
      Object.assign(ink, { strokeStyle: wave.dataset.ink, lineWidth: 9, lineCap: "round" });
      for (let x = 48; x < 920; x += 18) {
        const high = loud[wave.dataset.wave](x / 960) * 190 + 5;
        ink.beginPath();
        ink.moveTo(x, 270 - high);
        ink.lineTo(x, 270 + high);
        ink.stroke();
      }
    }

    // --- Where things are ----------------------------------------------------------

    let W, H, unit, frame, poses, sharp;
    // The picture shows a 16:9 part of the canvas once it is a frame.
    let cut;

    function measure() {
      W = stage.clientWidth;
      H = stage.clientHeight;
      unit = (film.offsetHeight - H) / Number(getComputedStyle(film).getPropertyValue("--length"));
      const tall = W < 900;
      frame = tall ? Math.min(W * 0.62, H * 0.5) : Math.min(W * 0.36, H * 0.62);
      group.style.setProperty("--frame", `${frame}px`);
      const seen = Math.min(W, (H * 16) / 9);
      cut = { y: (H - (seen * 9) / 16) / 2, x: (W - seen) / 2, scale: frame / seen };
      const to = thumbs[0].getBoundingClientRect();
      const base = stage.getBoundingClientRect();
      const row = { x: to.left - base.left + to.width / 2 - W / 2, y: to.top - base.top + to.height / 2 - H / 2, wide: to.width };
      const pose = (x, y, z, rx, ry, rz, s = 1) => [x, y, z, rx, ry, rz, s];
      poses = {
        full: pose(0, 0, 0, 0, 0, 0),
        run: tall ? pose(W * 0.22, H * 0.12, 0, 3, -58, 0) : pose(W * 0.26, H * 0.14, -60, 4, -52, 0),
        press: tall ? pose(W * 0.22, H * 0.06, 0, -3, -56, 0) : pose(W * 0.25, -H * 0.14, -60, -4, -51, 0),
        open: tall ? pose(0, -H * 0.16, 0, 56, 0, -36, 1.12) : pose(W * 0.23, H * 0.03, 0, 56, 0, -36),
        file: pose(row.x, row.y, 0, 0, 0, 0, row.wide / frame),
      };
      dress(false);
      fresh = true;
    }

    // A small picture needs fewer pixels than one that fills the screen.
    function dress(small) {
      const wanted = Math.min(devicePixelRatio || 1, 1.5) * (small ? 0.6 : 1);
      const [w, h] = [Math.round(W * wanted), Math.round(H * wanted)];
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
        fresh = true;
      }
      sharp = wanted;
    }

    // --- One picture of the scene ------------------------------------------------------

    const show = (name, p, a, b, c, d) => {
      const [come, go] = [land(p, a, b), c === undefined ? 0 : span(p, c, d) ** 2];
      const beat = beats[name];
      beat.style.opacity = come * (1 - go);
      // Words come out of the dark and leave past the camera.
      beat.style.transform = `translate3d(0, ${(1 - come) * 46 - go * 30}px, ${(1 - come) * -320 + go * 260}px)`;
    };

    const PRESS = 4.35;
    let flow = 0;
    let last = 0;
    let pressed = false;
    let look = [0, 0];
    let aim = [0, 0];
    let drawn = "";
    let shot = -1;

    // The scene stands still twice: for a look at the keys, and for the voice.
    const [HOLD, HELD] = [1.9, 1.15];
    const [SPEAK, SPOKEN] = [4.72, 1.1];

    function draw(raw, moved, dt, now) {
      const later = raw < HOLD ? raw : Math.max(HOLD, raw - HELD);
      const p = later < SPEAK ? later : Math.max(SPEAK, later - SPOKEN);
      const said = span(later, SPEAK, SPEAK + SPOKEN);
      const look_ = span(raw, HOLD, HOLD + HELD);
      const near = soft(look_, 0, 0.36) * (1 - soft(look_, 0.72, 1));
      if (near > 0 && picture === video && video.currentTime > BARE && !video.seeking) {
        video.currentTime = 0;
      }
      const zoom = soft(p, 0.12, 1.75);
      const open = soft(p, 0.75, 1.65);
      const leave = soft(p, 1.95, 2.8);
      const rise = soft(p, 3.75, 4.25);
      const fold = soft(p, 5, 5.5);
      const tilt = soft(p, 5.1, 5.85);
      const part = soft(p, 5.5, 6.1) * (1 - soft(p, 8.25, 8.65));
      const home = soft(p, 8.4, 9.05);

      // The key.
      const now_ = p >= PRESS;
      if (now_ !== pressed) {
        pressed = now_;
        press(pressed);
      }
      note.classList.toggle("is-on", p > PRESS + 0.1 && p < 5.15 && (said < 0.08 || said > 0.62));
      run(p > 0.4 && !pressed);

      // The group that everything lies in, on its way through the poses.
      const at = poses.full.map((_, i) => mix(mix(mix(mix(poses.full[i], poses.run[i], leave), poses.press[i], rise), poses.open[i], tilt), poses.file[i], home));
      group.style.transform = `translate3d(${at[0]}px, ${at[1]}px, ${at[2]}px) rotateX(${at[3]}deg) rotateY(${at[4]}deg) rotateZ(${at[5]}deg) scale(${at[6]})`;
      const free = leave * (1 - home);
      world.style.transform = `rotateX(${-look[1] * 4 * free}deg) rotateY(${look[0] * 6 * free}deg)`;

      // The live picture.
      const size = mix(1, cut.scale, leave);
      const gap = frame * 0.2 * part;
      const active = part > 0.6 ? clamp(Math.floor((p - 6.1) / 0.36), 0, 5) : -1;
      const pull = (i) => (i === active ? frame * 0.2 * part : 0);
      canvas.style.transform = `translate3d(${pull(1)}px, 0, ${gap * 1.5}px) scale(${size})`;
      canvas.style.clipPath = leave ? `inset(${cut.y * leave}px ${cut.x * leave}px round ${(14 * leave) / size}px)` : "none";
      canvas.style.opacity = active > 1 ? 0.45 : 1;
      dress(leave === 1);

      // The strip: new frames on the right, the oldest fall off on the left.
      const room = COUNT - 1;
      const full = land(p, 2.15, 3.5) * room;
      if (!pressed && leave > 0) {
        flow += dt * 0.55 + moved * 1.6;
      }
      for (const [i, element] of frames.entries()) {
        const u = (((i + flow) % COUNT) + COUNT) % COUNT;
        const shown = leave > 0.02 && u < full && fold < 1;
        const fall = span(u, room - 4.6, room);
        element.style.opacity = shown ? clamp(full - u) * (1 - fall ** 3) * (1 - fold) * span(leave, 0.02, 0.4) : 0;
        if (shown) {
          const way = i % 2 ? 1 : -0.7;
          element.style.transform = `translate3d(${-u * frame * 1.05 * (1 - fold)}px, ${fall ** 2 * H * 0.9}px, ${-2 - u * 3 * fold}px) rotateX(${fall * 75 * way}deg) rotateZ(${fall * -42 * way}deg)`;
        }
      }
      const seconds = Math.round((full / room) * 60) * 5;
      held.textContent = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;

      // The outline runs from now back to the oldest frame.
      const sweep = land(p, PRESS, SPEAK) * (1 - soft(said, 0.04, 0.24) + land(said, 0.58, 0.84));
      const long = (room - 4.6) * frame * 1.05;
      const high = (frame * 9) / 16 + 28;
      saved.style.width = `${long + frame / 2 + 14}px`;
      saved.style.height = `${high}px`;
      saved.style.opacity = sweep > 0 ? 1 - fold : 0;
      saved.style.transform = `translate3d(${-long}px, ${-high / 2}px, 3px)`;
      saved.style.clipPath = `inset(0 0 0 ${(1 - sweep) * 100}% round 26px)`;

      // The keys come up from below and go down when they are pressed.
      const up = land(p, 3.75, 4.15) * (1 - soft(p, 4.95, 5.25)) * (1 - soft(said, 0, 0.24));
      const down = span(p, PRESS - 0.12, PRESS) * (1 - span(p, 4.62, 4.8));
      const tall = W < 900;
      keys.style.opacity = up;
      keys.style.transform = `translate3d(${tall ? 0 : W * 0.24}px, ${H * (tall ? 0.31 : 0.25) + (1 - up) * H * 0.4}px, 40px) rotateX(${38 - down * 6}deg) rotateZ(-8deg)`;
      for (const cap of keys.children) {
        for (const [i, slab] of [...cap.children].entries()) {
          slab.style.transform = `translateZ(${i * 7 * (1 - down * 0.72)}px)`;
        }
      }

      // The voice takes the place of the keys. Its bars light up as it is heard.
      const rise_ = land(said, 0.18, 0.42) * (1 - soft(p, 4.95, 5.25));
      voice.style.opacity = rise_;
      voice.style.transform = `translate3d(${tall ? 0 : W * 0.24}px, ${H * (tall ? 0.31 : 0.25)}px, 40px) rotateX(18deg) rotateZ(-4deg)`;
      if (rise_ > 0) {
        for (const [i, bar] of bars.entries()) {
          const x = i / (bars.length - 1);
          bar.style.transform = `scaleY(${0.06 + rise_ * syllables(x) * (0.86 + 0.14 * Math.sin(now * 0.009 + i * 1.9))})`;
          bar.classList.toggle("is-heard", x < span(said, 0.3, 0.58) * 1.01 && said > 0.3);
        }
      }

      // The layers of the file: the keys on top, then the picture, then sound.
      for (const [i, layer] of layers.entries()) {
        const place = i === 0 ? 0 : i + 1;
        layer.style.opacity = part * (active < 0 || active === place ? 1 : 0.38);
        layer.style.transform = `translate3d(${pull(place)}px, 0, ${gap * (2.5 - place)}px)`;
        if (i === 0) {
          // The overlay grows out of the corner it has in the picture.
          layer.firstElementChild.style.scale = 1 + part * 1.1;
        }
      }
      for (const [i, item] of parts.entries()) {
        item.classList.toggle("is-on", i === active);
      }

      // The clip is in its folder, and the small copy comes out from under it.
      const copy = soft(p, 9.3, 9.75);
      const second = thumbs[1].closest(".shelf__file");
      second.style.opacity = copy;
      second.style.transform = `translateY(${(1 - copy) * -100}%)`;

      // The words.
      show("title", p + 1, 0, 0.5, 1.25, 1.7);
      show("start", p, 0.85, 1.2, 1.65, 1.88);
      show("keys", look_, 0.2, 0.42, 0.7, 0.88);
      show("play", p, 2.55, 2.9, 3.6, 3.9);
      show("press", p + said * 2, 3.9, 4.25, 4.8, 5.15);
      show("voice", said + Math.max(0, p - SPEAK), 0.2, 0.42, 1.2, 1.5);
      show("parts", p, 5.65, 6.05, 8.25, 8.5);
      show("folder", p, 8.65, 9);
      show("shelf", p, 8.55, 9);
      show("discord", p, 9.35, 9.75);
      shade.style.opacity = soft(p, 0.7, 1.2) * (1 - leave);

      // The print is only drawn again when something in it changed.
      const beat = open < 1 ? Math.max(0, Math.sin(now * 0.0062)) ** 6 * 0.05 : 0;
      const state = `${zoom}|${open}|${beat}|${leave}|${near}|${canvas.width}`;
      const next = picture === video && video.currentTime !== shot;
      if (fresh || next || state !== drawn) {
        drawn = state;
        if (picture && (fresh || next)) {
          shot = video.currentTime;
          upload(1, picture);
        }
        fresh = false;
        const grow = Math.exp(Math.log(26) * zoom);
        const fit = Math.max(W * 0.98, H * 1.45);
        const aside = 1 - soft(p, 0.12, 0.95);
        const cell = mix(6.2, 40, zoom ** 1.6) * sharp;
        gl.viewport(0, 0, canvas.width, canvas.height);
        gl.uniform2f(uniforms.size, canvas.width, canvas.height);
        gl.uniform2f(uniforms.off, (W < 900 ? 0 : W * 0.17) * aside * sharp, H * 0.17 * aside * sharp);
        gl.uniform1f(uniforms.scale, fit * grow * sharp);
        gl.uniform1f(uniforms.ring, fit * grow * SPEAKER_SIZE * sharp);
        gl.uniform1f(uniforms.cell, cell);
        gl.uniform1f(uniforms.lod, Math.max(1.4, Math.log2((cell / (fit * grow * sharp)) * PRINT[0])));
        gl.uniform1f(uniforms.open, open);
        gl.uniform1f(uniforms.beat, beat);
        gl.uniform1f(uniforms.whole, leave);
        gl.uniform1f(uniforms.near, near);
        // So large that the overlay takes the left half, or a phone's whole width.
        const wide = Math.min((W * (W < 900 ? 0.93 : 0.56)) / 0.235, (H * 0.5) / 0.21 * (16 / 9));
        gl.uniform1f(uniforms.big, Math.max(wide, W, (H * 16) / 9) * sharp);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
      }
    }

    // The game stops where it is, and the file gets the name of that game.
    function press(on) {
      keys.classList.toggle("is-pressed", on);
      if (!on) {
        return;
      }
      const time = still || picture !== video ? POSTER : video.currentTime;
      const game = GAMES.findLast(([from]) => time >= from)?.[1] ?? GAMES[0][1];
      const date = new Date();
      const two = (number) => String(number).padStart(2, "0");
      const name = `Replay_${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}_${two(date.getHours())}-${two(date.getMinutes())}-${two(date.getSeconds())}`;
      film.querySelector(".shelf .is-new b").textContent = game;
      const others = ["Minecraft", "World War Z", "War Thunder"].filter((other) => other !== game);
      film.querySelectorAll(".shelf li:not(.is-new, :last-child) b").forEach((folder, i) => (folder.textContent = others[i]));
      const files = film.querySelectorAll(".shelf__file code");
      files[0].textContent = `${name}.mp4`;
      files[1].textContent = `${name}_10MB.mp4`;
      note.querySelector("span").textContent = `~/Videos/clips/${game}/${name}.mp4`;
      // The copy has the same picture.
      const small = thumbs[1].querySelector("canvas") ?? thumbs[1].appendChild(document.createElement("canvas"));
      Object.assign(small, { width: 320, height: 180 });
      small.style.cssText = "display:block;width:100%;height:100%;border-radius:inherit";
      if (picture) {
        small.getContext("2d").drawImage(picture, 0, 0, 320, 180);
      }
    }

    // --- The clock ---------------------------------------------------------------------

    let p = 0;
    let running = 0;
    const goal = () => clamp(-film.getBoundingClientRect().top / unit, 0, 13.3);

    function tick(now) {
      const dt = Math.min(0.05, (now - last) / 1000 || 0);
      last = now;
      const before = p;
      // Follows the wheel softly, and jumps when a link leads here.
      p = Math.abs(goal() - p) > 3 ? goal() : mix(p, goal(), 1 - Math.exp(-dt * 11));
      look = look.map((value, i) => mix(value, aim[i], 1 - Math.exp(-dt * 5)));
      draw(p, p - before, dt, now);
      running = requestAnimationFrame(tick);
    }

    new IntersectionObserver(([entry]) => {
      cancelAnimationFrame(running);
      if (entry.isIntersecting) {
        last = performance.now();
        p = goal();
        running = requestAnimationFrame(tick);
      } else {
        run(false);
      }
    }).observe(film);
    new IntersectionObserver((entries, watch) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        load();
        watch.disconnect();
      }
    }, { rootMargin: "150% 0px" }).observe(film);
    addEventListener("pointermove", (event) => {
      if (event.pointerType === "mouse") {
        aim = [event.clientX / innerWidth - 0.5, event.clientY / innerHeight - 0.5];
      }
    }, { passive: true });
    new ResizeObserver(measure).observe(stage);
    document.fonts?.ready.then(measure);
    measure();

    // Links to a chapter, as it has no place of its own on the page.
    const chapters = { "#tracks": 8.4, "#folders": 11.35 };
    const follow = () => {
      if (chapters[location.hash]) {
        scrollTo({ top: film.offsetTop + chapters[location.hash] * unit, behavior: "instant" });
      }
    };
    addEventListener("hashchange", follow);
    follow();
  }

  // Calls back with how many screens the section's top is above the top of the screen.
  function follow(section, turn) {
    let queued = false;
    let far = false;
    const update = () => {
      queued = false;
      const box = section.getBoundingClientRect();
      const away = box.top > innerHeight * 1.2 || box.bottom < innerHeight * -0.2;
      // Once more after it left, so that it ends where it should.
      if (!away || !far) {
        turn(-box.top / innerHeight);
      }
      far = away;
    };
    const queue = () => {
      if (!queued) {
        queued = true;
        requestAnimationFrame(update);
      }
    };
    addEventListener("scroll", queue, { passive: true });
    addEventListener("resize", queue);
    update();
  }

  if (gl && compile()) {
    start();
  } else {
    film.classList.add("is-still");
  }

  // --- The settings panel swings up over the game ----------------------------------------

  const over = document.getElementById("panel");
  if (!calm.matches) {
    over.classList.add("is-live");
    const wide = matchMedia("(min-width: 72rem) and (min-height: 38rem)");
    const panel = over.querySelector(".over__panel");
    const game = over.querySelector(".over__game");
    const text = over.querySelector(".over__text");
    let queued = false;
    const turn = () => {
      queued = false;
      const top = -over.getBoundingClientRect().top / innerHeight;
      if (!wide.matches) {
        for (const element of [panel, game, text]) {
          element.style.cssText = "";
        }
        return;
      }
      const t = land(top, -0.35, 0.75);
      panel.style.transform = `translateY(${(1 - t) * 34}vh) rotateX(${(1 - t) * -62}deg) scale(${mix(0.74, 1, t)})`;
      panel.style.opacity = span(t, 0.05, 0.5);
      game.style.opacity = soft(top, -0.8, -0.15) * mix(1, 0.5, t);
      game.style.scale = mix(1.25, 1, span(top, -1, 1.3));
      text.style.opacity = span(top, 0.2, 0.6);
      text.style.transform = `translateX(${(1 - land(top, 0.2, 0.75)) * -60}px)`;
    };
    const queue = () => {
      if (!queued) {
        queued = true;
        requestAnimationFrame(turn);
      }
    };
    addEventListener("scroll", queue, { passive: true });
    addEventListener("resize", queue);
    turn();
  }

  // --- Renver Clips: into one of the clips ------------------------------------------------------

  const app = document.getElementById("clips");
  if (!calm.matches) {
    app.classList.add("is-live");
    const wide = matchMedia("(min-width: 56.01rem) and (min-height: 38rem)");
    const [pane, library, editor, first, second] = ["window", "library", "editor", "first", "second"].map((name) => app.querySelector(`.app__${name}`));
    // Where the clip is in the list, and where its video is once it is open.
    const TILE = [398, 606, 470];
    const OPEN = [420, 87, 951];
    const place = (image, [x, y, size], [toX, toY, toSize], t) => {
      const grow = Math.exp(Math.log(toSize / size) * t);
      const unit = pane.clientWidth / 1904;
      // The corner of the clip goes straight from one place to the other.
      const [left, top] = [mix(x, toX, (grow - 1) / (toSize / size - 1)), mix(y, toY, (grow - 1) / (toSize / size - 1))];
      image.style.transform = `translate(${(left - x * grow) * unit}px, ${(top - y * grow) * unit}px) scale(${grow})`;
    };
    let queued = false;
    const turn = () => {
      queued = false;
      const top = -app.getBoundingClientRect().top / innerHeight;
      if (!wide.matches) {
        for (const element of [pane, library, editor, first, second]) {
          element.style.cssText = "";
        }
        return;
      }
      const come = land(top, -0.7, 0.25);
      pane.style.transform = `translateY(${(1 - come) * 24}vh) rotateY(${(1 - come) * -34}deg) scale(${mix(0.7, 1, come)})`;
      pane.style.opacity = span(come, 0.05, 0.6);
      const dive = soft(top, 0.6, 1.45);
      place(library, TILE, OPEN, dive);
      place(editor, OPEN, TILE, 1 - dive);
      editor.style.opacity = span(dive, 0.5, 0.64);
      first.style.opacity = 1 - span(top, 0.7, 0.95);
      second.style.opacity = span(top, 1.05, 1.3);
    };
    const queue = () => {
      if (!queued) {
        queued = true;
        requestAnimationFrame(turn);
      }
    };
    addEventListener("scroll", queue, { passive: true });
    addEventListener("resize", queue);
    turn();
  }

  // --- What it costs: 100 frames, and three of them fall -----------------------------------------

  const cost = document.getElementById("cost");
  {
    const wall = cost.querySelector(".cost__wall");
    const text = cost.querySelector(".cost__text");
    // Its pictures load when it is two screens away.
    new IntersectionObserver(([entry], watch) => {
      if (entry.isIntersecting) {
        cost.classList.add("is-near");
        watch.disconnect();
      }
    }, { rootMargin: "200% 0px" }).observe(cost);
    const wide = matchMedia("(min-width: 56.01rem) and (min-height: 38rem)");
    const put = (name, column, row) => {
      const element = wall.appendChild(document.createElement("i"));
      element.className = name;
      element.style.left = `${column * 10}%`;
      element.style.top = `${row * 10}%`;
      return element;
    };
    // The frame that fills the screen at first.
    const ONE = [4, 4];
    const LOST = [[7, 1], [2, 3], [6, 7]];
    const lost = LOST.map(([column, row]) => {
      put("cost__hole", column, row);
      const frame = put("cost__frame", column, row);
      frame.style.backgroundPosition = `${(column / 9) * 100}% ${(row / 9) * 100}%`;
      return frame;
    });
    if (calm.matches) {
      lost.forEach((frame) => frame.remove());
    } else {
      cost.classList.add("is-live");
      const one = put("cost__one", ...ONE);
      let size = [0, 0, 0, 0];
      const measure = () => {
        // Where the wall is on the stage without its transform.
        const { offsetLeft, offsetTop, offsetWidth, offsetHeight } = wall;
        size = [offsetLeft, offsetTop, offsetWidth, offsetHeight];
      };
      const fall = (t) => {
        lost.forEach((frame, i) => {
          const from = (i * 0.45) / (lost.length - 1);
          const u = span(t, from, from + 0.55);
          const way = i % 2 ? 1 : -1;
          frame.style.transform = u ? `translate3d(${u * way * 90}%, ${u * u * 1300}%, ${land(u, 0, 0.4) * 60}px) rotateX(${u * 210}deg) rotateZ(${u * way * 70}deg)` : "none";
          frame.style.opacity = 1 - span(u, 0.8, 1);
        });
      };
      follow(cost, (top) => {
        if (!wide.matches) {
          wall.style.cssText = "";
          text.style.cssText = "";
          one.style.opacity = 0;
          fall(span(top, -0.45, 0.35));
          return;
        }
        measure();
        const [x, y, w, h] = size;
        // Back from the one frame to all of them.
        const back = soft(top, 0.05, 1.15);
        const start = Math.max(innerWidth / (w / 10), innerHeight / (h / 10)) * 1.02;
        const grow = Math.exp(Math.log(start) * (1 - back));
        const near = (grow - 1) / (start - 1);
        const [cx, cy] = [x + (w * (ONE[0] + 0.5)) / 10, y + (h * (ONE[1] + 0.5)) / 10];
        const from = [(ONE[0] + 0.5) * 10, (ONE[1] + 0.5) * 10];
        wall.style.transformOrigin = `${from[0]}% ${from[1]}%`;
        wall.style.transform = `translate(${(innerWidth / 2 - cx) * near}px, ${(innerHeight / 2 - cy) * near}px) scale(${grow}) rotateY(${soft(top, 0.45, 1.3) * -16}deg) rotateX(${soft(top, 0.45, 1.3) * 5}deg)`;
        one.style.opacity = 1 - span(start / grow, 1.15, 1.7);
        fall(span(top, 1.1, 1.95));
        text.style.opacity = span(top, 1, 1.35);
        text.style.transform = `translateX(${(1 - land(top, 1, 1.5)) * -60}px)`;
      });
    }
  }

  // --- The prints beside the text ---------------------------------------------------------------

  if (!calm.matches) {
    // From the centre of a dot to its corner; past that the print is whole.
    const FULL = 10.6;
    for (const art of document.querySelectorAll(".band__art, .end__art")) {
      const last = art.classList.contains("end__art");
      const section = art.closest("section");
      follow(section, (top) => {
        const t = span(top, -0.85, last ? -0.05 : -0.15);
        const dot = 0.8 + t * (FULL - 0.8);
        art.classList.toggle("is-printing", t < 1);
        art.style.setProperty("--dot", `${dot.toFixed(2)}px`);
        art.style.scale = mix(last ? 1.35 : 1.16, 1, land(top, -0.9, last ? 0 : 0.5));
      });
    }
  }

  // --- A link to a folded text opens it -----------------------------------------------------

  const unfold = () => {
    const target = location.hash.length > 1 && document.getElementById(location.hash.slice(1));
    const fold = target && target.closest("details");
    if (fold && !fold.open) {
      fold.open = true;
      target.scrollIntoView();
    }
  };
  addEventListener("hashchange", unfold);
  unfold();
  // The scenes above made the page longer after the browser went to the link.
  const aim = location.hash.length > 1 && document.getElementById(location.hash.slice(1));
  if (aim && !film.contains(aim)) {
    aim.scrollIntoView({ behavior: "instant" });
  }
}
