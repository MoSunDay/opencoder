//! `/bg` — fullscreen session-scoped background shell viewer & controller.
//!
//! Displays the current session's background shells (`bash`/`powershell`
//! launched with `background: true`), live/paginated output tail, and supports
//! two-click single-shell cancellation (`c` twice) without blocking the UI
//! event loop on file I/O, store reads, or HTTP requests.

#[path = "bg_detail_render.rs"]
mod render;
pub(crate) use render::render as render_detail;

use std::cell::Cell;
use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::oneshot;

/// Display & control metadata for one session-scoped background shell.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct BgEntry {
    pub bg_id: String,
    pub command: String,
    #[serde(default)]
    pub workdir: String,
    #[serde(default)]
    pub pid: u32,
    pub status: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub output_path: String,
    #[serde(default)]
    pub started_at: i64,
    #[serde(default)]
    pub completed_at: Option<i64>,
    #[serde(default)]
    pub summary: Option<String>,
}

impl BgEntry {
    pub fn is_running(&self) -> bool {
        self.status == "running"
    }
}

/// Bounded paginated output slice shown in the `/bg` detail pane.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct BgOutputChunk {
    pub content: String,
    #[serde(default)]
    pub total_lines: usize,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub has_more: bool,
}

/// High-level outcome of handling one key event inside [`BgView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BgKeyOutcome {
    Consumed,
    Close,
    RequestRefresh,
    RequestOutput(String),
    RequestCancel(String),
}

/// Fullscreen `/bg` view state (pure state + non-blocking oneshot receivers).
pub struct BgView {
    pub entries: Vec<BgEntry>,
    pub selected: usize,
    pub scroll: u32,
    pub output_cache: HashMap<String, BgOutputChunk>,
    pub confirm_cancel_id: Option<String>,
    pub status_hint: Option<String>,
    pub loading: bool,
    pub last_detail_lines: Cell<u32>,
    pub(crate) refresh_rx: Option<oneshot::Receiver<anyhow::Result<Vec<BgEntry>>>>,
    pub(crate) output_rx: Option<(String, oneshot::Receiver<anyhow::Result<BgOutputChunk>>)>,
    pub(crate) cancel_rx: Option<(String, oneshot::Receiver<anyhow::Result<String>>)>,
}

impl BgView {
    pub fn new(entries: Vec<BgEntry>) -> Self {
        let selected = entries.len().saturating_sub(1);
        Self {
            entries,
            selected,
            scroll: 0,
            output_cache: HashMap::new(),
            confirm_cancel_id: None,
            status_hint: None,
            loading: false,
            last_detail_lines: Cell::new(0),
            refresh_rx: None,
            output_rx: None,
            cancel_rx: None,
        }
    }

    pub fn new_loading() -> Self {
        let mut v = Self::new(Vec::new());
        v.loading = true;
        v
    }

    pub fn selected_entry(&self) -> Option<&BgEntry> {
        self.entries.get(self.selected)
    }

    pub fn selected_bg_id(&self) -> Option<&str> {
        self.selected_entry().map(|e| e.bg_id.as_str())
    }

