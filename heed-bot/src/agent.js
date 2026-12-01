// Heed's meeting bot agent. Runs in the meeting page before the page's own
// scripts, injected over CDP (Page.addScriptToEvaluateOnNewDocument).
//
// It does four things:
// 1. Collects the call's remote audio: every audio track an RTCPeerConnection
//    receives (and, as a fallback for web clients that decode audio
//    themselves, whatever a page AudioContext plays), mixed into one
//    16 kHz mono stream. An AudioWorklet cuts it into 100 ms PCM16 frames
//    and each goes to Rust through the `audioBinding` CDP binding as base64:
//    a little-endian u32 sequence number, then the samples.
// 2. Answers the page's camera and microphone requests with a branded video
//    tile and a silent track, so nothing from this machine reaches the call.
// 3. Watches the active-speaker indicator and the chat, and reports through
//    the `eventBinding` binding as JSON.
// 4. Gives Rust small helpers on `window.__heedBot` to find, click and fill
//    the join form from selector tables.
//
// Rust replaces the placeholder in the last line with the config as JSON.
(function heedAgent(config) {
  "use strict";
  if (window.__heedBot) return;

  const OurAudioContext = window.AudioContext;
  const ours = new WeakSet();

  const emit = (event) => {
    try {
      window[config.eventBinding](JSON.stringify(event));
    } catch (_) {
      // The binding isn't there in frames Rust doesn't watch.
    }
  };
  const log = (message) => emit({ type: "log", message: String(message) });

  // ---------------------------------------------------------------- audio

  // Linear resampler to 16 kHz with PCM16 framing. Shared by the worklet
  // (through its source text) and the ScriptProcessor fallback.
  class HeedResampler {
    constructor(rate) {
      this.step = rate / 16000;
      this.p = 0;
      this.last = 0;
      this.buf = new Int16Array(1600);
      this.n = 0;
      this.seq = 0;
    }
    push(x, out) {
      const n = x.length;
      let p = this.p;
      while (Math.floor(p) + 1 <= n) {
        const i = Math.floor(p);
        const a = i === 0 ? this.last : x[i - 1];
        let s = a + (x[i] - a) * (p - i);
        s = s > 1 ? 1 : s < -1 ? -1 : s;
        this.buf[this.n++] = s < 0 ? s * 32768 : s * 32767;
        if (this.n === 1600) {
          out.push({ seq: this.seq++, pcm: this.buf });
          this.buf = new Int16Array(1600);
          this.n = 0;
        }
        p += this.step;
      }
      this.p = p - n;
      if (n) this.last = x[n - 1];
    }
  }

  const WORKLET = `${HeedResampler.toString()}
class HeedTap extends AudioWorkletProcessor {
  constructor() { super(); this.r = new HeedResampler(sampleRate); this.silence = new Float32Array(128); }
  process(inputs) {
    // No input yet still counts as time in the call.
    const ch = (inputs[0] && inputs[0][0]) || this.silence;
    const out = [];
    this.r.push(ch, out);
    for (const f of out) this.port.postMessage(f, [f.pcm.buffer]);
    return true;
  }
}
registerProcessor("heed-tap", HeedTap);`;

  const send = (frame) => {
    const bytes = new Uint8Array(4 + frame.pcm.length * 2);
    const view = new DataView(bytes.buffer);
    view.setUint32(0, frame.seq >>> 0, true);
    for (let i = 0; i < frame.pcm.length; i++) {
      view.setInt16(4 + i * 2, frame.pcm[i], true);
    }
    let binary = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      binary += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    try {
      window[config.audioBinding](btoa(binary));
    } catch (_) {}
  };

  const audio = {
    ctx: null,
    rtc: null, // remote call tracks
    fallback: null, // what page AudioContexts play, muted while rtc has tracks
    seen: new Set(),
    pending: [],
    rtcCount: 0,
    keepAlive: [],
  };

  // Chrome only feeds a remote WebRTC track into WebAudio while a media
  // element plays it, so each one gets a muted <audio>.
  const play = (stream) => {
    const el = new Audio();
    el.muted = true;
    el.srcObject = stream;
    el.play().catch(() => {});
    audio.keepAlive.push(el);
  };

  const attach = (track, kind) => {
    const stream = new MediaStream([track]);
    if (kind === "rtc") play(stream);
    const source = audio.ctx.createMediaStreamSource(stream);
    source.connect(kind === "rtc" ? audio.rtc : audio.fallback);
    if (kind === "rtc") audio.rtcCount++;
    audio.fallback.gain.value = audio.rtcCount > 0 ? 0 : 1;
  };

  const addTrack = (track, kind) => {
    if (!track || track.kind !== "audio" || audio.seen.has(track.id)) return;
    audio.seen.add(track.id);
    if (audio.ctx) attach(track, kind);
    else audio.pending.push([track, kind]);
  };

  const startTap = async (ctx, input) => {
    const sink = ctx.createGain();
    sink.gain.value = 0;
    sink.connect(ctx.destination);
    try {
      const url = URL.createObjectURL(
        new Blob([WORKLET], { type: "application/javascript" }),
      );
      await ctx.audioWorklet.addModule(url);
      const node = new AudioWorkletNode(ctx, "heed-tap", {
        numberOfInputs: 1,
        numberOfOutputs: 1,
        outputChannelCount: [1],
        channelCount: 1,
        channelCountMode: "explicit",
        channelInterpretation: "speakers",
      });
      node.port.onmessage = (e) => send(e.data);
      input.connect(node);
      node.connect(sink);
      emit({ type: "capture", mode: "worklet", rate: ctx.sampleRate });
    } catch (e) {
      // A page policy can refuse the worklet module; the main thread can
      // still do the same work.
      log(`AudioWorklet unavailable (${e}); using ScriptProcessor`);
      const node = ctx.createScriptProcessor(4096, 1, 1);
      const r = new HeedResampler(ctx.sampleRate);
      node.onaudioprocess = (e) => {
        const out = [];
        r.push(e.inputBuffer.getChannelData(0), out);
        out.forEach(send);
      };
      input.connect(node);
      node.connect(sink);
      emit({ type: "capture", mode: "script_processor", rate: ctx.sampleRate });
    }
  };

  const startCapture = () => {
    if (audio.ctx) return true;
    let ctx;
    try {
      ctx = new OurAudioContext({ sampleRate: 16000 });
    } catch (_) {
      ctx = new OurAudioContext();
    }
    ours.add(ctx);
    audio.ctx = ctx;
    const mix = ctx.createGain();
    mix.channelCount = 1;
    mix.channelCountMode = "explicit";
    audio.rtc = ctx.createGain();
    audio.fallback = ctx.createGain();
    audio.rtc.connect(mix);
    audio.fallback.connect(mix);
    for (const [track, kind] of audio.pending.splice(0)) attach(track, kind);
    startTap(ctx, mix);
    setInterval(() => {
      if (ctx.state === "suspended") ctx.resume().catch(() => {});
    }, 1000);
    return true;
  };

  const OrigPC = window.RTCPeerConnection;
  if (OrigPC) {
    class HeedPeerConnection extends OrigPC {
      constructor(...args) {
        super(...args);
        this.addEventListener("track", (e) => addTrack(e.track, "rtc"));
      }
    }
    window.RTCPeerConnection = HeedPeerConnection;
    if (window.webkitRTCPeerConnection) {
      window.webkitRTCPeerConnection = HeedPeerConnection;
    }
  }

  // Fallback: a web client that decodes audio itself plays it through an
  // AudioContext. Copy whatever reaches a page context's speakers.
  const taps = new WeakMap();
  const origConnect = AudioNode.prototype.connect;
  AudioNode.prototype.connect = function (destination, ...rest) {
    const result = origConnect.call(this, destination, ...rest);
    try {
      const ctx = this.context;
      if (
        destination instanceof AudioDestinationNode &&
        ctx instanceof OurAudioContext &&
        !ours.has(ctx)
      ) {
        let tap = taps.get(ctx);
        if (!tap) {
          tap = ctx.createMediaStreamDestination();
          taps.set(ctx, tap);
          tap.stream.getAudioTracks().forEach((t) => addTrack(t, "context"));
        }
        origConnect.call(this, tap);
      }
    } catch (_) {}
    return result;
  };

  // ------------------------------------------------- camera and microphone

  const tile = { canvas: null, stream: null, taking: false, silent: null };

  const MARK = "M7 3.5V20.5M7 13a5 5 0 0 1 10 0v1.5";
  const drawTile = () => {
    const c = tile.canvas;
    const g = c.getContext("2d");
    const w = c.width;
    const h = c.height;
    g.fillStyle = "#15141c";
    g.fillRect(0, 0, w, h);
    const glow = g.createRadialGradient(
      w / 2,
      h * 0.42,
      0,
      w / 2,
      h * 0.42,
      h * 0.6,
    );
    glow.addColorStop(0, "rgba(109, 107, 224, 0.38)");
    glow.addColorStop(1, "rgba(109, 107, 224, 0)");
    g.fillStyle = glow;
    g.fillRect(0, 0, w, h);

    const size = h * 0.3;
    g.save();
    g.translate(w / 2 - size / 2, h * 0.42 - size / 2);
    g.scale(size / 24, size / 24);
    g.strokeStyle = "#f4f3f8";
    g.lineWidth = 2.5;
    g.lineCap = "round";
    g.stroke(new Path2D(MARK));
    g.fillStyle = "#a3a1f2";
    g.beginPath();
    g.arc(17, 19.25, 2, 0, Math.PI * 2);
    g.fill();
    g.restore();

    g.textAlign = "center";
    g.textBaseline = "middle";
    g.fillStyle = "#f4f3f8";
    g.font = `600 ${Math.round(h * 0.05)}px -apple-system, "Segoe UI", Roboto, sans-serif`;
    g.fillText(config.name, w / 2, h * 0.7);

    const label = tile.taking ? config.tile.taking : config.tile.paused;
    g.font = `500 ${Math.round(h * 0.036)}px -apple-system, "Segoe UI", Roboto, sans-serif`;
    const textWidth = g.measureText(label).width;
    const pillH = h * 0.07;
    const pillW = textWidth + pillH * 1.6;
    const x = w / 2 - pillW / 2;
    const y = h * 0.8;
    g.fillStyle = "rgba(255, 255, 255, 0.08)";
    g.beginPath();
    g.roundRect(x, y, pillW, pillH, pillH / 2);
    g.fill();
    g.fillStyle = tile.taking ? "#6fd39b" : "#8a8896";
    g.beginPath();
    g.arc(x + pillH * 0.55, y + pillH / 2, pillH * 0.16, 0, Math.PI * 2);
    g.fill();
    g.fillStyle = "#d9d8e0";
    g.fillText(label, w / 2 + pillH * 0.25, y + pillH / 2);
  };

  const tileTrack = () => {
    if (!tile.stream) {
      tile.canvas = document.createElement("canvas");
      tile.canvas.width = 1280;
      tile.canvas.height = 720;
      drawTile();
      tile.stream = tile.canvas.captureStream(5);
      // A canvas stream only sends frames when it is drawn.
      setInterval(drawTile, 400);
    }
    return tile.stream.getVideoTracks()[0].clone();
  };

  const silentTrack = () => {
    if (!tile.silent) {
      const ctx = new OurAudioContext();
      ours.add(ctx);
      const source = ctx.createConstantSource();
      source.offset.value = 0;
      const out = ctx.createMediaStreamDestination();
      source.connect(out);
      source.start();
      tile.silent = out.stream;
    }
    return tile.silent.getAudioTracks()[0].clone();
  };

  const devices = navigator.mediaDevices;
  if (devices && devices.getUserMedia) {
    const origGUM = devices.getUserMedia.bind(devices);
    devices.getUserMedia = async (constraints = {}) => {
      const tracks = [];
      if (constraints.audio) tracks.push(silentTrack());
      if (constraints.video) tracks.push(tileTrack());
      return tracks.length ? new MediaStream(tracks) : origGUM(constraints);
    };
  }

  // ---------------------------------------------------- finding elements

  const visible = (el) =>
    el.getClientRects().length > 0 &&
    getComputedStyle(el).visibility !== "hidden";

  // What an element says about itself, one part at a time.
  const labels = (el) =>
    [
      el.getAttribute("aria-label"),
      el.getAttribute("title"),
      el.getAttribute("placeholder"),
      el.getAttribute("data-tooltip"),
      (el.innerText || el.value || "").trim().slice(0, 300),
    ].filter(Boolean);
  const label = (el) => labels(el).join(" | ");

  // A spec is a list of {css, text}: the first candidate that matches wins.
  // `text` is a case-insensitive regex tested against each of the element's
  // labels (aria-label, title, placeholder, tooltip, text); with css "body"
  // it is tested against the page's whole text.
  const find = (spec) => {
    for (const { css, text } of spec) {
      const re = text ? new RegExp(text, "i") : null;
      if (css === "body") {
        if (re && document.body && re.test(document.body.innerText || "")) {
          return document.body;
        }
        continue;
      }
      let nodes;
      try {
        nodes = document.querySelectorAll(css);
      } catch (_) {
        continue;
      }
      for (const el of nodes) {
        if (visible(el) && (!re || labels(el).some((l) => re.test(l))))
          return el;
      }
    }
    return null;
  };

  const usable = (el) =>
    el && !el.disabled && el.getAttribute("aria-disabled") !== "true";

  // ------------------------------------------------------------ speakers

  let speaker;
  const watchSpeakers = () => {
    const spec = config.speakers;
    if (!spec || !spec.tiles.length) return;
    let current = null;
    outer: for (const tileCss of spec.tiles) {
      let tiles;
      try {
        tiles = document.querySelectorAll(tileCss);
      } catch (_) {
        continue;
      }
      for (const t of tiles) {
        const speaking = spec.speaking.some((css) => {
          try {
            return t.matches(css) || t.querySelector(css);
          } catch (_) {
            return false;
          }
        });
        if (!speaking) continue;
        for (const css of spec.names) {
          const el = css === ":scope" ? t : t.querySelector(css);
          const name =
            el &&
            (
              el.getAttribute("data-self-name") ||
              (css === ":scope" && el.getAttribute("aria-label")) ||
              el.innerText ||
              ""
            ).trim();
          if (name) {
            current = name.split("\n")[0].slice(0, 80);
            break outer;
          }
        }
      }
    }
    if (current !== speaker && current !== config.name) {
      speaker = current;
      emit({ type: "speaker", name: current });
    }
  };

  // ---------------------------------------------------------------- chat

  const stopPhrase = new RegExp(config.stopPhrase, "i");
  let stopSent = false;
  const typing = (node) =>
    node.parentElement &&
    node.parentElement.closest("[contenteditable], textarea, input");
  const scanForStop = (root) => {
    if (stopSent) return;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let node = walker.currentNode; node; node = walker.nextNode()) {
      if (node.nodeType !== Node.TEXT_NODE) continue;
      const text = node.textContent;
      if (text.length < 40 && stopPhrase.test(text) && !typing(node)) {
        stopSent = true;
        emit({ type: "chat_stop", text: text.trim() });
        return;
      }
    }
  };
  const watchChat = () => {
    new MutationObserver((records) => {
      for (const r of records) {
        if (r.type === "characterData") scanForStop(r.target);
        r.addedNodes.forEach(scanForStop);
      }
    }).observe(document.documentElement, {
      childList: true,
      characterData: true,
      subtree: true,
    });
  };

  // -------------------------------------------------------- Rust's helpers

  Object.defineProperty(window, "__heedBot", {
    enumerable: false,
    value: {
      /** Scrolls the first match into view; returns its centre. */
      locate(spec, requireUsable) {
        const el = find(spec);
        if (!el || (requireUsable && !usable(el))) return null;
        el.scrollIntoView({ block: "center", inline: "center" });
        const r = el.getBoundingClientRect();
        return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
      },
      /** Clicks the first match from script. */
      click(spec) {
        const el = find(spec);
        if (!usable(el)) return false;
        el.click();
        return true;
      },
      /** Focuses the first matching field and selects what's in it. */
      focus(spec) {
        const el = find(spec);
        if (!el) return false;
        el.focus();
        if (typeof el.select === "function") el.select();
        else document.execCommand("selectAll");
        return true;
      },
      /**
       * Whether a mic or camera toggle is on: "on", "off", or null when it
       * can't tell. Its label says what clicking does ("Turn off
       * microphone" means it is on), so labels come first, then
       * data-is-muted, then aria-pressed/aria-checked.
       */
      toggle(spec, onWhen, offWhen) {
        const el = find(spec);
        if (!el) return null;
        const parts = labels(el);
        if (onWhen && parts.some((l) => new RegExp(onWhen, "i").test(l)))
          return "on";
        if (offWhen && parts.some((l) => new RegExp(offWhen, "i").test(l)))
          return "off";
        const muted = el.getAttribute("data-is-muted");
        if (muted !== null) return muted === "true" ? "off" : "on";
        const state =
          el.getAttribute("aria-pressed") ??
          el.getAttribute("aria-checked") ??
          (el.type === "checkbox" ? String(el.checked) : null);
        return state === null ? null : state === "true" ? "on" : "off";
      },
      /** The text in the first matching field. */
      value(spec) {
        const el = find(spec);
        if (!el) return null;
        return el.value ?? el.innerText ?? "";
      },
      exists(spec) {
        return !!find(spec);
      },
      /** Names of the specs in `table` that match now. */
      probe(table) {
        return Object.keys(table).filter((name) => find(table[name]));
      },
      /** The most elements any one selector matches. */
      count(selectors) {
        let most = 0;
        for (const css of selectors) {
          try {
            const n = [...document.querySelectorAll(css)].filter(
              visible,
            ).length;
            most = Math.max(most, n);
          } catch (_) {}
        }
        return most;
      },
      /** Reads a number from the first match's label, such as "People (4)". */
      number(spec) {
        const el = find(spec);
        const m = el && label(el).match(/(\d+)/);
        return m ? Number(m[1]) : null;
      },
      startCapture,
      setTaking(taking) {
        tile.taking = !!taking;
        if (tile.canvas) drawTile();
      },
      startWatching() {
        if (this.watching) return;
        this.watching = true;
        setInterval(watchSpeakers, 400);
        watchChat();
      },
      stats() {
        return {
          tracks: audio.seen.size,
          rtc: audio.rtcCount,
          context: audio.ctx ? audio.ctx.state : null,
          rate: audio.ctx ? audio.ctx.sampleRate : null,
        };
      },
      // For tests: plays a tone into the capture as if it came from the call.
      testTone(hz) {
        startCapture();
        const ctx = new OurAudioContext();
        ours.add(ctx);
        const osc = ctx.createOscillator();
        osc.frequency.value = hz || 440;
        const out = ctx.createMediaStreamDestination();
        osc.connect(out);
        osc.start();
        addTrack(out.stream.getAudioTracks()[0], "rtc");
        return true;
      },
    },
  });
})(__HEED_CONFIG__);
