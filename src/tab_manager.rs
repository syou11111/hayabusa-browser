use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

impl TabId {
    pub fn next() -> Self {
        Self(NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabLifecycle {
    Unloaded,
    Active,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Suspended,
    Discarded,
}

pub const ZOOM_STEPS: &[f64] = &[0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

pub fn next_zoom_in(current: f64) -> f64 {
    ZOOM_STEPS
        .iter()
        .copied()
        .find(|&z| z > current + 0.001)
        .unwrap_or(*ZOOM_STEPS.last().unwrap())
}

pub fn next_zoom_out(current: f64) -> f64 {
    ZOOM_STEPS
        .iter()
        .rev()
        .copied()
        .find(|&z| z < current - 0.001)
        .unwrap_or(*ZOOM_STEPS.first().unwrap())
}

#[derive(Debug, Clone)]
pub struct TabMeta {
    pub id: TabId,
    pub title: String,
    pub url: String,
    pub pinned: bool,
    pub is_loading: bool,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub is_audio_playing: bool,
    pub blocked_count: u32,
    pub zoom_factor: f64,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub lifecycle: TabLifecycle,
    pub last_active: Instant,
}

impl TabMeta {
    pub fn new(url: String) -> Self {
        let initial_title = if url.is_empty() {
            "New Tab".to_string()
        } else {
            url.clone()
        };
        Self {
            id: TabId::next(),
            title: initial_title,
            url,
            pinned: false,
            is_loading: false,
            is_audio_playing: false,
            blocked_count: 0,
            zoom_factor: 1.0,
            can_go_back: false,
            can_go_forward: false,
            lifecycle: TabLifecycle::Unloaded,
            last_active: Instant::now(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
}

const MAX_CLOSED_STACK: usize = 30;

pub struct WindowTabs {
    pub tabs: Vec<TabMeta>,
    pub active_index: usize,
    pub closed_stack: Vec<ClosedTab>,
}

impl WindowTabs {
    pub fn new(initial_url: String) -> Self {
        Self {
            tabs: vec![TabMeta::new(initial_url)],
            active_index: 0,
            closed_stack: Vec::new(),
        }
    }

    pub fn active_tab(&self) -> Option<&TabMeta> {
        self.tabs.get(self.active_index)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut TabMeta> {
        self.tabs.get_mut(self.active_index)
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn tab_mut_by_id(&mut self, id: TabId) -> Option<&mut TabMeta> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn new_tab(&mut self, url: String, activate: bool) -> TabId {
        let meta = TabMeta::new(url);
        let id = meta.id;
        let insert_idx = if activate {
            (self.active_index + 1).min(self.tabs.len())
        } else {
            self.tabs.len()
        };
        // Keep pinned tabs grouped at the front
        let pinned_end = self.tabs.iter().take_while(|t| t.pinned).count();
        let insert_idx = insert_idx.max(pinned_end);
        self.tabs.insert(insert_idx, meta);
        if activate {
            self.active_index = insert_idx;
            self.tabs[insert_idx].last_active = Instant::now();
        } else if insert_idx <= self.active_index {
            self.active_index += 1;
        }
        id
    }

    pub fn activate_tab(&mut self, index: usize) -> Option<TabId> {
        if index >= self.tabs.len() {
            return None;
        }
        if let Some(prev) = self.tabs.get_mut(self.active_index) {
            prev.last_active = Instant::now();
        }
        self.active_index = index;
        let tab = &mut self.tabs[index];
        tab.last_active = Instant::now();
        Some(tab.id)
    }

    pub fn activate_next(&mut self) -> Option<TabId> {
        if self.tabs.is_empty() {
            return None;
        }
        let next = (self.active_index + 1) % self.tabs.len();
        self.activate_tab(next)
    }

    pub fn activate_prev(&mut self) -> Option<TabId> {
        if self.tabs.is_empty() {
            return None;
        }
        let prev = if self.active_index == 0 {
            self.tabs.len() - 1
        } else {
            self.active_index - 1
        };
        self.activate_tab(prev)
    }

    /// Closes tab at `index`. Returns `(removed_meta, new_active_tab_id)`.
    pub fn close_tab(&mut self, index: usize) -> Option<(TabMeta, Option<TabId>)> {
        if index >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(index);
        if !removed.url.is_empty() {
            if self.closed_stack.len() >= MAX_CLOSED_STACK {
                self.closed_stack.remove(0);
            }
            self.closed_stack.push(ClosedTab {
                url: removed.url.clone(),
                title: removed.title.clone(),
                pinned: removed.pinned,
            });
        }

        if self.tabs.is_empty() {
            self.active_index = 0;
            return Some((removed, None));
        }

        if index < self.active_index {
            self.active_index -= 1;
        } else if self.active_index >= self.tabs.len() {
            self.active_index = self.tabs.len() - 1;
        }
        let active_id = self.tabs[self.active_index].id;
        self.tabs[self.active_index].last_active = Instant::now();
        Some((removed, Some(active_id)))
    }

    pub fn reopen_closed_tab(&mut self) -> Option<TabId> {
        let closed = self.closed_stack.pop()?;
        let id = self.new_tab(closed.url, true);
        if let Some(tab) = self.tab_mut_by_id(id) {
            tab.title = closed.title;
            tab.pinned = closed.pinned;
        }
        if closed.pinned {
            if let Some(idx) = self.index_of(id) {
                self.reposition_pinned(idx);
            }
        }
        Some(id)
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn toggle_pin(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs[index].pinned = !self.tabs[index].pinned;
        self.reposition_pinned(index);
    }

    fn reposition_pinned(&mut self, index: usize) {
        let active_id = self.active_tab().map(|t| t.id);
        let tab = self.tabs.remove(index);
        let target = if tab.pinned {
            self.tabs.iter().take_while(|t| t.pinned).count()
        } else {
            self.tabs.iter().take_while(|t| t.pinned).count()
        };
        self.tabs.insert(target, tab);
        if let Some(aid) = active_id {
            if let Some(new_active) = self.index_of(aid) {
                self.active_index = new_active;
            }
        }
    }

    /// Selects non-active, non-audio-playing `Active` tabs idle longer than `suspend_after_secs`.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn select_tabs_to_suspend(&self, now: Instant, suspend_after_secs: u64) -> Vec<TabId> {
        let threshold = Duration::from_secs(suspend_after_secs);
        self.tabs
            .iter()
            .enumerate()
            .filter(|(idx, tab)| {
                *idx != self.active_index
                    && tab.lifecycle == TabLifecycle::Active
                    && !tab.is_audio_playing
                    && now.saturating_duration_since(tab.last_active) >= threshold
            })
            .map(|(_, tab)| tab.id)
            .collect()
    }

    /// Counts `Active` + `Suspended` tabs; if > `max_loaded_tabs`, returns oldest non-active,
    /// non-pinned, non-audio tabs to discard down to `max_loaded_tabs`.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn select_tabs_to_discard(&self, max_loaded_tabs: usize) -> Vec<TabId> {
        let loaded_count = self
            .tabs
            .iter()
            .filter(|t| matches!(t.lifecycle, TabLifecycle::Active | TabLifecycle::Suspended))
            .count();

        if loaded_count <= max_loaded_tabs {
            return Vec::new();
        }
        let excess = loaded_count - max_loaded_tabs;

        let mut candidates: Vec<&TabMeta> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(idx, tab)| {
                *idx != self.active_index
                    && !tab.pinned
                    && !tab.is_audio_playing
                    && matches!(tab.lifecycle, TabLifecycle::Active | TabLifecycle::Suspended)
            })
            .map(|(_, t)| t)
            .collect();

        if candidates.len() > excess {
            candidates.select_nth_unstable_by_key(excess - 1, |t| t.last_active);
            candidates[..excess].sort_by_key(|t| t.last_active);
        } else {
            candidates.sort_by_key(|t| t.last_active);
        }
        candidates.into_iter().take(excess).map(|t| t.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_and_background_tabs() {
        let mut wt = WindowTabs::new("https://a.com".to_string());
        assert_eq!(wt.tabs[0].lifecycle, TabLifecycle::Unloaded);

        let bg = wt.new_tab("https://b.com".to_string(), false);
        assert_eq!(wt.active_index, 0);
        assert_eq!(wt.tab_mut_by_id(bg).unwrap().lifecycle, TabLifecycle::Unloaded);

        let fg = wt.new_tab("https://c.com".to_string(), true);
        assert_eq!(wt.active_index, 1);
        assert_eq!(wt.active_tab().unwrap().id, fg);
    }

    #[test]
    fn close_and_reopen_stack() {
        let mut wt = WindowTabs::new("https://a.com".to_string());
        wt.new_tab("https://b.com".to_string(), true);
        wt.new_tab("https://c.com".to_string(), true);

        let (removed, next_id) = wt.close_tab(2).unwrap();
        assert_eq!(removed.url, "https://c.com");
        assert!(next_id.is_some());
        assert_eq!(wt.tabs.len(), 2);

        let reopened = wt.reopen_closed_tab().unwrap();
        assert_eq!(wt.active_tab().unwrap().id, reopened);
        assert_eq!(wt.active_tab().unwrap().url, "https://c.com");
    }

    #[test]
    fn pin_keeps_front_grouping() {
        let mut wt = WindowTabs::new("https://a.com".to_string());
        let b = wt.new_tab("https://b.com".to_string(), true);
        let c = wt.new_tab("https://c.com".to_string(), true);

        wt.toggle_pin(2); // pin c
        assert_eq!(wt.tabs[0].id, c);
        assert!(wt.tabs[0].pinned);
        assert_eq!(wt.active_tab().unwrap().id, c);

        // New tab goes after pinned tabs
        let d = wt.new_tab("https://d.com".to_string(), false);
        assert_eq!(wt.tabs[0].id, c);
        assert!(wt.index_of(d).unwrap() >= 1);
        let _ = b;
    }

    #[test]
    fn suspend_and_lru_discard_respect_protections() {
        let mut wt = WindowTabs::new("https://0.com".to_string());
        let now = Instant::now();
        let old = now - Duration::from_secs(300);
        let older = now - Duration::from_secs(600);

        let t1 = wt.new_tab("https://1.com".to_string(), false);
        let t2 = wt.new_tab("https://2.com".to_string(), false);
        let t3 = wt.new_tab("https://3.com".to_string(), false);
        let t4 = wt.new_tab("https://4.com".to_string(), false);

        for t in &mut wt.tabs {
            t.lifecycle = TabLifecycle::Active;
            t.last_active = now;
        }
        wt.tab_mut_by_id(t1).unwrap().last_active = older;
        wt.tab_mut_by_id(t1).unwrap().pinned = true; // protected by pin
        wt.tab_mut_by_id(t2).unwrap().last_active = older;
        wt.tab_mut_by_id(t2).unwrap().is_audio_playing = true; // protected by audio
        wt.tab_mut_by_id(t3).unwrap().last_active = older; // oldest eligible
        wt.tab_mut_by_id(t4).unwrap().last_active = old; // second oldest eligible

        let to_suspend = wt.select_tabs_to_suspend(now, 180);
        assert!(to_suspend.contains(&t1));
        assert!(!to_suspend.contains(&t2)); // audio playing
        assert!(to_suspend.contains(&t3));
        assert!(to_suspend.contains(&t4));

        // 5 loaded tabs, limit 3 -> excess 2 -> t3 then t4
        let to_discard = wt.select_tabs_to_discard(3);
        assert_eq!(to_discard, vec![t3, t4]);
    }

    #[test]
    fn zoom_steps_up_down_and_clamps() {
        assert!((next_zoom_in(1.0) - 1.1).abs() < 1e-6);
        assert!((next_zoom_in(1.1) - 1.25).abs() < 1e-6);
        assert!((next_zoom_in(3.0) - 3.0).abs() < 1e-6);
        assert!((next_zoom_out(1.0) - 0.9).abs() < 1e-6);
        assert!((next_zoom_out(0.5) - 0.5).abs() < 1e-6);
    }
}
