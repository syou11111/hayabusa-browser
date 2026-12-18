use crate::navigation::is_third_party;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone)]
pub struct AdblockService {
    lite_mode: Arc<AtomicBool>,
    eco_media: Arc<AtomicBool>,
}

impl AdblockService {
    pub fn new(_enabled: bool, lite_mode: bool, _whitelist: Vec<String>) -> Self {
        Self {
            lite_mode: Arc::new(AtomicBool::new(lite_mode)),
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

    pub fn is_lite_mode(&self) -> bool {
        self.lite_mode.load(Ordering::Relaxed)
    }

    pub fn toggle_lite_mode(&self) -> bool {
        let prev = self.lite_mode.fetch_xor(true, Ordering::Relaxed);
        !prev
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

/// Returns a lightweight, debounced document-start scriptlet that reduces video/audio/image
/// quality on low-spec PCs when `window.__hbEcoMedia === true`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn eco_media_script() -> &'static str {
    r#"(function() {
  if (window.__hbEcoMediaInstalled) return;
  window.__hbEcoMediaInstalled = true;

  const isEco = () => window.__hbEcoMedia === true;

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
        assert!(js.contains("av01"));
        assert!(js.contains("setPlaybackQualityRange"));
        assert!(js.contains("loading"));
        assert!(js.contains("srcset"));
        assert!(js.contains("WeakSet"));
    }
}
