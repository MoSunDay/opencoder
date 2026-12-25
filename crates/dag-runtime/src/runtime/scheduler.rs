//! Shared scheduler using the run concurrency limit; round-robin logical nodes.
use super::{
    dynamic::{self, Group},
    StepDone,
};
use crate::{
    dag_events::{step_started_event, RunEventSink},
    exec::{ExecDeps, StepCtx, StepResult},
    step_io::{mark_unfinished, record_step},
};
use anyhow::Result;
use opencoder_core::message::now_ms;
use opencoder_dag::{DagClaimedRun, StepKind, StepOutcome, StepOutputs, StepStates};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, sync::Arc};
use tokio::{sync::watch, task::JoinSet};
use tokio_util::sync::CancellationToken;

type Key = (String, Option<usize>);

const CONTROL_POLL_BASE: std::time::Duration = std::time::Duration::from_millis(250);
const CONTROL_POLL_MAX: std::time::Duration = std::time::Duration::from_millis(2000);

fn next_control_backoff(current: std::time::Duration) -> std::time::Duration {
    current.saturating_mul(2).min(CONTROL_POLL_MAX)
}

pub(super) async fn schedule(
    exec: Arc<ExecDeps>,
    root: &Path,
    run: &DagClaimedRun,
    sink: &RunEventSink,
    mut cancel_rx: watch::Receiver<bool>,
    resume: bool,
    input: Value,
) -> Result<(StepStates, BTreeMap<String, String>, bool)> {
    let mut states = StepStates::new();
    let mut outputs = StepOutputs::new();
    let mut errors = BTreeMap::new();
    if resume {
        crate::checkpoint::restore(root, run, &mut states, &mut outputs)?;
    }
    for step in &run.spec.steps {
        if !states.contains_key(&step.name) {
            opencoder_core::agent::scope::with_root_sync(
                exec.config.agent.agents_dir.clone(),
                || crate::exec::how_copy::freeze(root, &run.run_id, step),
            )?;
        }
    }
    let cancel = CancellationToken::new();
    let finalizers = CancellationToken::new();
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut active: BTreeMap<Key, CancellationToken> = BTreeMap::new();
    let mut managed = super::managed::Managed::open(root, run, resume)?;
    let control_wakeup = crate::control::subscribe_wakeup(root, &run.run_id);
    let mut control_backoff = CONTROL_POLL_BASE;
    let mut tasks: JoinSet<StepDone> = JoinSet::new();
    let mut cursor = 0usize;
    let result: Result<()> = async { loop {
        if *cancel_rx.borrow_and_update() {
            cancel.cancel();
        }
        let polled = managed.poll(&active, cancel.is_cancelled())?;
        if !polled.is_empty() {
            control_backoff = CONTROL_POLL_BASE;
        }
        for completion in polled {
            tasks.spawn(async move { completion });
        }
        if cancel.is_cancelled() {
            managed.cancel_pending(&active, run)?;
            for (name, group) in &mut groups {
                if !managed.is_cancelled(name) && run.spec.steps.iter().any(|s| s.name == *name && s.trigger_rule == opencoder_dag::TriggerRule::AllDone) {
                    continue;
                }
                group.token.cancel();
                group.cancel_pending(root, run, name).await?;
                group.progress(root, &run.run_id, name, sink)?;
            }
            for step in &run.spec.steps {
                if (step.trigger_rule == opencoder_dag::TriggerRule::AllDone && !managed.is_cancelled(&step.name))
                    || states.contains_key(&step.name) || groups.contains_key(&step.name)
                    || active.keys().any(|(name, _)| name == &step.name) {
                    continue;
                }
                let mut result = failed("run cancelled".into());
                result.outcome = StepOutcome::Cancelled;
                record_step(StepDone {name:step.name.clone(),instance:None,started_at_ms:now_ms(),result},
                            &mut states,&mut outputs,&mut errors,root,run,sink).await;
            }
        }
        // One pass across nodes per slot. Advancing the cursor prevents a large
        // expansion from monopolizing slots while another branch is ready.
        {
            let mut misses = 0;
            while tasks.len() < run.spec.max_concurrency && misses < run.spec.steps.len() {
                let step = &run.spec.steps[cursor];
                cursor = (cursor + 1) % run.spec.steps.len();
                misses += 1;
                if states.contains_key(&step.name)
                    || (matches!(step.kind, StepKind::Dynamic { .. }) && !managed.group_ready(&step.name))
                    || (!matches!(step.kind, StepKind::Dynamic { .. }) && !managed.ready(&step.name, None))
                    || (cancel.is_cancelled() && step.trigger_rule != opencoder_dag::TriggerRule::AllDone)
                    || !opencoder_dag::ready_steps(&run.spec, &states).contains(&step.name)
                {
                    continue;
                }
                let step_token = if step.trigger_rule == opencoder_dag::TriggerRule::AllDone {
                    finalizers.child_token()
                } else { cancel.child_token() };
                let (instance, instance_input, kind, token) = match &step.kind {
                    StepKind::Dynamic { template, .. } => {
                        if !groups.contains_key(&step.name) {
                            match dynamic::open(
                                root,
                                run,
                                step,
                                &input,
                                &outputs,
                                step_token,
                                resume,
                            ) {
                                Ok(group) => {
                                    if step.recovery_policy == opencoder_dag::RecoveryPolicy::Operator {
                                        managed.instances(&step.name, group.items.len())?;
                                    }
                                    dynamic::start(
                                        root,
                                        &run.run_id,
                                        &step.name,
                                        None,
                                        group.started,
                                        step.recovery_policy == opencoder_dag::RecoveryPolicy::Operator,
                                    )?;
                                    sink.emit(step_started_event(&step.name));
                                    group.progress(root, &run.run_id, &step.name, sink)?;
                                    groups.insert(step.name.clone(), group);
                                }
                                Err(e) => {
                                    record_step(
                                        StepDone {
                                            name: step.name.clone(),
                                            instance: None,
                                            started_at_ms: now_ms(),
                                            result: failed(format!("dynamic expansion: {e:#}")),
                                        },
                                        &mut states,
                                        &mut outputs,
                                        &mut errors,
                                        root,
                                        run,
                                        sink,
                                    )
                                    .await;
                                    misses = 0;
                                    continue;
                                }
                            }
                        }
                        let group = groups.get_mut(&step.name).unwrap();
                        if let Some(result) = group.result() {
                            managed.group_finished(&step.name,result.outcome)?;
                            record_step(
                                StepDone {
                                    name: step.name.clone(),
                                    instance: None,
                                    started_at_ms: group.started,
                                    result,
                                },
                                &mut states,
                                &mut outputs,
                                &mut errors,
                                root,
                                run,
                                sink,
                            )
                            .await;
                            misses = 0;
                            continue;
                        }
                        let Some(i) = group.next(|i| managed.ready(&step.name, Some(i))) else {
                            continue;
                        };
                        group.running.insert(i);
                        (
                            Some(i),
                            Some(group.items[i].clone()),
                            template.as_ref().clone(),
                            group.token.child_token(),
                        )
                    }
                    kind => {
                        if active.contains_key(&(step.name.clone(), None)) {
                            continue;
                        }
                        (None, None, kind.clone(), step_token)
                    }
                };
                misses = 0;
                let at = now_ms();
                managed.begin(&step.name, instance)?;
                dynamic::start(root, &run.run_id, &step.name, instance, at,
                    step.recovery_policy == opencoder_dag::RecoveryPolicy::Operator)?;
                let mut event = step_started_event(&step.name);
                if let Some(i) = instance {
                    event.kind = "instance_started".into();
                    event.payload = json!({"index":i});
                }
                sink.emit(event);
                if let Some(group) = groups.get(&step.name) {
                    group.progress(root, &run.run_id, &step.name, sink)?;
                }
                let mut executable = step.clone();
                executable.kind = kind;
                let ctx = StepCtx {
                    run_id: run.run_id.clone(),
                    inputs: input.clone(),
                    instance,
                    instance_input,
                    spec: run.spec.clone(),
                    step: executable,
                    states: states.clone(),
                    outputs: outputs.clone(),
                    workflow_root: root.into(),
                    log: Some(sink.step_log(&step.name).with_instance(instance)),
                    knowledge_root: exec.config.dag.knowledge_root.clone(),
                };
                active.insert((step.name.clone(), instance), token.clone());
                let exec = exec.clone();
                tasks.spawn(async move {
                    let result = futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(
                        super::execute_step(&ctx, &exec, token),
                    ))
                    .await
                    .unwrap_or_else(|_| failed("step executor panicked".into()));
                    StepDone {
                        name: ctx.step.name,
                        instance,
                        started_at_ms: at,
                        result,
                    }
                });
            }
        }
        // Fold fully drained groups, including failure-triggered sibling cancellation.
        for (name, group) in &groups {
            if states.contains_key(name) {
                continue;
            }
            if let Some(result) = group.result() {
                managed.group_finished(name,result.outcome)?;
                record_step(
                    StepDone {
                        name: name.clone(),
                        instance: None,
                        started_at_ms: group.started,
                        result,
                    },
                    &mut states,
                    &mut outputs,
                    &mut errors,
                    root,
                    run,
                    sink,
                )
                .await;
            }
        }
        // Make failed dependency chains terminal one layer at a time so all_done
        // finalizers can run even when an earlier preparation step failed.
        if !cancel.is_cancelled() {
            for name in opencoder_dag::topo_order(&run.spec).map_err(anyhow::Error::msg)? {
                let step = run.spec.steps.iter().find(|s| s.name == name).unwrap();
                if states.contains_key(&step.name)
                    || active.keys().any(|(name, _)| name == &step.name)
                    || step.trigger_rule != opencoder_dag::TriggerRule::AllSuccess
                    || !step.depends_on.iter().all(|d| states.contains_key(d))
                    || !step.depends_on.iter().any(|d| states.get(d) != Some(&StepOutcome::Done))
                {
                    continue;
                }
                record_step(StepDone {
                    name: step.name.clone(), instance: None, started_at_ms: now_ms(),
                    result: failed("blocked: upstream step did not succeed".into()),
                }, &mut states, &mut outputs, &mut errors, root, run, sink).await;
            }
        }
        if tasks.is_empty() {
            if managed.waiting() {
                tokio::select! {
                    biased;
                    _ = super::await_flag(&mut cancel_rx), if !cancel.is_cancelled() => { cancel.cancel(); }
                    _ = control_wakeup.notified() => { control_backoff = CONTROL_POLL_BASE; }
                    _ = tokio::time::sleep(control_backoff) => {
                        control_backoff = next_control_backoff(control_backoff);
                    }
                }
                continue;
            }
            if !opencoder_dag::ready_steps(&run.spec, &states).is_empty()
            {
                continue;
            }
            mark_unfinished(
                &run.spec,
                &mut states,
                &mut errors,
                root,
                run,
                sink,
                if cancel.is_cancelled() {
                    "run cancelled"
                } else {
                    "blocked: upstream step did not succeed"
                },
                if cancel.is_cancelled() {
                    StepOutcome::Cancelled
                } else {
                    StepOutcome::Error
                },
            )
            .await;
            break;
        }
        tokio::select! {
            biased;
            _ = super::await_flag(&mut cancel_rx), if !cancel.is_cancelled() => { cancel.cancel(); }
            _ = control_wakeup.notified(), if managed.enabled() => { control_backoff = CONTROL_POLL_BASE; }
            _ = tokio::time::sleep(control_backoff), if managed.enabled() => {
                control_backoff = next_control_backoff(control_backoff);
            }
            done = tasks.join_next() => {
                control_backoff = CONTROL_POLL_BASE;
                let Some(done) = done else { continue; };
                let mut done = done?;
                active.remove(&(done.name.clone(), done.instance));
                let stopped = cancel.is_cancelled() || done.instance.is_some_and(|_| groups.get(&done.name).is_some_and(|g| g.token.is_cancelled()));
                if managed.completed(&mut done, stopped).await? {
                    if let Some(i) = done.instance { groups.get_mut(&done.name).unwrap().running.remove(&i); }
                    sink.emit(opencoder_dag::DagEventIn {kind:"step_waiting".into(),step:Some(done.name.clone()),
                        payload:json!({"instance":done.instance,"reason":done.result.error}),at_ms:now_ms()});
                    continue;
                }
                if let Some(i) = done.instance {
                    if let Err(e) = crate::step_io::write_execution_artifacts(root, &run.run_id, &done.name, Some(i), done.started_at_ms, &done.result).await {
                        done.result = failed(format!("instance artifact persistence: {e:#}"));
                    }
                    let group = groups.get_mut(&done.name).unwrap();
                    group.running.remove(&i);
                    group.outcomes[i] = Some(done.result.outcome);
                    group.outputs[i] = done.result.output_json.clone().unwrap_or(Value::Null);
                    sink.emit(opencoder_dag::DagEventIn { kind:"instance_done".into(), step:Some(done.name.clone()),
                        payload:json!({"index":i,"ok":done.result.outcome.is_success(),"outcome":done.result.outcome,"error":done.result.error}), at_ms:now_ms() });
                    if !done.result.outcome.is_success() && !cancel.is_cancelled() {
                        group.error.get_or_insert_with(|| format!("instance {i}: {}", done.result.error.as_deref().unwrap_or("execution cancelled")));
                        // Any non-user failure is a group error, even when an executor
                        // reports cancellation; siblings remain individually cancelled.
                        if done.result.outcome != StepOutcome::Cancelled || !group.outcomes.contains(&Some(StepOutcome::Error)) {
                            group.outcomes[i] = Some(StepOutcome::Error);
                        }
                        if !group.collect_all {
                            group.token.cancel();
                            group.cancel_pending(root, run, &done.name).await?;
                        }
                    }
                    group.progress(root, &run.run_id, &done.name, sink)?;
                } else {
                    record_step(done, &mut states, &mut outputs, &mut errors, root, run, sink).await;
                }
            }
        }
    }
    Ok(()) }.await;
    if let Err(error) = result {
        // Persistence failures must still cancel and reap live executors. Dropping
        // JoinSet here would abort their futures before subprocess cleanup.
        cancel.cancel();
        finalizers.cancel();
        let mut error = error;
        while let Some(done) = tasks.join_next().await {
            match done {
                Ok(done) => {
                    if let Err(e) = crate::step_io::write_execution_artifacts(
                        root,
                        &run.run_id,
                        &done.name,
                        done.instance,
                        done.started_at_ms,
                        &done.result,
                    )
                    .await
                    {
                        error = error.context(format!("persist cancelled execution: {e:#}"));
                    }
                }
                Err(e) => error = error.context(format!("reap cancelled execution: {e}")),
            }
        }
        return Err(error);
    }
    managed.finish(&states)?;
    Ok((states, errors, cancel.is_cancelled()))
}

