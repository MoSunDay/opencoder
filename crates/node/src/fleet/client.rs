use super::NodeService;
mod delta;
mod report;
mod skip;
use anyhow::{bail, Context, Result};
use futures::{FutureExt, SinkExt, StreamExt};
use opencoder_core::fleet::*;
use report::{begin_report, ReportFrames};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        client::IntoClientRequest,
        protocol::{frame::coding::CloseCode, WebSocketConfig},
        Message,
    },
};

pub async fn run(remote: &str, token: &str, service: Arc<dyn NodeService>) -> Result<()> {
    if token.trim().is_empty() {
        bail!("agent token required");
    }
    let mut url = reqwest::Url::parse(remote)?;
    let scheme = match url.scheme() {
        "http" => "ws",
        "https" => "wss",
        _ => bail!("remote must use http or https"),
    };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("invalid remote scheme"))?;
    url.set_path("/api/nodes/channel");
    url.query_pairs_mut()
        .clear()
        .append_pair("node_id", &service.registration().id);
    let capacity = Arc::new(tokio::sync::Semaphore::new(128));
    loop {
        if !service.reconnect_allowed(remote).await? {
            return Ok(());
        }
        let outcome = connection(url.as_str(), token, service.clone(), capacity.clone()).await;
        if let Err(error) = outcome {
            tracing::error!(%error, "node channel disconnected; local execution continues");
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

async fn connection(
    url: &str,
    token: &str,
    service: Arc<dyn NodeService>,
    capacity: Arc<tokio::sync::Semaphore>,
) -> Result<()> {
    connection_with_period(
        url,
        token,
        service,
        capacity,
        std::time::Duration::from_millis(HEARTBEAT_MS),
    )
    .await
}

async fn connection_with_period(
    url: &str,
    token: &str,
    service: Arc<dyn NodeService>,
    capacity: Arc<tokio::sync::Semaphore>,
    period: std::time::Duration,
) -> Result<()> {
    let mut request = url.into_client_request()?;
    request.headers_mut().insert(
        reqwest::header::AUTHORIZATION,
        format!("Bearer {token}").parse()?,
    );
    request
        .headers_mut()
        .insert(INDEX_REPORT_ACK_HEADER, "1".parse()?);
    if service.supports_index_deltas() {
        request.headers_mut().insert(
            INDEX_REPORT_DELTA_HEADER,
            INDEX_REPORT_DELTA_VERSION.parse()?,
        );
    }
    // Image attachments ride a single server→node command frame (up to
    // `MAX_COMMAND_BYTES`); the client default frame cap is only 16 MiB.
    let config = WebSocketConfig {
        max_frame_size: Some(MAX_COMMAND_BYTES),
        max_message_size: Some(MAX_COMMAND_BYTES),
        ..Default::default()
    };
    let (socket, response) = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        connect_async_with_config(request, Some(config), true),
    )
    .await??;
    let flow_controlled = response
        .headers()
        .get(INDEX_REPORT_ACK_HEADER)
        .is_some_and(|value| value == "1");
    let incremental = service.supports_index_deltas()
        && flow_controlled
        && response
            .headers()
            .get(INDEX_REPORT_DELTA_HEADER)
            .is_some_and(|v| v == INDEX_REPORT_DELTA_VERSION);
    let mut baseline = delta::DeltaState::default();
    let mut published = skip::PublishedInventory::default();
    let mut brain = tokio::task::JoinSet::new();
    let mut brain_frames = std::collections::VecDeque::new();
    let (mut writer, mut reader) = socket.split();
    send(
        &mut writer,
        &NodeFrame::Hello {
            registration: service.registration(),
            snapshot: service.snapshot(),
        },
    )
    .await?;
    let (tx, mut rx) = mpsc::channel::<NodeFrame>(128);
    if let Some(notice_rx) = service.event_notices() {
        tokio::spawn(forward_event_notices(notice_rx, tx.clone()));
    }
    let (report_trigger, mut report_requests) = mpsc::channel::<()>(1);
    let (admission_tx, admission_rx) = mpsc::channel(128);
    let admission_capacity = Arc::new(tokio::sync::Semaphore::new(128));
    let mut admissions = tokio::task::JoinSet::new();
    admissions.spawn(execute_admissions(
        service.clone(),
        admission_rx,
        tx.clone(),
        report_trigger.clone(),
    ));
    // Admission is serialized on this connection. Collection must keep running
    // while an admission call waits for a lock held or reserved by its report.
    // JoinSet also cancels collection when this connection is closed.
    let mut reports = tokio::task::JoinSet::new();
    let mut report_inflight = false;
    let mut report_pending = false;
    let mut publishing: Option<ReportFrames> = None;
    report_trigger.try_send(())?;
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    let mut changes = service.changes();
    let mut next_report_id = 1u64;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Some(report) = &publishing { report.check_timeout()?; }
                if service.retiring() && capacity.available_permits() == 128
                    && admission_capacity.available_permits() == 128 && rx.is_empty()
                    && publishing.is_none() {
                    writer.send(Message::Close(None)).await?;
                    return Ok(());
                }
                // Inventory collection and admission may wait on slow disk/NFS.
                // Transport liveness must not wait for either, or fabricate a
                // fresh load/index report while they are still in progress.
                tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    writer.send(Message::Ping(Vec::new())),
                ).await??;
                request_report(&report_trigger);
            }
            Some(finished) = admissions.join_next() => {
                finished.context("node admission worker failed")?;
                bail!("node admission worker stopped");
            }
            changed = changes.changed() => {
                changed.context("node revision channel closed")?;
                request_report(&report_trigger);
            }
            Some(()) = report_requests.recv() => {
                if incremental && brain.is_empty() && brain_frames.is_empty() {
                    let service = service.clone();
                    brain.spawn(async move {
                        let started = std::time::Instant::now();
                        let result = service.brain_frames().await;
                        if started.elapsed().as_millis() >= 250 {
                            tracing::info!(node_id = %service.registration().id,
                                elapsed_ms = started.elapsed().as_millis(),
                                brain_frames = result.as_ref().map_or(0, Vec::len),
                                succeeded = result.is_ok(), "node brain report collection timing");
                        }
                        result
                    });
                }
                if report_inflight {
                    report_pending = true;
                } else {
                    report_inflight = true;
                    reports.spawn(prepare_owned_report(service.clone(), incremental, baseline.source_cursor()));
                }
            }
            Some(prepared) = reports.join_next(), if report_inflight => {
                match prepared.context("node inventory worker failed")? {
                    Ok((mut report, mut source)) => {
                        let changes = if let Some((revision,full,removed))=source.as_mut() {
                            baseline.prepare_source(&report,*revision,*full,std::mem::take(removed))?
                        } else if incremental { baseline.prepare(&mut report)? } else { None };
                        if incremental && changes.is_none() {
                            send(&mut writer, &NodeFrame::Snapshot { snapshot: report.snapshot }).await?;
                            report_inflight = false;
                        } else if !incremental && source.is_none() && published.covers(&report) {
                            // Legacy reporters re-collect the whole inventory
                            // every heartbeat; an identical collection means
                            // the server already holds this state, so a load
                            // snapshot is the entire update. Brain frames ride
                            // along outside index reports, as in delta mode.
                            brain_frames.extend(report.brain);
                            send(&mut writer, &NodeFrame::Snapshot { snapshot: report.snapshot }).await?;
                            report_inflight = false;
                        } else {
                            if !incremental && source.is_none() {
                                published.capture(&mut report);
                            }
                            publishing = Some(begin_report(&mut writer, report, next_report_id, flow_controlled, changes).await?);
                        }
                    }
                    Err(error) => {
                        report_inflight = false;
                        tracing::warn!(%error, "node inventory unavailable; control channel retained");
                        // Preserve known load and indexes, but never advertise
                        // readiness or an empty complete report after a failed
                        // collection. The next heartbeat/change retries it.
                        let mut snapshot = service.snapshot();
                        snapshot.ready = false;
                        snapshot.resource_error = Some(error.to_string());
                        send(&mut writer, &NodeFrame::Snapshot { snapshot }).await?;
                    }
                }
                if !report_inflight && report_pending {
                    report_pending = false;
                    request_report(&report_trigger);
                }
            }
            _ = std::future::ready(()), if publishing.as_ref().is_some_and(ReportFrames::ready) => {
                let report = publishing.as_mut().expect("active report");
                if let Some(frame) = report.next() {
                    let index_fragment = matches!(frame, NodeFrame::IndexReport { .. });
                    send(&mut writer, &frame).await?;
                    // Full reports can interleave Brain frames. Only index
                    // fragments consume the Server's acknowledgement sequence.
                    if index_fragment { report.sent()?; }
                    // Ready socket writes are not guaranteed to yield. Let RPC
                    // handlers enqueue their replies before the next batch.
                    tokio::task::yield_now().await;
                } else {
                    report.log_sent();
                    if incremental { baseline.commit(); }
                    publishing = None;
                    report_inflight = false;
                    next_report_id = next_report_id.checked_add(1).context("index report id overflow")?;
                    if report_pending {
                        report_pending = false;
                        request_report(&report_trigger);
                    }
                }
            }
            Some(result) = brain.join_next(), if !brain.is_empty() => {
                match result.context("brain report worker failed")? {
                    Ok(frames) => brain_frames.extend(frames),
                    Err(error) => tracing::warn!(%error, "brain report remains pending for replay"),
                }
            }
            _ = std::future::ready(()), if !brain_frames.is_empty() => {
                send(&mut writer, &brain_frames.pop_front().expect("pending brain frame")).await?;
                tokio::task::yield_now().await;
            }
            Some(frame) = rx.recv() => send(&mut writer, &frame).await?,
            frame = reader.next() => {
                let Some(frame) = frame else { bail!("server closed channel"); };
                match frame? {
                    Message::Text(text) if text.len() <= MAX_COMMAND_BYTES => match serde_json::from_str::<ServerFrame>(&text)? {
                        ServerFrame::Call { request_id, operation } => {
                            if let NodeOperation::Maintenance { command } = &operation {
                                if command.action == INDEX_REPORT_ACK_ACTION && flow_controlled {
                                    let report_id = command.input["report_id"].as_u64().context("report acknowledgement id missing")?;
                                    let sequence = command.input["sequence"].as_u64().context("report acknowledgement sequence missing")?;
                                    anyhow::ensure!(request_id == format!("report-ack-{report_id}-{sequence}"), "invalid transport acknowledgement identity");
                                    if let Some(report) = publishing.as_mut() { report.acknowledge(report_id, sequence)?; }
                                    continue;
                                }
                            }
                            if matches!(&operation, NodeOperation::Admission { .. }) {
                                let permit = match admission_capacity.clone().try_acquire_owned() {
                                    Ok(permit) => permit,
                                    Err(_) => {
                                        reply_busy(&tx, request_id, "node admission capacity exhausted");
                                        continue;
                                    }
                                };
                                if let Err(error) = admission_tx.try_send((request_id, operation, permit)) {
                                    let (request_id, _, _) = error.into_inner();
                                    reply_busy(&tx, request_id, "node admission queue unavailable");
                                }
                                continue;
                            }
                            let tx = tx.clone(); let service = service.clone();
                            let report_trigger = report_trigger.clone();
                            let permit = match capacity.clone().try_acquire_owned() {
                                Ok(permit) => permit,
                                Err(_) => {
                                    reply_busy(&tx, request_id, "node control channel busy");
                                    continue;
                                }
                            };
                            tokio::spawn(async move {
                                let _permit = permit;
                                execute_call(service, operation, request_id, tx, report_trigger)
                                    .await;
                            });
                        }
                    },
                    Message::Ping(data) => {
                        let timeout = frame_write_timeout(data.len());
                        tokio::time::timeout(timeout, writer.send(Message::Pong(data)))
                            .await??;
                    }
                    Message::Pong(_) => {},
                    Message::Close(frame) => return close_outcome(frame.map(|frame| frame.code)),
                    _ => bail!("invalid server frame"),
                }
            }
        }
    }
}