    /// Replace entries while preserving selection on the same `bg_id` when
    /// still present (otherwise clamping cleanly to the latest entry).
    pub fn apply_entries(&mut self, entries: Vec<BgEntry>) {
        let prev_id = self.selected_bg_id().map(str::to_string);
        self.entries = entries;
        self.loading = false;
        if self.entries.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            self.confirm_cancel_id = None;
            return;
        }
        if let Some(id) = prev_id {
            if let Some(pos) = self.entries.iter().position(|e| e.bg_id == id) {
                self.selected = pos;
            } else {
                self.selected = self.entries.len().saturating_sub(1);
                self.scroll = 0;
            }
        } else {
            self.selected = self.entries.len().saturating_sub(1);
        }
        // Clear stale cancel confirmation if the armed shell already finished.
        if let Some(armed) = self.confirm_cancel_id.as_deref() {
            let still_running = self
                .entries
                .iter()
                .any(|e| e.bg_id == armed && e.is_running());
            if !still_running {
                self.confirm_cancel_id = None;
            }
        }
    }

    pub fn apply_output(&mut self, bg_id: String, chunk: BgOutputChunk) {
        self.output_cache.insert(bg_id, chunk);
    }

    pub fn move_selection(&mut self, delta: i32) -> bool {
        if self.entries.is_empty() {
            self.selected = 0;
            return false;
        }
        let max = self.entries.len() as i32 - 1;
        let next = ((self.selected as i32) + delta).clamp(0, max) as usize;
        let changed = next != self.selected;
        self.selected = next;
        if changed {
            self.scroll = 0;
            self.confirm_cancel_id = None;
        }
        changed
    }

    pub fn scroll_up(&mut self, step: u32) {
        self.scroll = self.scroll.saturating_sub(step);
    }

    pub fn scroll_down(&mut self, step: u32) {
        self.scroll = (self.scroll + step).min(self.last_detail_lines.get());
    }

    /// Process one key event. Two-click `c` confirmation prevents accidental
    /// termination; any non-`c` navigation or Esc disarms the confirmation.
    pub(crate) fn handle_key(&mut self, k: KeyEvent, page_step: u32) -> BgKeyOutcome {
        let step = page_step.max(1);
        match (k.code, k.modifiers) {
            (KeyCode::Esc, _) | (KeyCode::Char('q'), KeyModifiers::NONE) => {
                self.confirm_cancel_id = None;
                BgKeyOutcome::Close
            }
            (KeyCode::Up, _) | (KeyCode::Char('k'), KeyModifiers::NONE) => {
                self.status_hint = None;
                if self.move_selection(-1) {
                    if let Some(id) = self.selected_bg_id() {
                        return BgKeyOutcome::RequestOutput(id.to_string());
                    }
                }
                BgKeyOutcome::Consumed
            }
            (KeyCode::Down, _) | (KeyCode::Char('j'), KeyModifiers::NONE) => {
                self.status_hint = None;
                if self.move_selection(1) {
                    if let Some(id) = self.selected_bg_id() {
                        return BgKeyOutcome::RequestOutput(id.to_string());
                    }
                }
                BgKeyOutcome::Consumed
            }
            (KeyCode::PageUp, _) | (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.confirm_cancel_id = None;
                self.scroll_up(step);
                BgKeyOutcome::Consumed
            }
            (KeyCode::PageDown, _) | (KeyCode::Char('d'), KeyModifiers::CONTROL) => {
                self.confirm_cancel_id = None;
                self.scroll_down(step);
                BgKeyOutcome::Consumed
            }
            (KeyCode::Home, _) | (KeyCode::Char('g'), KeyModifiers::NONE) => {
                self.confirm_cancel_id = None;
                self.scroll = 0;
                BgKeyOutcome::Consumed
            }
            (KeyCode::End, _) | (KeyCode::Char('G'), KeyModifiers::SHIFT | KeyModifiers::NONE) => {
                self.confirm_cancel_id = None;
                self.scroll = self.last_detail_lines.get();
                BgKeyOutcome::Consumed
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                self.confirm_cancel_id = None;
                self.status_hint = Some("正在刷新…".into());
                BgKeyOutcome::RequestRefresh
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) => self.handle_cancel_key(),
            _ => {
                self.confirm_cancel_id = None;
                BgKeyOutcome::Consumed
            }
        }
    }

    fn handle_cancel_key(&mut self) -> BgKeyOutcome {
        let Some(entry) = self.selected_entry() else {
            return BgKeyOutcome::Consumed;
        };
        let bg_id = entry.bg_id.clone();
        let status = entry.status.clone();
        if !entry.is_running() {
            self.confirm_cancel_id = None;
            self.status_hint = Some(format!("{bg_id} 已结束（{status}）"));
            return BgKeyOutcome::Consumed;
        }
        if self.confirm_cancel_id.as_deref() == Some(bg_id.as_str()) {
            self.confirm_cancel_id = None;
            self.status_hint = Some(format!("正在终止 {bg_id}…"));
            return BgKeyOutcome::RequestCancel(bg_id);
        }
        self.confirm_cancel_id = Some(bg_id.clone());
        self.status_hint = Some(format!("再按一次 c 确认终止 {bg_id}（其他键取消）"));
        BgKeyOutcome::Consumed
    }

    pub fn has_inflight_refresh(&self) -> bool {
        self.refresh_rx.is_some()
    }

    pub fn has_running(&self) -> bool {
        self.entries.iter().any(BgEntry::is_running)
    }
}

#[cfg(test)]
#[path = "bg_detail_tests.rs"]
mod tests;
