//! Non-blocking TUI runtime controller for the `/bg` fullscreen view.
//!
//! Keeps all store reads, bounded output-file tailing, and remote Server API
//! calls off the UI event loop via spawned Tokio tasks + `oneshot` receivers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use crossterm::event::KeyEvent;
use opencoder_core::Config;
use opencoder_session::tools::bash::bg_launch::{BgShellSnapshot, StopOutcome};
use opencoder_session::tools::bg_tool::{read_output_page, DEFAULT_LIMIT};
use opencoder_store::{BgShellRecord, Store};
use tokio::sync::oneshot;

use crate::bg_detail::{BgEntry, BgKeyOutcome, BgOutputChunk, BgView};
use crate::remote::client::ServerClient;

const AUTO_REFRESH_TICKS: u64 = 8;

/// App-owned controller for the fullscreen `/bg` overlay.
#[derive(Default)]
pub(crate) struct BgUi {
    view: Option<BgView>,
    ticks_since_refresh: u64,
}

impl BgUi {
    pub(crate) fn view(&self) -> Option<&BgView> {
        self.view.as_ref()
    }

    pub(crate) fn close(&mut self) {
        self.view = None;
        self.ticks_since_refresh = 0;
    }

    pub(crate) fn open(&mut self, store: &Arc<dyn Store>, sid: &str, cfg: &Config, remote: bool) {
        let mut view = BgView::new_loading();
        spawn_refresh(&mut view, store, sid, cfg, remote);
        self.view = Some(view);
        self.ticks_since_refresh = 0;
    }

    /// Intercept a key while `/bg` is open. Returns `true` when consumed.
    pub(crate) fn handle_key(
        &mut self,
        k: KeyEvent,
        term_h: u16,
        store: &Arc<dyn Store>,
        sid: &str,
        cfg: &Config,
        remote: bool,
    ) -> bool {
        let Some(view) = self.view.as_mut() else {
            return false;
        };
        let page = u32::from(term_h.saturating_sub(8).max(4));
        match view.handle_key(k, page) {
            BgKeyOutcome::Close => self.close(),
            BgKeyOutcome::Consumed => {}
            BgKeyOutcome::RequestRefresh => spawn_refresh(view, store, sid, cfg, remote),
            BgKeyOutcome::RequestOutput(id) => spawn_output(view, &id, store, sid, cfg, remote),
            BgKeyOutcome::RequestCancel(id) => spawn_cancel(view, &id, store, sid, cfg, remote),
        }
        true
    }