fn close_outcome(code: Option<CloseCode>) -> Result<()> {
    match code {
        None | Some(CloseCode::Normal | CloseCode::Away) => Ok(()),
        Some(code) => bail!("server closed node channel with code {}", u16::from(code)),
    }
}

async fn execute_admissions(
    service: Arc<dyn NodeService>,
    mut requests: mpsc::Receiver<(String, NodeOperation, tokio::sync::OwnedSemaphorePermit)>,
    tx: mpsc::Sender<NodeFrame>,
    report_trigger: mpsc::Sender<()>,
) {
    // One connection-owned worker preserves FIFO admission transitions.
    // Its JoinSet aborts pending calls on disconnect, before a new connection
    // can apply its initial admission state.
    while let Some((request_id, operation, _permit)) = requests.recv().await {
        execute_call(
            service.clone(),
            operation,
            request_id,
            tx.clone(),
            report_trigger.clone(),
        )
        .await;
    }
}

async fn execute_call(
    service: Arc<dyn NodeService>,
    operation: NodeOperation,
    request_id: String,
    tx: mpsc::Sender<NodeFrame>,
    report_trigger: mpsc::Sender<()>,
) {
    let refresh = operation.refreshes_inventory();
    let reply = invoke(service.as_ref(), operation).await;
    if refresh {
        // Publish load before mutation replies release reservations. Reads
        // must not amplify polling into repeated whole-inventory reports.
        let _ = tx
            .send(NodeFrame::Snapshot {
                snapshot: service.snapshot(),
            })
            .await;
        request_report(&report_trigger);
    }
    let _ = tx.send(NodeFrame::Reply { request_id, reply }).await;
}

