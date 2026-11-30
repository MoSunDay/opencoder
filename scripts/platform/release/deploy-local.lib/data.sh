# Function library for deploy-local.sh (sourced by it; never executed
# directly). The globals it reads, the globals it assigns for the entry's
# cleanup, and the helpers it calls (die/log/usage_error/retry) all live in
# the entry script, which is the only place shellcheck needs to check them.
# shellcheck shell=bash disable=SC2154,SC2034
# Data directory planning, snapshot (deploy) and restore (rollback).

# A mount point cannot be renamed or copied aside as a directory (mv fails with
# EBUSY once the units are stopped, and cp -a would only copy its contents), so a
# data dir on one is refused in the plan phase. mountpoint(1) (util-linux) must be
# available: a data dir that cannot be verified is not accepted either.
refuse_mount_point() { # absolute path
  command -v "$MOUNTPOINT" >/dev/null 2>&1 || die 3 "$MOUNTPOINT (util-linux) is required to verify that a data dir is not a mount point"
  if "$MOUNTPOINT" -q "$1"; then die 3 "data dir is a mount point; it cannot be moved or snapshotted as a directory: $1"; fi
}

# (4) Validate every --data-dir up front: a plain directory with a writable parent
# whose PATH.pre-deploy-STAMP sibling does not exist yet. Fills data_paths and
# data_snaps; both stay empty without --data-dir or with --no-restart.
plan_data_dirs() {
  local path snap parent i
  data_paths=(); data_snaps=()
  [[ ${#data_dirs[@]} -gt 0 ]] || return 0
  if [[ "$NO_RESTART" == 1 ]]; then
    log "data snapshots skipped (--no-restart: units keep running, a copy would be inconsistent)"
    return 0
  fi
  for path in "${data_dirs[@]}"; do
    [[ -d "$path" ]] || die 3 "data dir is not a directory: $path"
    [[ ! -L "$path" ]] || die 3 "data dir is a symlink; pass the real directory: $path"
    path="$(cd "$path" && pwd)"
    refuse_mount_point "$path"
    snap="$path.pre-deploy-$STAMP"; parent="$(dirname "$path")"
    [[ -w "$parent" ]] || die 3 "cannot create data snapshot, parent directory is not writable: $parent"
    [[ ! -e "$snap" && ! -L "$snap" ]] || die 3 "data snapshot for stamp $STAMP already exists: $snap"
    for i in "${!data_paths[@]}"; do [[ "${data_paths[$i]}" != "$path" ]] || usage_error "--data-dir given twice: $path"; done
    data_paths+=("$path"); data_snaps+=("$snap")
  done
}

# (5) Units are stopped: copy every data dir next to itself. A partial copy is left
# in place when cp fails; it is not in any record, so rollback never uses it.
snapshot_data_dirs() {
  local i path snap
  for i in "${!data_paths[@]}"; do
    path="${data_paths[$i]}"; snap="${data_snaps[$i]}"
    if [[ "$DRY_RUN" == 1 ]]; then log "[dry-run] would snapshot $path -> $snap"; continue; fi
    [[ ! -e "$snap" && ! -L "$snap" ]] || { echo "$PROGNAME: data snapshot path exists: $snap" >&2; return 1; }
    log "snapshotting $path -> $snap"
    cp -a "$path" "$snap" || { echo "$PROGNAME: data snapshot failed: $path" >&2; return 1; }
  done
  return 0
}

# (4) rollback: explicit --data-dir wins over the record. Either way every snapshot
# must exist and no rollback-aside path may exist yet, all before a unit is stopped.
plan_rollback_data() {
  local path snap aside i
  if [[ ${#data_dirs[@]} -gt 0 ]]; then
    data_paths=(); data_snaps=()
    for path in "${data_dirs[@]}"; do
      [[ -d "$path" && ! -L "$path" ]] || usage_error "--data-dir is not a directory: $path"
      path="$(cd "$path" && pwd)"; snap="$path.pre-deploy-$STAMP"
      [[ -d "$snap" && ! -L "$snap" ]] || usage_error "no data snapshot for --data-dir $path (expected $snap)"
      data_paths+=("$path"); data_snaps+=("$snap")
    done
  fi
  for i in "${!data_paths[@]}"; do
    path="${data_paths[$i]}"; snap="${data_snaps[$i]}"; aside="$path.rollback-aside-$STAMP"
    [[ -d "$path" ]] || die 1 "data dir from the deploy record is missing: $path"
    [[ -d "$snap" && ! -L "$snap" ]] || die 1 "data snapshot from the deploy record is missing: $snap"
    [[ ! -e "$aside" && ! -L "$aside" ]] || die 3 "rollback-aside path already exists: $aside"
    refuse_mount_point "$path"
  done
}

# (8) Keep the current (possibly migrated) data dir for inspection, then put the
# pre-deploy copy back under the original path. Both stay inside the parent directory.
restore_data_dirs() {
  local i path snap aside
  for i in "${!data_paths[@]}"; do
    path="${data_paths[$i]}"; snap="${data_snaps[$i]}"; aside="$path.rollback-aside-$STAMP"
    if [[ "$DRY_RUN" == 1 ]]; then
      log "[dry-run] would move $path -> $aside and copy $snap -> $path"; continue
    fi
    log "moving $path -> $aside"
    mv "$path" "$aside" || { echo "$PROGNAME: cannot move data dir aside: $path" >&2; return 1; }
    log "restoring data snapshot $snap -> $path"
    cp -a "$snap" "$path" || { echo "$PROGNAME: cannot restore data snapshot: $snap" >&2; return 1; }
  done
  return 0
}
