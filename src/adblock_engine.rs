use crate::config::LiteMode;
use crate::navigation::is_third_party;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;

#[derive(Clone)]
pub struct AdblockService {
    lite_level: Arc<AtomicU8>,
    eco_media: Arc<AtomicBool>,
}

fn encode_lite(mode: LiteMode) -> u8 {
    match mode {
        LiteMode::Off => 0,
        LiteMode::EcoSave => 1,
        LiteMode::UltraNoJs => 2,
    }
}

fn decode_lite(v: u8) -> LiteMode {
    match v {
        1 => LiteMode::EcoSave,
        2 => LiteMode::UltraNoJs,
        _ => LiteMode::Off,
    }
}

impl AdblockService {
    pub fn new(_enabled: bool, lite_mode: bool, _whitelist: Vec<String>) -> Self {
        let initial = if lite_mode {
            LiteMode::EcoSave
        } else {
            LiteMode::Off
        };
        Self {
            lite_level: Arc::new(AtomicU8::new(encode_lite(initial))),
            eco_media: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn spawn_background_update(&self) {}

    #[allow(dead_code)]
    pub fn is_enabled(&self) -> bool {
        false
    }

    #[allow(dead_code)]
    pub fn toggle_global(&self) -> bool {
        false
    }

    #[allow(dead_code)]
    pub fn is_shield_active_for(&self, _source_url: &str) -> bool {
        false
    }

    #[allow(dead_code)]
    pub fn toggle_domain(&self, _domain: &str) -> bool {
        false
    }

    #[allow(dead_code)]
    pub fn export_whitelist(&self) -> Vec<String> {
        Vec::new()
    }

    #[allow(dead_code)]
    pub fn should_block(&self, _request_url: &str, _source_url: &str, _resource_type: &str) -> bool {
        false
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn lite_mode(&self) -> LiteMode {
        decode_lite(self.lite_level.load(Ordering::Relaxed))
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn set_lite_mode(&self, mode: LiteMode) {
        self.lite_level.store(encode_lite(mode), Ordering::Relaxed);
    }

    pub fn is_lite_mode(&self) -> bool {
        self.lite_mode() != LiteMode::Off
    }

    #[allow(dead_code)]
    pub fn toggle_lite_mode(&self) -> bool {
        let next = match self.lite_mode() {
            LiteMode::Off => LiteMode::EcoSave,
            LiteMode::EcoSave | LiteMode::UltraNoJs => LiteMode::Off,
        };
        self.set_lite_mode(next);
        next != LiteMode::Off
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn set_eco_media_mode(&self, enabled: bool) {
        self.eco_media.store(enabled, Ordering::Relaxed);
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn is_eco_media_mode(&self) -> bool {
        self.eco_media.load(Ordering::Relaxed)
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn toggle_eco_media_mode(&self) -> bool {
        let prev = self.eco_media.fetch_xor(true, Ordering::Relaxed);
        !prev
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn should_block_for_lite_mode(
        &self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
    ) -> bool {
        if !self.is_lite_mode() {
            return false;
        }
        match resource_type {
            "image" | "font" | "media" => true,
            "script" => is_third_party(request_url, source_url),
            _ => false,
        }
    }
}

/// Returns a scriptlet for `LiteMode::EcoSave` that disables CSS animations
/// and throttles `requestAnimationFrame` while keeping core site JavaScript & WebGL working.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn lite_save_script() -> &'static str {
    r#"(function() {
  if (window.__hbLiteSaveInstalled) return;
  window.__hbLiteSaveInstalled = true;

  const isLite = () => window.__hbLiteSave === true;

  // Throttle requestAnimationFrame to ~10fps when EcoSave is active
  try {
    const origRaf = window.requestAnimationFrame.bind(window);
    const origCancel = window.cancelAnimationFrame.bind(window);
    window.requestAnimationFrame = function(cb) {
      if (isLite()) {
        return window.setTimeout(() => cb(performance.now()), 100);
      }
      return origRaf(cb);
    };
    window.cancelAnimationFrame = function(id) {
      window.clearTimeout(id);
      return origCancel(id);
    };
  } catch {}

  function injectCss() {
    if (!isLite() || document.getElementById("hb-lite-save-css")) return;
    const target = document.head || document.documentElement;
    if (!target) return;
    const style = document.createElement("style");
    style.id = "hb-lite-save-css";
    style.textContent = `
      *, *::before, *::after {
        animation-duration: 0s !important;
        animation-delay: 0s !important;
        transition-duration: 0s !important;
        transition-delay: 0s !important;
        scroll-behavior: auto !important;
      }
      video, audio {
        display: none !important;
      }
    `;
    target.appendChild(style);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", injectCss, { once: true });
  } else {
    injectCss();
  }
})();"#
}

/// Returns a lightweight, debounced document-start scriptlet that reduces video/audio/image
/// quality on low-spec PCs when `window.__hbEcoMedia === true`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn eco_media_script() -> &'static str {
    r#"(function() {
  if (window.__hbEcoMediaInstalled) return;
  window.__hbEcoMediaInstalled = true;

  const isEco = () => window.__hbEcoMedia === true;

  // 0a. Cap devicePixelRatio to 0.6 and hardwareConcurrency to 2 in eco mode
  //     to shrink WebGL/canvas buffers, tile LOD, and WASM Worker pool memory
  try {
    const nativeDpr = window.devicePixelRatio || 1;
    Object.defineProperty(window, "devicePixelRatio", {
      configurable: true,
      get() { return isEco() ? Math.min(nativeDpr, 0.6) : nativeDpr; }
    });
    const nativeCores = navigator.hardwareConcurrency || 4;
    Object.defineProperty(navigator, "hardwareConcurrency", {
      configurable: true,
      get() { return isEco() ? Math.min(nativeCores, 2) : nativeCores; }
    });
  } catch {}

  // 0b. Throttle requestAnimationFrame when idle (>3s without user input) or hidden
  try {
    let lastActive = Date.now();
    const markActive = () => { lastActive = Date.now(); };
    for (const ev of ["pointerdown", "pointermove", "wheel", "keydown", "touchstart"]) {
      window.addEventListener(ev, markActive, { passive: true, capture: true });
    }
    const origRaf = window.requestAnimationFrame.bind(window);
    const origCancel = window.cancelAnimationFrame.bind(window);
    window.requestAnimationFrame = function(cb) {
      if (isEco() && (document.hidden || Date.now() - lastActive > 3000)) {
        return window.setTimeout(() => cb(performance.now()), 250);
      }
      return origRaf(cb);
    };
    window.cancelAnimationFrame = function(id) {
      window.clearTimeout(id);
      return origCancel(id);
    };
  } catch {}

  // 0c. Disable MSAA, prefer low-power GPU, and cap WebGL max texture/renderbuffer size
  try {
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function(type, attrs) {
      if (isEco() && typeof type === "string" && /webgl/i.test(type)) {
        const next = Object.assign({}, attrs || {}, {
          antialias: false,
          powerPreference: "low-power"
        });
        return origGetContext.call(this, type, next);
      }
      return origGetContext.call(this, type, attrs);
    };
    const patchGetParam = (Ctor) => {
      if (!Ctor || !Ctor.prototype || !Ctor.prototype.getParameter) return;
      const orig = Ctor.prototype.getParameter;
      Ctor.prototype.getParameter = function(pname) {
        const val = orig.call(this, pname);
        if (isEco() && (pname === 0x0D33 || pname === 0x851C || pname === 0x84E8) && typeof val === "number") {
          return Math.min(val, 2048);
        }
        return val;
      };
    };
    patchGetParam(window.WebGLRenderingContext);
    patchGetParam(window.WebGL2RenderingContext);
  } catch {}

  // 1. Reject heavy AV1 codec when eco media mode is active so lighter H.264 is chosen
  try {
    if (window.MediaSource && typeof MediaSource.isTypeSupported === "function") {
      const origIsType = MediaSource.isTypeSupported.bind(MediaSource);
      MediaSource.isTypeSupported = function(mime) {
        if (isEco() && typeof mime === "string" && /av01/i.test(mime)) {
          return false;
        }
        return origIsType(mime);
      };
    }
  } catch {}

  try {
    if (window.HTMLMediaElement && typeof HTMLMediaElement.prototype.canPlayType === "function") {
      const origCanPlay = HTMLMediaElement.prototype.canPlayType;
      HTMLMediaElement.prototype.canPlayType = function(mime) {
        if (isEco() && typeof mime === "string" && /av01/i.test(mime)) {
          return "";
        }
        return origCanPlay.call(this, mime);
      };
    }
  } catch {}

  function pickLowestSrcset(srcset) {
    const parts = srcset.split(",").map((s) => s.trim()).filter(Boolean);
    if (parts.length <= 1) return null;
    let best = parts[0];
    let bestScore = Infinity;
    for (const part of parts) {
      const tokens = part.split(/\s+/);
      let score = 1;
      if (tokens.length > 1) {
        const desc = tokens[tokens.length - 1];
        const num = parseFloat(desc);
        if (!Number.isNaN(num)) {
          score = desc.endsWith("w") ? num : num * 1000;
        }
      }
      if (score < bestScore) {
        bestScore = score;
        best = tokens[0] + (tokens.length > 1 ? " " + tokens[tokens.length - 1] : "");
      }
    }
    return best;
  }

  const processed = new WeakSet();
  let timer = 0;
  let obs = null;

  function applyEcoDom() {
    timer = 0;
    if (!isEco()) {
      if (obs) {
        obs.disconnect();
        obs = null;
      }
      return;
    }

    document.querySelectorAll("img, source").forEach((el) => {
      if (processed.has(el)) return;
      processed.add(el);
      if (el.tagName === "IMG") {
        if (el.getAttribute("loading") !== "lazy") el.setAttribute("loading", "lazy");
        if (el.getAttribute("decoding") !== "async") el.setAttribute("decoding", "async");
      }
      const ss = el.getAttribute("srcset");
      if (ss && ss.includes(",")) {
        const low = pickLowestSrcset(ss);
        if (low && low !== ss) el.setAttribute("srcset", low);
      }
    });

    document.querySelectorAll("video, audio").forEach((m) => {
      if (processed.has(m)) return;
      processed.add(m);
      if (m.paused && m.getAttribute("preload") !== "none") {
        m.setAttribute("preload", "none");
      }
      if (m.hasAttribute("autoplay") && m.muted) {
        m.removeAttribute("autoplay");
      }
    });

    if (/(^|\.)youtube\.com$/i.test(location.hostname)) {
      try {
        localStorage.setItem(
          "yt-player-quality",
          JSON.stringify({ data: "large", expiration: Date.now() + 86400000, creation: Date.now() })
        );
      } catch {}
      const player = document.getElementById("movie_player");
      if (player && typeof player.setPlaybackQualityRange === "function") {
        try {
          player.setPlaybackQualityRange("medium", "large");
        } catch {}
      }
    }
  }

  function scheduleEco() {
    if (!isEco() || timer) return;
    timer = setTimeout(applyEcoDom, 250);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", applyEcoDom, { once: true });
  } else {
    applyEcoDom();
  }
  try {
    obs = new MutationObserver(scheduleEco);
    obs.observe(document.documentElement, { childList: true, subtree: true });
  } catch {}
})();"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lite_mode_blocks_media_fonts_images_and_3p_scripts() {
        let svc = AdblockService::new(false, false, Vec::new());
        assert!(!svc.should_block_for_lite_mode(
            "https://example.com/pic.png",
            "https://example.com/",
            "image"
        ));

        assert!(svc.toggle_lite_mode());
        assert!(svc.should_block_for_lite_mode(
            "https://example.com/pic.png",
            "https://example.com/",
            "image"
        ));
        assert!(svc.should_block_for_lite_mode(
            "https://example.com/font.woff2",
            "https://example.com/",
            "font"
        ));
        assert!(svc.should_block_for_lite_mode(
            "https://other.net/widget.js",
            "https://example.com/",
            "script"
        ));
        assert!(!svc.should_block_for_lite_mode(
            "https://cdn.example.com/app.js",
            "https://www.example.com/",
            "script"
        ));
        assert!(!svc.should_block_for_lite_mode(
            "https://example.com/style.css",
            "https://example.com/",
            "stylesheet"
        ));
    }

    #[test]
    fn eco_media_toggle_and_scriptlet() {
        let svc = AdblockService::new(false, false, Vec::new());
        assert!(!svc.is_eco_media_mode());
        assert!(svc.toggle_eco_media_mode());
        assert!(svc.is_eco_media_mode());
        svc.set_eco_media_mode(false);
        assert!(!svc.is_eco_media_mode());

        let js = eco_media_script();
        assert!(js.contains("devicePixelRatio"));
        assert!(js.contains("requestAnimationFrame"));
        assert!(js.contains("av01"));
        assert!(js.contains("setPlaybackQualityRange"));
        assert!(js.contains("loading"));
        assert!(js.contains("srcset"));
        assert!(js.contains("WeakSet"));
    }

    #[test]
    fn lite_mode_enum_and_save_script() {
        let svc = AdblockService::new(false, false, Vec::new());
        assert_eq!(svc.lite_mode(), LiteMode::Off);
        svc.set_lite_mode(LiteMode::UltraNoJs);
        assert_eq!(svc.lite_mode(), LiteMode::UltraNoJs);
        assert!(svc.is_lite_mode());
        assert!(!svc.toggle_lite_mode());
        assert_eq!(svc.lite_mode(), LiteMode::Off);

        let js = lite_save_script();
        assert!(js.contains("animation-duration"));
        assert!(js.contains("requestAnimationFrame"));
    }
}