    /// Poll completed oneshot fetches and periodically refresh live shells.
    pub(crate) fn tick(
        &mut self,
        store: &Arc<dyn Store>,
        sid: &str,
        cfg: &Config,
        remote: bool,
    ) -> bool {
        let Some(view) = self.view.as_mut() else {
            return false;
        };
        let mut changed = false;

        if let Some(rx) = view.refresh_rx.as_mut() {
            match rx.try_recv() {
                Ok(Ok(entries)) => {
                    view.refresh_rx = None;
                    view.apply_entries(entries);
                    if let Some(id) = view.selected_bg_id().map(str::to_string) {
                        spawn_output(view, &id, store, sid, cfg, remote);
                    }
                    changed = true;
                }
                Ok(Err(err)) => {
                    view.refresh_rx = None;
                    view.loading = false;
                    view.status_hint = Some(format!("刷新失败: {err:#}"));
                    changed = true;
                }
                Err(oneshot::error::TryRecvError::Closed) => {
                    view.refresh_rx = None;
                    view.loading = false;
                    changed = true;
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }

        if let Some((bg_id, mut rx)) = view.output_rx.take() {
            match rx.try_recv() {
                Ok(Ok(chunk)) => {
                    view.apply_output(bg_id, chunk);
                    changed = true;
                }
                Ok(Err(err)) => {
                    view.status_hint = Some(format!("读取输出失败: {err:#}"));
                    changed = true;
                }
                Err(oneshot::error::TryRecvError::Empty) => view.output_rx = Some((bg_id, rx)),
                Err(oneshot::error::TryRecvError::Closed) => {}
            }
        }

        if let Some((bg_id, mut rx)) = view.cancel_rx.take() {
            match rx.try_recv() {
                Ok(Ok(msg)) => {
                    view.status_hint = Some(msg);
                    spawn_refresh(view, store, sid, cfg, remote);
                    changed = true;
                }
                Ok(Err(err)) => {
                    view.status_hint = Some(format!("终止 {bg_id} 失败: {err:#}"));
                    changed = true;
                }
                Err(oneshot::error::TryRecvError::Empty) => view.cancel_rx = Some((bg_id, rx)),
                Err(oneshot::error::TryRecvError::Closed) => {}
            }
        }

        if view.has_running() && !view.has_inflight_refresh() {
            self.ticks_since_refresh += 1;
            if self.ticks_since_refresh >= AUTO_REFRESH_TICKS {
                self.ticks_since_refresh = 0;
                spawn_refresh(view, store, sid, cfg, remote);
            }
        } else {
            self.ticks_since_refresh = 0;
        }
        changed
    }
}

fn spawn_refresh(view: &mut BgView, store: &Arc<dyn Store>, sid: &str, cfg: &Config, remote: bool) {
    let (tx, rx) = oneshot::channel();
    view.refresh_rx = Some(rx);
    let (store, sid, proxy) = (
        Arc::clone(store),
        sid.to_string(),
        cfg.network.proxy.clone(),
    );
    tokio::spawn(async move {
        let res = if remote {
            fetch_remote_entries(&store, &sid, proxy.as_deref()).await
        } else {
            fetch_local_entries(&store, &sid).await
        };
        let _ = tx.send(res);
    });
}

fn spawn_output(
    view: &mut BgView,
    bg_id: &str,
    store: &Arc<dyn Store>,
    sid: &str,
    cfg: &Config,
    remote: bool,
) {
    let path_hint = view
        .entries
        .iter()
        .find(|e| e.bg_id == bg_id)
        .map(|e| e.output_path.clone())
        .filter(|p| !p.is_empty());
    let (tx, rx) = oneshot::channel();
    view.output_rx = Some((bg_id.to_string(), rx));
    let (store, sid, id, proxy) = (
        Arc::clone(store),
        sid.to_string(),
        bg_id.to_string(),
        cfg.network.proxy.clone(),
    );
    tokio::spawn(async move {
        let res = if remote {
            fetch_remote_output(&store, &sid, &id, proxy.as_deref()).await
        } else {
            fetch_local_output(&store, &sid, &id, path_hint).await
        };
        let _ = tx.send(res);
    });
}

fn spawn_cancel(
    view: &mut BgView,
    bg_id: &str,
    store: &Arc<dyn Store>,
    sid: &str,
    cfg: &Config,
    remote: bool,
) {
    let (tx, rx) = oneshot::channel();
    view.cancel_rx = Some((bg_id.to_string(), rx));
    let (store, sid, id, proxy) = (
        Arc::clone(store),
        sid.to_string(),
        bg_id.to_string(),
        cfg.network.proxy.clone(),
    );
    tokio::spawn(async move {
        let res = if remote {
            cancel_remote(&store, &sid, &id, proxy.as_deref()).await
        } else {
            cancel_local(&store, &sid, &id).await
        };
        let _ = tx.send(res);
    });
}

async fn fetch_local_entries(store: &Arc<dyn Store>, session_id: &str) -> Result<Vec<BgEntry>> {
    let live = opencoder_session::list_live_bg_shells(session_id);
    let mut live_map: HashMap<String, BgEntry> = live
        .iter()
        .map(|s| (s.bg_id.clone(), entry_from_snapshot(s)))
        .collect();
    let mut merged = Vec::new();
    for rec in store.list_bg_shells(session_id).await.unwrap_or_default() {
        merged.push(
            live_map
                .remove(&rec.bg_id)
                .unwrap_or_else(|| entry_from_record(rec)),
        );
    }
    for snap in live {
        if let Some(item) = live_map.remove(&snap.bg_id) {
            merged.push(item);
        }
    }
    Ok(merged)
}

async fn fetch_local_output(
    store: &Arc<dyn Store>,
    session_id: &str,
    bg_id: &str,
    path_hint: Option<String>,
) -> Result<BgOutputChunk> {
    let path = match path_hint {
        Some(p) => PathBuf::from(p),
        None => {
            if let Some(s) = opencoder_session::get_live_bg_shell(session_id, bg_id) {
                s.output_path
            } else if let Some(r) = store.get_bg_shell_in_session(session_id, bg_id).await? {
                PathBuf::from(r.output_path)
            } else {
                anyhow::bail!("no background shell {bg_id} in session");
            }
        }
    };
    tokio::task::spawn_blocking(move || {
        let probe = read_output_page(&path, 1, 1).map_err(anyhow::Error::msg)?;
        let start = probe.total_lines.saturating_sub(DEFAULT_LIMIT).max(1);
        let page = read_output_page(&path, start, DEFAULT_LIMIT).map_err(anyhow::Error::msg)?;
        Ok(BgOutputChunk {
            content: page.content,
            total_lines: page.total_lines,
            offset: page.offset,
            limit: page.limit,
            has_more: page.has_more,
        })
    })
    .await?
}

async fn cancel_local(store: &Arc<dyn Store>, session_id: &str, bg_id: &str) -> Result<String> {
    match opencoder_session::cancel_bg_shell(session_id, bg_id, Some(store)).await {
        StopOutcome::Stopped => Ok(format!("已终止 {bg_id}")),
        StopOutcome::AlreadyFinished(st) => Ok(format!("{bg_id} 已处于 {} 状态", st.as_str())),
        StopOutcome::NotFound => anyhow::bail!("未找到后台 shell {bg_id}"),
    }
}

async fn remote_client_for(
    store: &Arc<dyn Store>,
    session_id: &str,
    proxy: Option<&str>,
) -> Result<ServerClient> {
    let runtime = store.harness_runtime(session_id).await?;
    let Some(remote) = runtime.and_then(|r| r.remote) else {
        anyhow::bail!("当前会话未绑定远程 Server");
    };
    ServerClient::new(&remote.server_url, proxy)
}

async fn fetch_remote_entries(
    store: &Arc<dyn Store>,
    session_id: &str,
    proxy: Option<&str>,
) -> Result<Vec<BgEntry>> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Payload {
        Wrapped { shells: Vec<BgEntry> },
        Bare(Vec<BgEntry>),
    }
    let client = remote_client_for(store, session_id, proxy).await?;
    let payload: Payload = client
        .get(&format!("/api/sessions/{session_id}/bg"))
        .await?;
    Ok(match payload {
        Payload::Wrapped { shells } => shells,
        Payload::Bare(shells) => shells,
    })
}

async fn fetch_remote_output(
    store: &Arc<dyn Store>,
    session_id: &str,
    bg_id: &str,
    proxy: Option<&str>,
) -> Result<BgOutputChunk> {
    let client = remote_client_for(store, session_id, proxy).await?;
    client
        .get(&format!(
            "/api/sessions/{session_id}/bg/{bg_id}/output?offset=1&limit={DEFAULT_LIMIT}"
        ))
        .await
}

async fn cancel_remote(
    store: &Arc<dyn Store>,
    session_id: &str,
    bg_id: &str,
    proxy: Option<&str>,
) -> Result<String> {
    let client = remote_client_for(store, session_id, proxy).await?;
    let _ = client
        .post(
            &format!("/api/sessions/{session_id}/bg/{bg_id}/cancel"),
            &serde_json::json!({}),
        )
        .await?;
    Ok(format!("已请求终止 {bg_id}"))
}

fn entry_from_snapshot(s: &BgShellSnapshot) -> BgEntry {
    BgEntry {
        bg_id: s.bg_id.clone(),
        command: s.command.clone(),
        workdir: s.workdir.to_string_lossy().into_owned(),
        pid: s.pid,
        status: s.status.as_str().to_string(),
        exit_code: s.exit_code,
        output_path: s.output_path.to_string_lossy().into_owned(),
        started_at: s.started_at_ms,
        completed_at: s.completed_at_ms,
        summary: None,
    }
}

fn entry_from_record(r: BgShellRecord) -> BgEntry {
    BgEntry {
        bg_id: r.bg_id,
        command: r.command,
        workdir: r.workdir,
        pid: r.pid,
        status: r.status.as_str().to_string(),
        exit_code: r.exit_code,
        output_path: r.output_path,
        started_at: r.started_at,
        completed_at: r.completed_at,
        summary: r.summary,
    }
}