async fn invoke(service: &dyn NodeService, operation: NodeOperation) -> RpcReply {
    std::panic::AssertUnwindSafe(service.handle(operation))
        .catch_unwind()
        .await
        .unwrap_or_else(|_| RpcReply::error(500, "node operation panicked"))
}

fn request_report(trigger: &mpsc::Sender<()>) {
    let _ = trigger.try_send(());
}

type PreparedReport = super::NodeReport;

async fn prepare_report(service: &dyn NodeService) -> Result<PreparedReport> {
    service.report().await
}

async fn prepare_owned_report(
    service: Arc<dyn NodeService>,
    incremental: bool,
    after: Option<u64>,
) -> Result<(PreparedReport, Option<(u64, bool, Vec<String>)>)> {
    let started = std::time::Instant::now();
    if incremental {
        if let Some(source) = service.index_changes(after).await? {
            return Ok((
                source.report,
                Some((source.revision, source.full, source.removed_ids)),
            ));
        }
    }
    let result = if incremental {
        service.index_report().await
    } else {
        prepare_report(service.as_ref()).await
    };
    if started.elapsed().as_millis() >= 250 {
        tracing::info!(node_id = %service.registration().id, elapsed_ms = started.elapsed().as_millis(),
            succeeded = result.is_ok(), "node inventory collection timing");
    }
    result.map(|report| (report, None))
}

