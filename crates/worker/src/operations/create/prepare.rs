use super::*;

pub(super) async fn prepare_create(
    worker: &Worker,
    assignment: &Assignment,
    lease: preparation::Lease,
) -> Result<(Result<Config>, preparation::Lease)> {
    // Capture caller-scoped configuration before slow resource I/O crosses threads.
    let mut timing =
        crate::operations::admission::timing::Timing::new(&assignment.index.id, "preflight");
    let config = worker.configuration_for(assignment.request.kind)?;
    timing.mark("configuration");
    let source = opencoder_core::agent::agents_dir();
    let worker = worker.clone();
    let assignment = assignment.clone();
    preparation::run(lease, move || {
        timing.mark("blocking_worker_wait");
        prepare_with_config(&worker, &assignment, false, config, source)
    })
    .await
}

pub(super) fn materialize_operator_environment(
    worker: &Worker,
    assignment: &Assignment,
    config: &Config,
) -> Result<Option<super::super::operator_env::OperatorEnvironment>> {
    let spec = assignment
        .operator_spec()
        .map_err(|error| anyhow::anyhow!("invalid frozen operator_spec: {error}"))?;
    let node_workdir = crate::brain::workdir::node_workdir(worker);
    let requested_cwd = assignment
        .request
        .input
        .get("workdir")
        .or_else(|| assignment.request.input.get("cwd"))
        .and_then(|v| v.as_str());
    super::super::operator_env::materialize_for_spec_with_cwd(
        &worker.inner.layout,
        assignment.request.kind,
        &assignment.index.id,
        config,
        spec.as_ref(),
        &node_workdir,
        requested_cwd,
    )
}