fn failed(error: String) -> StepResult {
    StepResult {
        outcome: StepOutcome::Error,
        error: Some(error),
        output_text: String::new(),
        output_json: None,
        session_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_control_backoff_caps_idle_polling_interval() {
        let mut d = CONTROL_POLL_BASE;
        assert_eq!(d.as_millis(), 250);
        d = next_control_backoff(d);
        assert_eq!(d.as_millis(), 500);
        d = next_control_backoff(d);
        assert_eq!(d.as_millis(), 1000);
        d = next_control_backoff(d);
        assert_eq!(d.as_millis(), 2000);
        d = next_control_backoff(d);
        assert_eq!(d.as_millis(), 2000);
    }

    #[tokio::test]
    async fn control_wakeup_wakes_waiter_immediately_on_submit_signal() {
        let dir = tempfile::tempdir().unwrap();
        let wakeup = crate::control::subscribe_wakeup(dir.path(), "run-wakeup-test");
        let start = std::time::Instant::now();
        let root_path = dir.path().to_path_buf();
        let notifier = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            crate::control::notify_wakeup(&root_path, "run-wakeup-test");
        });
        tokio::select! {
            _ = wakeup.notified() => {}
            _ = tokio::time::sleep(CONTROL_POLL_MAX) => panic!("wakeup did not fire in time"),
        }
        notifier.await.unwrap();
        assert!(
            start.elapsed() < CONTROL_POLL_BASE,
            "expected immediate wakeup < 250ms, got {:?}",
            start.elapsed()
        );
    }
}