/// Answer a busy/backpressured request with 503 without tearing down the
/// node WebSocket when the outgoing frame queue is momentarily full.
fn reply_busy(tx: &mpsc::Sender<NodeFrame>, request_id: String, message: &'static str) {
    let frame = NodeFrame::Reply {
        request_id: request_id.clone(),
        reply: RpcReply::error(503, message),
    };
    match tx.try_send(frame) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(frame)) => {
            tracing::warn!(%request_id, message, "node reply queue full; deferring 503 reply");
            let tx = tx.clone();
            tokio::spawn(async move {
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(5), tx.send(frame)).await;
            });
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {}
    }
}

async fn send<S>(writer: &mut S, frame: &NodeFrame) -> Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let mut text = serde_json::to_string(frame)?;
    if text.len() > MAX_REPLY_BYTES {
        if let NodeFrame::Reply { request_id, .. } = frame {
            tracing::warn!(
                %request_id,
                bytes = text.len(),
                limit = MAX_REPLY_BYTES,
                "node reply exceeded control frame limit; returning 413 without closing channel"
            );
            text = serde_json::to_string(&NodeFrame::Reply {
                request_id: request_id.clone(),
                reply: RpcReply::error(413, "node reply exceeds control frame limit"),
            })?;
        } else {
            bail!("node frame exceeds size limit");
        }
    }
    let timeout = frame_write_timeout(text.len());
    tokio::time::timeout(timeout, writer.send(Message::Text(text))).await??;
    Ok(())
}

#[cfg(test)]
mod tests;

/// Leading-edge + 16ms coalesced event-notice forwarder.
/// First notice for an idle window flushes immediately (<1ms latency); bursts
/// within 16ms coalesce to the highest `latest_seq` per `execution_id`.
async fn forward_event_notices(
    mut rx: tokio::sync::broadcast::Receiver<(String, i64)>,
    tx: mpsc::Sender<NodeFrame>,
) {
    use std::collections::HashMap;
    use tokio::time::{Duration, Instant};

    const COALESCE: Duration = Duration::from_millis(16);
    let mut pending: HashMap<String, i64> = HashMap::new();
    let mut last_flush = Instant::now() - COALESCE;

    loop {
        if pending.is_empty() {
            match rx.recv().await {
                Ok((execution_id, latest_seq)) => {
                    if last_flush.elapsed() >= COALESCE {
                        if tx
                            .try_send(NodeFrame::ExecutionEventNotice {
                                execution_id,
                                latest_seq,
                            })
                            .is_err()
                            && tx.is_closed()
                        {
                            return;
                        }
                        last_flush = Instant::now();
                    } else {
                        pending.insert(execution_id, latest_seq);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        } else {
            let wait = COALESCE.saturating_sub(last_flush.elapsed());
            tokio::select! {
                res = rx.recv() => match res {
                    Ok((exec_id, seq)) => {
                        pending
                            .entry(exec_id)
                            .and_modify(|cur| *cur = (*cur).max(seq))
                            .or_insert(seq);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
                _ = tokio::time::sleep(wait) => {
                    for (execution_id, latest_seq) in pending.drain() {
                        if tx
                            .try_send(NodeFrame::ExecutionEventNotice {
                                execution_id,
                                latest_seq,
                            })
                            .is_err()
                            && tx.is_closed()
                        {
                            return;
                        }
                    }
                    if pending.capacity() > 64 {
                        pending.shrink_to(16);
                    }
                    last_flush = Instant::now();
                }
            }
        }
    }
}
