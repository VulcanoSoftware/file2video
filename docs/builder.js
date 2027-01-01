// Command builder tab: mirrors the Rust encoder's exact frame/RS bookkeeping
// (src/main.rs encode_stealth, src/format.rs Layout::compact, src/stealth.rs
// Geometry::build) and the CLI's incompatibility rules. Everything runs
// client-side: uploaded files are only read with FileReader/video metadata and
// never leave the browser.
(() => {
  const bEl = (id) => document.getElementById(id);
  const bVal = (id) => bEl(id).value.trim();
  const bNum = (id) => { const v = bVal(id); return v === "" ? null : Number(v); };

  function toast(title, message) {
    const box = document.createElement("div");
    box.className = "toast";
    const strong = document.createElement("b");
    strong.textContent = title;
    box.appendChild(strong);
    box.appendChild(document.createTextNode(message));
    box.title = "Click to dismiss";
    box.addEventListener("click", () => box.remove());
    bEl("toasts").appendChild(box);
    setTimeout(() => box.remove(), 7000);
  }

  function fmtBytes(n) {
    if (!isFinite(n)) return "?";
    const units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let v = n, i = 0;
    while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
    return (i === 0 ? String(v) : v.toFixed(v >= 100 ? 0 : 2)) + " " + units[i];
  }

  function fmtTime(secs) {
    if (!isFinite(secs) || secs <= 0 || secs > 86400 * 400) return "?";
    const m = Math.floor(secs / 60), s = Math.round(secs % 60);
    if (m >= 60) return Math.floor(m / 60) + "h " + (m % 60) + "m";
    return (m ? m + "m " : "") + s + "s";
  }

  const bStealth = () => bEl("b-stealth-toggle").value === "on";
  let sourceFile = null;
  let bgMeta = null; // {width, height, duration} read from the uploaded video

  function clampField(id, min, max) {
    const v = bNum(id);
    if (v === null) return;
    const fixed = Math.min(max, Math.max(min, Math.round(v)));
    if (fixed !== v) bEl(id).value = String(fixed);
  }

  // The CLI refuses (or silently ignores) these combinations; the builder
  // refuses them too, with a popup, instead of handing you a broken command.
  function resolveConflicts(changedId) {
    if (bStealth() && bEl("b-chroma").checked) {
      bEl("b-chroma").checked = false;
      toast("Incompatible options",
        "--chroma cannot be combined with --stealth: the chroma planes carry the background colours in stealth encoding. I turned --chroma back off for you.");
    }
    if (bEl("b-no-password").checked && (bVal("b-password") || bVal("b-password-file"))) {
      const message = "--no-password cannot be combined with a password: either encrypt with --password/--password-file or store the file unprotected, never both. I reset the option that caused it.";
      if (changedId === "b-no-password" || !changedId) {
        bEl("b-no-password").checked = false;
        toast("Incompatible options", message);
      } else if (changedId === "b-password") {
        bEl("b-password").value = "";
        toast("Incompatible options", message);
      } else if (changedId === "b-password-file") {
        bEl("b-password-file").value = "";
        toast("Incompatible options", message);
      }
    }
    // --width and --height only make sense together, and odd dimensions break yuv420p.
    if (bNum("b-width") !== null && bNum("b-height") !== null) {
      ["b-width", "b-height"].forEach((id) => {
        const v = bNum(id);
        if (v % 2 !== 0) bEl(id).value = String(v - 1);
      });
    }
  }

  function applyAvailability() {
    const stealth = bStealth();
    bEl("b-chroma").disabled = stealth;
    bEl("b-block-size").disabled = stealth;
    ["b-stealth", "b-stealth-block", "b-stealth-intensity", "b-stealth-dense", "b-stealth-gaps", "b-stealth-no-audio", "b-bg-file"]
      .forEach((id) => { bEl(id).disabled = !stealth; });
    const noPassword = bEl("b-no-password").checked;
    bEl("b-password").disabled = noPassword;
    bEl("b-password-file").disabled = noPassword;
  }

  // Keep in step with safe_crf() in src/stealth.rs.
  function safeStealthCrf(symbolBits, intensity, parity, intra, block) {
    const spacing = (2 * intensity) / ((1 << symbolBits) - 1);
    const faint = 0.4 * (10 - Math.min(10, intensity));
    const parityCost = Math.log2(64 / Math.min(64, parity));
    return Math.max(0, Math.floor(12.5 + 4.2 * Math.log2(spacing / 3.33)
      - faint - parityCost - (intra ? 3 : 0) - (block < 4 ? 5 : 0)));
  }

  // Keep in step with the constructors of Grid in src/lattice.rs: these
  // layers are used unless something on the page asks for block pairs.
  function latticeGrid(width, height, intensity, size) {
    const robust = !bEl("b-stealth-dense").checked;
    if (bNum("b-stealth-block") !== null || (!robust && bEl("b-intra").checked)
      || !["", "auto", "off"].includes(bVal("b-gpu"))) return null;
    const vp9 = usesVp9();
    const step = Math.max(4, Math.round(intensity / 5));
    const share = Math.pow((0.6 * intensity) / (4.6 * step), 2);
    let coefficients = robust ? 8 : Math.min(28, Math.max(6, Math.round(share * 32) * 2));
    const blocks = Math.floor(width / 8) * Math.floor(height / 8);
    let frameBytes = blocks * coefficients / (robust ? 8 : 2);
    if (vp9) {
      coefficients = robust ? 9 : [64, 21, 10, 6].find((count) => Math.round(0.735 * intensity * Math.sqrt(64 / count)) >= 14) || 3;
      frameBytes = robust ? Math.floor(blocks * 9 / 8) : Math.floor(blocks / 8) * Math.floor(coefficients * Math.log2(3));
    }
    const enough = robust || size >= Math.floor(frameBytes / 8);
    return frameBytes >= 711 && enough ? { robust, vp9, blocks, coefficients, frameBytes } : null;
  }

  // Keep in step with Encoding::vp9() in src/main.rs.
  function usesVp9() {
    return !bEl("b-h264").checked && bVal("b-crf") === "" && bVal("b-preset") === ""
      && ["", "auto", "off"].includes(bVal("b-gpu"));
  }

  // Keep in step with Encoding::cells() in src/main.rs.
  function usesCells() {
    return ["b-cells", "b-chroma", "b-intra"].some((id) => bEl(id).checked)
      || ["b-crf", "b-preset", "b-compress"].some((id) => bVal(id) !== "")
      || !["", "auto", "off"].includes(bVal("b-gpu"));
  }

  // Keep in step with src/online.rs.
  function onlineLayout(stealth, words, fps) {
    let width = bNum("b-width"), height = bNum("b-height");
    if (width === null || height === null) {
      [width, height] = [1920, 1080];
      if (stealth && bgMeta) {
        const short = Math.min(bgMeta.width, bgMeta.height), long = Math.max(bgMeta.width, bgMeta.height);
        const side = [2160, 1440, 1080, 720, 480, 360].find((s) => s <= short) || 360;
        const ratio = [16 / 9, 4 / 3].find((r) => Math.abs(long / short / r - 1) < 0.012) || long / short;
        const other = Math.round(side * ratio / 2) * 2;
        [width, height] = bgMeta.width >= bgMeta.height ? [other, side] : [side, other];
      }
    }
    const chosen = bNum("b-width") !== null && bNum("b-height") !== null;
    const layout = () => {
      const waves = 5;
      const blocks = Math.floor(width / 8) * Math.floor(height / 8);
      if (blocks * 3 < 5376) return null;
      const bytes = Math.floor((blocks * waves - 2688) * 8 / 8192) * 512;
      const hold = Math.max(1, Math.round(fps * (stealth ? 0.467 : 0.267)));
      return { width, height, blocks, waves, pictureBytes: bytes / 8,
        frames: Math.ceil(words * 255 / bytes) * 8 * hold };
    };
    // Keep in step with src/sites.rs: other websites show nothing larger.
    const largest = bOwn().every((name) => ["youtube", "odysee"].includes(name)) ? 2160 : 1080;
    if (!chosen && Math.min(width, height) > largest) {
      const scale = largest / Math.min(width, height);
      [width, height] = [width, height].map((side) => Math.round(side * scale / 2) * 2);
    }
    let best = layout();
    // Long videos get larger pictures.
    for (const side of [360, 480, 720, 1080, 1440, 2160].filter((side) => side <= largest)) {
      const short = Math.min(width, height);
      if (chosen || !best || best.frames <= 600 * fps) break;
      if (side <= short || (side > 1080 && best.frames <= 3600 * fps)) continue;
      const other = Math.round(side * Math.max(width, height) / short / 2) * 2;
      [width, height] = width >= height ? [other, side] : [side, other];
      best = layout();
    }
    return best;
  }

  // Keep in step with Grid::total_frames() in src/lattice.rs.
  function denseFrames(data) {
    if (!bEl("b-stealth-gaps").checked || usesVp9()) return data;
    const rest = (data - 1) % 224;
    return Math.floor((data - 1) / 224) * 257 + rest + Math.floor(rest / 7) + 3;
  }

  // ---- Advice from the priority sliders --------------------------------------
  function buildAdvice() {
    const robust = Number(bEl("b-priority-robust").value);
    const stealth = bStealth();
    if (robust >= 9) {
      return { args: (stealth ? ["--stealth <background.mp4>"] : []).concat("--online"), pick: { online: true },
        why: ["Sites such as YouTube compress every video again, which destroys the other kinds. --online survives that, but every MB of your file takes half a minute of video or more. Always try a small file first."] };
    }
    const args = [];
    const why = [];
    const pick = {};
    if (stealth) {
      pick.dense = robust <= 5;
      pick.intensity = robust >= 8 ? 50 : robust >= 6 ? 40 : 25;
      if (pick.dense) { pick.intensity = Math.max(pick.intensity, 40); }
      if (pick.dense) {
        args.push("--stealth <background.mp4>", "--stealth-dense", "--stealth-intensity " + pick.intensity);
        why.push("The dense layer is by far the smallest and fastest: 10 to 20% larger than the payload. It only suits videos that stay as they are; raise the robustness slider when the video will be compressed again.");
        return { args, why, pick };
      }
      args.push("--stealth <background.mp4>", "--stealth-intensity " + pick.intensity);
      why.push("The robust layer survives another compression of good quality (x264 up to about CRF 32) and is roughly 2\u00d7 the payload.");
      why.push("Sites that compress hard, such as YouTube, destroy it; raise the robustness slider to 9 or 10 for those.");
    } else {
      why.push("The defaults are the smallest and the fastest: the bytes of the file are the pixels, so the video is about 2% larger than the file and needs no video encoder. It does not survive another compression; raise the robustness slider to 9 or 10 for YouTube and other sites.");
    }
    return { args, why, pick };
  }

  function renderAdvice() {
    const a = buildAdvice();
    const chips = bEl("b-advice-chips");
    chips.innerHTML = "";
    const list = a.args.length ? a.args : ["(no extra flags needed \u2014 the defaults already match)"];
    list.forEach((arg) => {
      const chip = document.createElement("span");
      chip.className = "chip";
      chip.textContent = arg;
      chips.appendChild(chip);
    });
    bEl("b-advice-text").textContent = a.why.join(" ");
    return a;
  }

  bEl("b-advice-apply").addEventListener("click", () => {
    const a = buildAdvice();
    const p = a.pick;
    bEl("b-online").checked = !!p.online;
    if (bStealth()) {
      bEl("b-stealth-block").value = "";
      bEl("b-fps").value = p.fps ? String(p.fps) : "";
      if (p.intensity) bEl("b-stealth-intensity").value = String(p.intensity);
      bEl("b-stealth-dense").checked = !!p.dense;
      bEl("b-preset").value = "";
      bEl("b-ecc").value = p.ecc ? String(p.ecc) : "";
      bEl("b-crf").value = p.crf ? String(p.crf) : "";
      bEl("b-intra").checked = !!p.intra;
    } else {
      ["b-compress", "b-crf", "b-preset"].forEach((id) => { bEl(id).value = ""; });
      ["b-cells", "b-intra", "b-chroma"].forEach((id) => { bEl(id).checked = false; });
      if (!["auto", "off"].includes(bVal("b-gpu"))) bEl("b-gpu").value = "";
    }
    resolveConflicts(null);
    render2();
    toast("Advice applied",
      "The recommended flags are now in the form; tweak anything and the command updates live.");
  });

  // ---- Client-side estimator ---------------------------------------------------
  function layoutFor(encrypted, parity) {
    const words = Math.ceil((encrypted + 30) / (255 - parity));
    return { words, protectedLen: 30 + words * 255 };
  }

  function clear(node) { node.innerHTML = ""; }

  function renderEstimate() {
    const dl = bEl("b-estimate");
    const warnBox = bEl("b-warnings");
    clear(dl);
    clear(warnBox);
    warnBox.classList.remove("visible");

    const addRow = (term, value, warnValue) => {
      const dt = document.createElement("dt");
      dt.textContent = term;
      const dd = document.createElement("dd");
      dd.textContent = value;
      if (warnValue) dd.className = "warn-value";
      dl.appendChild(dt);
      dl.appendChild(dd);
    };
    const addWarn = (bad, text) => {
      warnBox.classList.add("visible");
      const p = document.createElement("p");
      if (bad) p.className = "bad";
      p.textContent = (bad ? "\u26a0 " : "\u2139 ") + text;
      warnBox.appendChild(p);
    };

    const stealth = bStealth();
    const size = sourceFile ? sourceFile.size : (bNum("b-source-size") || 0);
    const name = (sourceFile ? sourceFile.name : bVal("b-source-name")) || "payload.bin";
    if (!size) {
      addWarn(false, "Pick a source file (or type its size) to compute the numbers.");
      return;
    }
    if (stealth && !bgMeta) {
      addWarn(false, "No background video measured in the browser \u2014 guessing 1920\u00d71080 as the geometry. Upload the actual video for exact frame counts (its pixels never leave your machine).");
    }
    if (!stealth && (bNum("b-width") === null) !== (bNum("b-height") === null)) {
      addWarn(false, "--width only takes effect together with --height; fill in both (or neither).");
    }

    const nameBytes = new TextEncoder().encode(name).length;
    const plain = size + 22 + nameBytes;
    const encrypted = plain + 128; // the crypto (or integrity) header precedes the payload
    const online = bOnline();
    const grid = stealth && !online ? latticeGrid(bNum("b-width") ?? (bgMeta ? bgMeta.width : 1920),
      bNum("b-height") ?? (bgMeta ? bgMeta.height : 1080), bNum("b-stealth-intensity") ?? 25, size) : null;
    const direct = !online && !stealth && !usesCells();
    const usualParity = online ? 16 : direct ? 4 : stealth
      ? (grid ? (grid.robust ? 48 : grid.vp9 ? 4 : 16) : 64)
      : { light: 64, medium: 32, high: 16 }[bEl("b-compress").value] || 32;
    bEl("b-ecc").placeholder = usualParity;
    const parity = bNum("b-ecc") ?? usualParity;
    const { words, protectedLen } = layoutFor(encrypted, parity);
    const fps = bNum("b-fps") ?? 30;
    const noPassword = bEl("b-no-password").checked;
    if (stealth && !grid && !online && parity > 64) {
      addWarn(false, "Parity " + parity + " adds ~" + (parity - 64) + "% stream size over the 64 default; lower --ecc-symbols (or --stealth-intensity) if the file size matters.");
    }

    let frames = 0;
    let est = 0;
    let crosses = false;
    if (online) {
      const layout = onlineLayout(stealth, words, fps);
      if (!layout) {
        addWarn(true, "These dimensions are too small for --online; use 640\u00d7360 or larger.");
        return;
      }
      frames = layout.frames;
      est = size * (usesVp9() ? (stealth ? 4 : 2.4) : (stealth ? 20 : 4.2));
      addRow("Data per picture", fmtBytes(layout.pictureBytes) + " (" + layout.width + "\u00d7" + layout.height + ", " + layout.waves + " bits per 8\u00d78 block)");
      addRow("Estimated MP4 size", "\u2248 " + fmtBytes(est * 0.7) + " \u2026 " + fmtBytes(est * 1.5) + "  (\u2248 " + (est / size).toFixed(0) + "\u00d7 the payload)");
      addWarn(false, "Made for sites that compress videos again. Always try a small file first: upload it, download it, and restore it.");
      if (frames / fps > 12 * 3600 && !bVal("b-split") && !bOwn().length) addWarn(true, "Longer than 12 hours, the most that YouTube accepts, unless the file can be compressed. Use --split youtube, or leave out --online when no website has to compress the video.");
    } else if (grid) {
      frames = Math.ceil((8 + 448 + protectedLen - 30) / grid.frameBytes);
      if (!grid.robust) frames = denseFrames(frames);
      const intensity = bNum("b-stealth-intensity") ?? 25;
      // Measured 720p and 1080p round trips on calm and busy backgrounds.
      const [strong, faint] = bEl("b-stealth-gaps").checked ? [1.65, 2.4] : [2, 3.6];
      if (grid.vp9) {
        const low = 1.03 + 0.4 * Math.pow(Math.max(0, 25 - intensity) / 20, 2);
        est = grid.robust ? size * 1.8 * 207 / (255 - parity) : size * low * 1.06 * 251 / (255 - parity);
      } else {
        est = grid.robust
          ? size * (intensity >= 25 ? 4.4 : 8) * 207 / (255 - parity)
          : size * (intensity >= 25 ? strong : faint) * 239 / (255 - parity);
      }
      addRow("Data per frame", fmtBytes(grid.frameBytes) + " (" + grid.blocks.toLocaleString() + " blocks \u00d7 " + grid.coefficients + " coefficients)");
      addRow("Estimated MP4 size", "\u2248 " + fmtBytes(est * (grid.vp9 ? 0.93 : 0.75)) + " \u2026 " + fmtBytes(est * (grid.vp9 ? 1.12 : 1.33)) + "  (\u2248 " + (est / size).toFixed(grid.vp9 ? 2 : 1) + "\u00d7 the payload)");
      addWarn(false, grid.robust
        ? "The robust layer survives another compression of good quality, but not a low bitrate. A lower --fps leaves more bits for every frame and helps most. Always try a small file first."
        : "The dense layer does not survive another compression (YouTube, chat apps). For those, leave --stealth-dense off.");
    } else if (stealth) {
      const block = bNum("b-stealth-block") ?? 4;
      const intensity = bNum("b-stealth-intensity") ?? 25;
      const sb = bEl("b-stealth-dense").checked ? 4 : 2;
      const bgW = bgMeta ? bgMeta.width : 1920;
      const bgH = bgMeta ? bgMeta.height : 1080;
      const width = bNum("b-width") ?? (bgW - (bgW % block));
      const height = bNum("b-height") ?? (bgH - (bgH % block));
      const columns = Math.floor(width / block);
      const rows = Math.floor(height / block);
      const pairs = Math.floor((columns - 2) / 2);
      const datarows = rows - 4;
      const frameBytes = pairs * datarows * sb / 8;
      const dataBytes = 8 + 448 + protectedLen - 30;
      frames = Math.ceil(dataBytes / Math.max(1, frameBytes));
      const spacing = (2 * intensity) / ((1 << sb) - 1);
      const safeCrf = safeStealthCrf(sb, intensity, parity, bEl("b-intra").checked, block);
      const crf = bNum("b-crf") ?? Math.min(18, safeCrf);
      addRow("Data per frame", fmtBytes(frameBytes) + " (" + pairs + " pairs \u00d7 " + datarows + " rows \u00d7 " + sb + " bits)");
      addRow("Level spacing", spacing.toFixed(1) + " luma levels \u2014 restores up to ~CRF " + safeCrf);
      if (crf > safeCrf) {
        addWarn(true, "Restore will probably FAIL: CRF " + crf + " is lossier than the level spacing survives (safe up to about CRF " + safeCrf + ", measured). Use --crf " + safeCrf + ", a higher --stealth-intensity, or drop --stealth-dense.");
      }
      // Measured 720p x264 anchors: crf16/I50/64p \u2248 6.5\u00d7 payload, crf18/I50/96p \u2248 8\u00d7.
      const mult = 6.5 * Math.pow(2, (16 - crf) * 0.05) * (1 + (intensity - 50) * 0.006)
        * (1 + (parity - 64) * 0.01) * (sb === 2 ? 3.6 * (block * block) / 16 : 1);
      est = size * mult;
      crosses = est / size > 3;
      addRow("Estimated MP4 size", "\u2248 " + fmtBytes(est * 0.75) + " \u2026 " + fmtBytes(est * 1.33) + "  (\u2248 " + (est / size).toFixed(1) + "\u00d7 the payload)", crosses);
      addRow("Same file without stealth", "\u2248 " + fmtBytes(size * 1.02) + " \u2014 a regular video wins when camouflage is not needed");
      if (pairs <= 0 || rows <= 4 || columns <= 2) {
        addWarn(true, "These dimensions are too small for the stealth anchor border; lower --stealth-block or use the background's own resolution.");
      }
    } else if (direct) {
      const block = bNum("b-block-size") ?? 8;
      const side = (n) => Math.ceil(Math.max(256, Math.floor(n / block)) / 16) * 16;
      const w = side(bNum("b-width") ?? 1920), h = side(bNum("b-height") ?? 1080);
      frames = Math.ceil(words * 255 / (w * h * 1.5 - 24));
      est = frames * (w * h / 256 * 386 + 24) + 1000;
      addRow("Data per frame", fmtBytes(w * h * 1.5 - 24) + " (" + w + "\u00d7" + h + ", bytes as pixels)");
      addRow("Estimated MP4 size", "\u2248 " + fmtBytes(est) + "  (\u2248 " + (est / size).toFixed(2) + "\u00d7 the payload)");
    } else {
      const block = bNum("b-block-size") ?? 8;
      const dw = bNum("b-width") ?? 1920, dh = bNum("b-height") ?? 1080;
      const ceilEven = (n) => n + (n % 2);
      const cellW = ceilEven(Math.max(256, Math.floor(dw / block)));
      const cellH = ceilEven(Math.max(256, Math.floor(dh / block)));
      const cells = cellW * cellH * (bEl("b-chroma").checked ? 1.5 : 1);
      frames = Math.ceil(((448 + protectedLen) * 8) / (cells * 4));
      const presetFac = { ultrafast: 1.9, superfast: 1.5, veryfast: 1.2, faster: 1.05,
        fast: 1.0, medium: 0.95, slow: 0.92, slower: 0.9, veryslow: 0.88 };
      const crf = bNum("b-crf") ?? 8;
      if (crf > 8) {
        addWarn(true, "The cell format caps CRF at 8: above it data cells can be quantised away and the restore fails. Keep --crf at 8 (or use --compress and leave --crf out).");
      }
      est = size * 1.55 * (presetFac[bVal("b-preset")] || 1.05) * Math.pow(2, (8 - crf) * 0.03);
      addRow("Cell area", Math.floor(dw / block) + "\u00d7" + Math.floor(dh / block) + " cells of " + block + "\u00d7" + block + " px (\u2248" + Math.round(cells).toLocaleString() + " effective cells)");
      addRow("Estimated MP4 size", "\u2248 " + fmtBytes(est * 0.75) + " \u2026 " + fmtBytes(est * 1.33) + "  (\u2248 " + (est / size).toFixed(2) + "\u00d7 the payload)");
    }

    addRow("Reed-Solomon stream", fmtBytes(protectedLen) + " (" + words.toLocaleString() + " codewords, " + Math.round((parity / 255) * 100) + "% parity)");
    addRow("Payload + overhead", fmtBytes(size) + " + " + fmtBytes(plain - size) + " metadata + 128 B " + (noPassword ? "integrity header" : "AES-GCM header"));
    if (frames > 0) {
      addRow("Video frames", frames.toLocaleString() + " at " + fps + " fps");
      addRow("Playback duration", fmtTime(frames / fps));
      const rate = size / (frames / fps);
      addRow("Effective data rate", fmtBytes(rate) + "/s of video");
      if (stealth && bgMeta && bgMeta.duration) {
        addRow("Background loops", Math.ceil((frames / fps) / bgMeta.duration) + "\u00d7 (background is " + fmtTime(bgMeta.duration) + ")");
      }
      if (stealth) {
        const audioRate = online ? 64 : 192; // kbit/s
        const audioBytes = (frames / fps) * audioRate * 125;
        if (bEl("b-stealth-no-audio").checked) {
          addRow("Background audio", "dropped with --stealth-no-audio (saved \u2248 " + fmtBytes(audioBytes) + ")");
        } else {
          addRow("Background audio", "muxed as AAC " + audioRate + " kbit/s (\u2248 " + fmtBytes(audioBytes) + ") \u2014 tick --stealth-no-audio to drop it");
        }
      }
      if (online) {
        addRow("Encode wall-clock guess", "\u2248 " + fmtTime(frames / (stealth ? 150 : 2000)) + " on four CPU cores at 1080p");
      } else if (grid) {
        addRow("Encode wall-clock guess", "\u2248 " + fmtTime(size / ((grid.robust ? 1 : 5) * 1024 * 1024)) + " on four CPU cores");
      } else if (stealth) {
        const block = bNum("b-stealth-block") ?? 4;
        addRow("Encode wall-clock guess", "\u2248 " + fmtTime(frames / (275 * 16 / (block * block))) + " on an AMD 760M iGPU at 720p (\u2248275 fps measured at block 4; scale for your GPU)");
      } else if (direct) {
        addRow("Encode wall-clock guess", "\u2248 " + fmtTime(size / (400 * 1024 * 1024)) + ", mostly limited by the disk");
      } else {
        addRow("Encode wall-clock guess", "\u2248 " + fmtTime(size / (11.8 * 1024 * 1024)) + " on the calibrated CPU; with a GPU encoder usually faster \u2014 run `file2video benchmark` for real numbers");
      }
    }
    if (!sourceFile && bVal("b-source-name") === "") {
      addWarn(false, "Type the real file name too if you want it in the command; the name itself costs " + (22 + nameBytes) + " bytes of stream.");
    }
  }

  // The other websites that the video is for, such as "vk=public" when
  // file2video uploads it there and "vk" when somebody does that.
  const SITES = ["odysee", "rumble", "vk", "rutube", "bilibili", "niconico"];
  function bSites() {
    return SITES.map((name) => bVal("b-" + name)).filter(Boolean);
  }

  // The names of all websites, in the order of src/sites.rs.
  function bOwn() {
    return (bVal("b-youtube") ? ["youtube"] : []).concat(bSites().map((site) => site.split("=")[0]));
  }

  // A video for a website is always one that survives it. Only Odysee does not
  // compress videos.
  function bOnline() {
    return bEl("b-online").checked || bOwn().some((name) => name !== "odysee");
  }

  // ---- Command string -----------------------------------------------------------
  function quoteArg(value) {
    return /\s/.test(value) ? '"' + value.replace(/"/g, '\\"') + '"' : value;
  }

  const UNITS = { MB: 2 ** 20, GB: 2 ** 30 };
  // How many videos --split makes; one when the size of the file is unknown.
  function partCount(split) {
    const each = parseInt(split, 10) * UNITS[split.slice(-2)];
    return Math.max(1, Math.ceil((bNum("b-source-size") || 0) / each));
  }

  function renderCommand() {
    const youtube = bVal("b-youtube");
    const online = bOnline();
    const sites = bSites();
    const sends = sites.filter((site) => site.includes("="));
    const yourself = sites.filter((site) => !site.includes("="));
    // A website brings its own --split.
    const own = bOwn().join(",");
    const chosen = bVal("b-split") === "youtube" && (!online || sites.length) ? "" : bVal("b-split");
    const split = chosen || own;
    const parts = ["file2video", "encode"];
    const src = sourceFile ? sourceFile.name : (bVal("b-source-name") || "input.bin");
    let out = bVal("b-output");
    if (!out) {
      const base = src.replace(/[\\/]+$/, "").replace(/\.[^.\/\\]+$/, "");
      out = (base || "output") + ".mp4";
    }
    parts.push(quoteArg(src), quoteArg(out));
    if (youtube) parts.push("--youtube" + (youtube === "unlisted" ? "" : "=" + youtube));
    for (const site of sends) {
      const [name, who] = site.split("=");
      parts.push("--" + name + (who === "public" && name !== "rumble" ? "=public" : ""));
    }
    if (yourself.length) parts.push("--site " + yourself.join(","));
    if (bEl("b-online").checked && (!own || own === "odysee")) parts.push("--online");
    if (bEl("b-h264").checked && (online || bStealth())) parts.push("--h264");
    if (bStealth()) {
      parts.push("--stealth", quoteArg(bVal("b-stealth") || "<background.mp4>"));
      if (!online && bNum("b-stealth-block") !== null) parts.push("--stealth-block " + bNum("b-stealth-block"));
      if (bNum("b-stealth-intensity") !== null) parts.push("--stealth-intensity " + bNum("b-stealth-intensity"));
      if (!online && bEl("b-stealth-dense").checked) parts.push("--stealth-dense");
      if (!online && bEl("b-stealth-gaps").checked) parts.push("--stealth-gaps");
      if (bEl("b-stealth-no-audio").checked) parts.push("--stealth-no-audio");
    } else {
      if (bNum("b-block-size") !== null) parts.push("--block-size " + bNum("b-block-size"));
      if (!online && bEl("b-cells").checked) parts.push("--cells");
      if (!online && bEl("b-chroma").checked) parts.push("--chroma");
    }
    if (bNum("b-width") !== null && bNum("b-height") !== null) {
      parts.push("--width " + bNum("b-width"), "--height " + bNum("b-height"));
    }
    if (bNum("b-fps") !== null) parts.push("--fps " + bNum("b-fps"));
    if (!online && bEl("b-intra").checked) parts.push("--intra");
    if (bVal("b-compress")) parts.push("--compress " + bVal("b-compress"));
    if (bNum("b-crf") !== null) parts.push("--crf " + bNum("b-crf"));
    if (bVal("b-preset")) parts.push("--preset " + bVal("b-preset"));
    if (bNum("b-ecc") !== null) parts.push("--ecc-symbols " + bNum("b-ecc"));
    if (split && split !== own) parts.push("--split " + split);
    if (split && bVal("b-missing")) parts.push("--missing " + bVal("b-missing"));
    if (bEl("b-photos").checked) parts.push("--photos false");
    if (bEl("b-verify").checked) parts.push("--verify");
    if (bNum("b-pbkdf2") !== null) parts.push("--pbkdf2-iterations " + bNum("b-pbkdf2"));
    if (bVal("b-gpu")) parts.push("--gpu " + bVal("b-gpu"));
    if (bNum("b-threads") !== null) parts.push("--threads " + bNum("b-threads"));
    if (bVal("b-optimise")) parts.push("--optimise " + bVal("b-optimise"));
    if (bEl("b-gentle").checked) parts.push("--gentle");
    if (bEl("b-log").checked) parts.push("--log");
    if (bEl("b-no-password").checked) {
      parts.push("--no-password");
    } else if (bVal("b-password-file")) {
      parts.push("--password-file", quoteArg(bVal("b-password-file")));
    } else if (bVal("b-password")) {
      parts.push("--password", quoteArg(bVal("b-password")));
    }
    // The other parts are found when they are next to the first one.
    // A name that somebody typed can be a folder. The list of its files counts
    // too, and only the encoder knows how long that is.
    const unknown = split && (split === "youtube" || split === own || !sourceFile);
    const count = split && !unknown ? partCount(split) : 1;
    const dot = out.lastIndexOf(".");
    const end = dot > Math.max(out.lastIndexOf("/"), out.lastIndexOf("\\")) ? dot : out.length;
    const number = "1".padStart(String(count).length, "0");
    const video = count > 1 ? out.slice(0, end) + ".part" + number + "of" + count + out.slice(end) : out;
    const password = bEl("b-no-password").checked ? "" : "   # asks for the password";
    // Nobody knows beforehand how many videos a website or a folder needs, so
    // there is no command that works as it is.
    const decode = (youtube && youtube !== "private") || sends.length
      ? "# give the links of all videos when encode prints more than one:\nfile2video decode <the link that encode prints> " + quoteArg(src) + password
      : yourself.length
      ? "# give the link to the video, or the links of all videos:\nfile2video decode <the link to the video> " + quoteArg(src) + password
      : unknown
      ? "# give the name of one of the videos; the others are found next to it:\n# file2video decode "
        + quoteArg(out.slice(0, end) + ".part1of<N>" + out.slice(end)) + " " + quoteArg(src) + password
      : "file2video decode " + quoteArg(video) + " " + quoteArg(src) + password;
    bEl("b-command").value = parts.join(" ") + "\n\n# later, on any machine (decoding is blind \u2014 no flags needed):\n" + decode;
  }

  function render2() {
    resolveConflicts(null);
    applyAvailability();
    renderAdvice();
    renderEstimate();
    renderCommand();
  }

  const B_IDS = ["b-priority-robust", "b-stealth-toggle",
    "b-source-size", "b-source-name", "b-output", "b-width", "b-height", "b-block-size", "b-fps",
    "b-chroma", "b-intra", "b-compress", "b-crf", "b-preset", "b-ecc", "b-pbkdf2",
    "b-no-password", "b-password", "b-password-file", "b-stealth", "b-stealth-block",
    "b-stealth-no-audio", "b-online", "b-youtube", ...SITES.map((name) => "b-" + name), "b-h264", "b-cells",
    "b-stealth-intensity", "b-stealth-dense", "b-stealth-gaps", "b-gpu", "b-threads", "b-optimise", "b-log", "b-gentle",
    "b-split", "b-missing", "b-verify", "b-photos"];
  const CLAMPS = { "b-fps": [1, 60], "b-crf": [0, 51], "b-ecc": [1, 127], "b-pbkdf2": [1, 2147483647],
    "b-threads": [0, 256], "b-stealth-intensity": [5, 50], "b-source-size": [1, 9007199254740991] };

  B_IDS.forEach((id) => {
    const node = bEl(id);
    if (!node) return;
    const onChange = () => {
      // Somebody types something else than the file that was chosen.
      if (id === "b-source-name" || id === "b-source-size") sourceFile = null;
      if (CLAMPS[id]) clampField(id, CLAMPS[id][0], CLAMPS[id][1]);
      resolveConflicts(id);
      applyAvailability();
      renderAdvice();
      renderEstimate();
      renderCommand();
    };
    node.addEventListener("input", onChange);
    node.addEventListener("change", onChange);
  });

  ["b-priority-robust"].forEach((id) => {
    bEl(id).addEventListener("input", () => { bEl(id + "-out").textContent = bEl(id).value; });
  });

  // source picker: read size + name, nothing else ever leaves the browser
  bEl("b-source-file").addEventListener("change", () => {
    const file = bEl("b-source-file").files[0];
    if (!file) { sourceFile = null; return; }
    sourceFile = file;
    bEl("b-source-size").value = String(file.size);
    bEl("b-source-name").value = file.name;
    bEl("b-source-info").textContent = file.name + " \u2014 " + fmtBytes(file.size);
    render2();
  });

  // background picker: video metadata only (resolution, duration)
  bEl("b-bg-file").addEventListener("change", () => {
    const file = bEl("b-bg-file").files[0];
    if (!file) {
      bgMeta = null;
      bEl("b-bg-info").textContent = "No background chosen \u2014 estimates then assume 1920\u00d71080.";
      render2();
      return;
    }
    const url = URL.createObjectURL(file);
    const probe = document.createElement("video");
    probe.preload = "metadata";
    probe.onloadedmetadata = () => {
      bgMeta = { width: probe.videoWidth || 0, height: probe.videoHeight || 0, duration: probe.duration || 0 };
      bEl("b-bg-info").textContent = file.name + " \u2014 " + bgMeta.width + "\u00d7" + bgMeta.height + ", " + fmtTime(bgMeta.duration);
      if (!bVal("b-stealth")) bEl("b-stealth").value = file.name;
      render2();
      URL.revokeObjectURL(url);
    };
    probe.onerror = () => {
      bgMeta = null;
      bEl("b-bg-info").textContent = file.name + " \u2014 the browser could not read its resolution; assuming 1920\u00d71080.";
      if (!bVal("b-stealth")) bEl("b-stealth").value = file.name;
      render2();
      URL.revokeObjectURL(url);
    };
    probe.src = url;
  });

  bEl("b-copy").addEventListener("click", async (event) => {
    const button = event.target;
    try { await navigator.clipboard.writeText(bEl("b-command").value); }
    catch { bEl("b-command").select(); document.execCommand("copy"); }
    button.textContent = "Copied!";
    button.classList.add("copied");
    setTimeout(() => { button.textContent = "Copy to clipboard"; button.classList.remove("copied"); }, 1500);
  });

  // Hand the shared values to the config generator (a config file stores
  // defaults; the command flags built here always win over it).
  bEl("b-to-config").addEventListener("click", () => {
    // Like the command: --online needs both, or picks a size itself.
    const sized = !bOnline() || (bVal("b-width") && bVal("b-height"));
    const share = {
      width: sized ? bVal("b-width") : "", height: sized ? bVal("b-height") : "", block_size: bVal("b-block-size"),
      fps: bVal("b-fps"), chroma: bEl("b-chroma").checked, intra: bEl("b-intra").checked,
      compress: bVal("b-compress"), crf: bVal("b-crf"), preset: bVal("b-preset"),
      ecc_symbols: bVal("b-ecc"), pbkdf2_iterations: bVal("b-pbkdf2"), threads: bVal("b-threads"),
      gpu: bVal("b-gpu"), optimise: bVal("b-optimise"),
      stealth_intensity: bVal("b-stealth-intensity"), stealth_block: bVal("b-stealth-block"),
      stealth_dense: bEl("b-stealth-dense").checked,
      stealth_gaps: bEl("b-stealth-gaps").checked,
      h264: bEl("b-h264").checked, online: bOnline(),
      cells: bEl("b-cells").checked ? "on" : "",
      photos: bEl("b-photos").checked ? "off" : "",
      stealth_no_audio: bEl("b-stealth-no-audio").checked,
    };
    FIELDS.forEach((field) => {
      const node = el(field);
      if (!(field in share)) return;
      if (node.type === "checkbox") node.checked = !!share[field];
      else node.value = share[field];
    });
    render();
    switchTab("config");
    toast("Config generator filled",
      "The shared values from the command builder are now in the config form. Note: a config file stores defaults \u2014 flags from the builder's command always win.");
  });

  function switchTab(name) {
    bEl("tab-config").hidden = name !== "config";
    bEl("tab-builder").hidden = name !== "builder";
    bEl("tabbtn-config").classList.toggle("active", name === "config");
    bEl("tabbtn-builder").classList.toggle("active", name === "builder");
  }
  bEl("tabbtn-config").addEventListener("click", () => switchTab("config"));
  bEl("tabbtn-builder").addEventListener("click", () => switchTab("builder"));

  render2();
})();
