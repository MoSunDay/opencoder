#!/usr/bin/env bash
# Local deploy glue for one platform release bundle on a single host.
#
# Flat install of selected bundle binaries into one directory (the versioned
# symlink layout is not supported) with timestamped backups, restart of named
# systemd units, HTTP health probes and a matching rollback. Every deploy writes
# a record (dest-dir/.opencoder-local-deploy-STAMP.json) for `rollback`/`list`.
# File swaps go through <dest>.new.$$ then rename, like scripts/install.sh.
#
# A release may migrate persistent state the first time it runs, so putting the old
# binary back is not a rollback. --data-dir copies each data directory after the
# units stopped and before the new binary starts; rollback puts that copy back.
#
# Usage:
#   deploy-local.sh deploy   --bundle DIR [--binaries NAME ...] [--dest-dir DIR]
#                            [--unit NAME ...] [--data-dir DIR ...]
#                            [--probe URL --token-file PATH]...
#                            [--stamp STAMP] [--allow-dirty] [--dry-run] [--no-restart]
#   deploy-local.sh rollback --stamp STAMP [--dest-dir DIR] [--unit NAME ...]
#                            [--data-dir DIR ...] [--probe URL --token-file PATH]...
#                            [--dry-run] [--no-restart]
#   deploy-local.sh list     [--dest-dir DIR]
#
# Options:
#   --bundle DIR       Release bundle (bin/<name>, manifest.json, SHA256SUMS).
#   --binaries NAME    Binary to install from bundle/bin; repeatable.
#                      Default: opencoder-server.
#   --dest-dir DIR     Flat destination directory. Default: /usr/local/bin.
#   --unit NAME        systemd unit to restart and wait for; repeatable.
#                      rollback without --unit takes the units from the record.
#   --data-dir DIR     Existing directory of persistent state owned by the units;
#                      repeatable; requires --unit. deploy: stop units, copy DIR to
#                      DIR.pre-deploy-STAMP, start units. rollback: move DIR to
#                      DIR.rollback-aside-STAMP (kept for inspection), copy the
#                      snapshot back. DIR must be a plain directory that can be
#                      renamed (no symlink or mount point). Skipped with --no-restart.
#                      rollback without --data-dir takes the snapshots from the record.
#   --probe URL        http(s) endpoint to probe after the restart; repeatable.
#                      Each probe uses the most recently given --token-file.
#   --token-file PATH  Bearer token file for subsequent probes; never printed.
#   --stamp STAMP      Backup and record suffix ([0-9A-Za-z_-]+).
#                      Default for deploy: date +%Y%m%d%H%M%S; required for rollback.
#   --allow-dirty      Accept binaries reporting git_dirty:true (git_commit must still match).
#   --dry-run          Print every action, perform none (verification still runs).
#   --no-restart       Do not stop, start or restart units; --data-dir copies are
#                      skipped as well (a copy of a running unit's state is inconsistent).
#   -h, --help         Show this help.
#
# Record (JSON, one per deploy): schema, stamp, bundle, dest_dir, commit, timestamp,
#   binaries        {name: backup path or null}
#   units           [unit, ...]
#   data_snapshots  {data dir: pre-deploy copy path}; {} when none was taken
#
# Environment:
#   SYSTEMCTL, CURL            Command overrides (PATH stubbing also works).
#   DEPLOY_LOCAL_RETRY_DELAY   Seconds between retries (default 1).
#
# Exit codes: 0 ok | 1 usage | 2 verification | 3 install or data copy | 4 unit stop/start | 5 probe

set -euo pipefail

PROGNAME="$(basename "$0")"
SELF="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$PROGNAME"
SYSTEMCTL="${SYSTEMCTL:-systemctl}"
CURL="${CURL:-curl}"
RETRY_DELAY="${DEPLOY_LOCAL_RETRY_DELAY:-1}"
RESTART_RETRIES=10
PROBE_RETRIES=20
RECORD_PREFIX=".opencoder-local-deploy-"

COMMAND=""
BUNDLE=""
DEST_DIR="/usr/local/bin"
STAMP=""
ALLOW_DIRTY=0
DRY_RUN=0
NO_RESTART=0
MANIFEST_COMMIT=""
TMP_FILE=""
binaries=()
units=()
data_dirs=() # --data-dir as given; data_paths/data_snaps hold the validated plan
data_paths=()
data_snaps=()
probe_urls=()
probe_tokens=()
plan_names=()
plan_backups=()

usage() { sed -n '/^# Usage:/,/^# Exit codes:/ s/^# \{0,1\}//p' "$0"; }
log() { echo "$PROGNAME: $*"; }
die() { echo "$PROGNAME: $2" >&2; exit "$1"; }
usage_error() { echo "$PROGNAME: $* (run with --help for usage)" >&2; exit 1; }
need_value() { [[ $# -ge 2 ]] || usage_error "$1 requires a value"; }
cleanup() { if [[ -n "$TMP_FILE" ]]; then rm -f "$TMP_FILE"; fi; }
describe_list() { if [[ $# -eq 0 ]]; then echo "none"; else local IFS=,; echo "$*"; fi; }
record_path() { echo "$DEST_DIR/$RECORD_PREFIX$STAMP.json"; }

parse_args() {
  local pending_token=""
  while [[ $# -gt 0 ]]; do
    case "$1" in
      deploy|rollback|list)
        [[ -z "$COMMAND" ]] || usage_error "only one command may be given"; COMMAND="$1"; shift ;;
      --bundle) need_value "$@"; BUNDLE="$2"; shift 2 ;;
      --binaries)
        need_value "$@"
        [[ "$2" =~ ^[A-Za-z0-9][A-Za-z0-9._+-]*$ ]] || usage_error "invalid binary name: $2"
        binaries+=("$2"); shift 2 ;;
      --dest-dir) need_value "$@"; DEST_DIR="$2"; shift 2 ;;
      --unit)
        need_value "$@"
        [[ -n "$2" && "$2" != -* && "$2" != *[[:space:]]* ]] || usage_error "invalid unit name: '$2'"
        units+=("$2"); shift 2 ;;
      --data-dir)
        need_value "$@"
        [[ -n "$2" ]] || usage_error "invalid data dir: '$2'"
        data_dirs+=("$2"); shift 2 ;;
      --probe)
        need_value "$@"
        [[ "$2" =~ ^https?://[^[:space:]]+$ ]] || usage_error "invalid probe URL: $2"
        probe_urls+=("$2"); probe_tokens+=("$pending_token"); shift 2 ;;
      --token-file) # applies to the probe before it (if still unauthenticated) and to later probes
        need_value "$@"; pending_token="$2"
        if [[ ${#probe_urls[@]} -gt 0 && -z "${probe_tokens[-1]}" ]]; then probe_tokens[-1]="$2"; fi
        shift 2 ;;
      --stamp) need_value "$@"; STAMP="$2"; shift 2 ;;
      --allow-dirty) ALLOW_DIRTY=1; shift ;;
      --dry-run) DRY_RUN=1; shift ;;
      --no-restart) NO_RESTART=1; shift ;;
      -h|--help) usage; exit 0 ;;
      *) usage_error "unknown argument: $1" ;;
    esac
  done
  [[ -n "$COMMAND" ]] || { usage >&2; exit 1; }
}

validate_stamp() {
  [[ "$STAMP" =~ ^[0-9A-Za-z_-]+$ ]] || usage_error "invalid --stamp '$STAMP' (allowed: A-Z a-z 0-9 _ -)"
}

# Host-side checks that do not depend on the bundle. Paths are made absolute so
# records and printed commands stay valid from any working directory.
check_environment() {
  [[ "$RETRY_DELAY" =~ ^[0-9]+([.][0-9]+)?$ ]] || usage_error "DEPLOY_LOCAL_RETRY_DELAY must be a non-negative number"
  [[ -d "$DEST_DIR" ]] || die 3 "destination directory does not exist: $DEST_DIR"
  DEST_DIR="$(cd "$DEST_DIR" && pwd)"
  local token_file
  for token_file in "${probe_tokens[@]}"; do
    [[ -z "$token_file" || -r "$token_file" ]] || usage_error "token file is missing or unreadable: $token_file"
  done
}

rollback_command() {
  local i
  printf '%s rollback --stamp %s --dest-dir %s' "$SELF" "$STAMP" "$DEST_DIR"
  for i in "${!units[@]}"; do printf ' --unit %s' "${units[$i]}"; done
  for i in "${!probe_urls[@]}"; do
    printf ' --probe %s' "${probe_urls[$i]}"
    if [[ -n "${probe_tokens[$i]}" ]]; then printf ' --token-file %s' "${probe_tokens[$i]}"; fi
  done
}

fail_with_rollback() { # code message: report the failure plus the exact undo command
  echo "$PROGNAME: $2" >&2
  echo "$PROGNAME: rollback with: $(rollback_command)" >&2
  exit "$1"
}

retry() { # attempts command...: run COMMAND until it succeeds, at most ATTEMPTS times
  local attempt
  for ((attempt = 1; attempt <= $1; attempt++)); do
    if "${@:2}"; then return 0; fi
    if (( attempt < $1 )); then sleep "$RETRY_DELAY"; fi
  done
  return 1
}

in_sums() { awk -v entry="bin/$1" '$1 ~ /^[0-9a-fA-F]+$/ && length($1) == 64 && $2 == entry { found = 1 } END { exit !found }' "$BUNDLE/SHA256SUMS"; }

# (1) manifest + checksums, (2) build info of every selected binary.
verify_bundle() {
  local manifest="$BUNDLE/manifest.json" name src info
  [[ -f "$manifest" ]] || die 2 "manifest not found: $manifest"
  [[ -f "$BUNDLE/SHA256SUMS" ]] || die 2 "SHA256SUMS not found: $BUNDLE/SHA256SUMS"
  (cd "$BUNDLE" && sha256sum -c SHA256SUMS --quiet) || die 2 "bundle checksum verification failed: $BUNDLE"
  MANIFEST_COMMIT="$(python3 -c '
import json, sys
try:
    commit = json.load(open(sys.argv[1], encoding="utf-8"))["commit"]
except (OSError, ValueError, KeyError, TypeError) as error:
    sys.exit(f"cannot read commit from manifest: {error}")
if not isinstance(commit, str) or not commit:
    sys.exit("manifest commit is empty")
print(commit)' "$manifest")" || die 2 "invalid manifest: $manifest"
  log "manifest commit: $MANIFEST_COMMIT"
  for name in "${binaries[@]}"; do
    src="$BUNDLE/bin/$name"
    [[ -f "$src" && ! -L "$src" && -x "$src" ]] || die 2 "bundle binary missing, not a regular file or not executable: $src"
    in_sums "$name" || die 2 "bin/$name is not listed in $BUNDLE/SHA256SUMS"
    info="$("$src" --build-info 2>/dev/null)" || die 2 "cannot read build info: $src --build-info"
    python3 - "$name" "$MANIFEST_COMMIT" "$ALLOW_DIRTY" "$info" <<'PY' || die 2 "build info verification failed for $name"
import json, sys
name, expected, raw = sys.argv[1], sys.argv[2], sys.argv[4]
allow_dirty = sys.argv[3] == "1"
try:
    info = json.loads(raw)
except ValueError as error:
    sys.exit(f"{name}: --build-info did not print JSON: {error}")
if not isinstance(info, dict):
    sys.exit(f"{name}: --build-info did not print a JSON object")
if info.get("git_commit") != expected:
    sys.exit(f"{name}: git_commit {info.get('git_commit')!r} differs from manifest commit {expected!r}")
if not allow_dirty and info.get("git_dirty") is not False:
    sys.exit(f"{name}: build info reports a dirty build (use --allow-dirty to accept it)")
PY
  done
}

# Copy SRC over DEST through DEST.new.$$ (same directory, so mv is a rename).
# MODE, when given, is applied to the new file; otherwise the source mode is kept.
replace_file() { # src dest [mode]
  local tmp="$2.new.$$"
  [[ ! -e "$tmp" && ! -L "$tmp" ]] || { echo "$PROGNAME: temporary path already exists: $tmp" >&2; return 1; }
  TMP_FILE="$tmp"
  cp -a "$1" "$tmp" || return 1
  if [[ -n "${3:-}" ]]; then chmod "$3" "$tmp" || return 1; fi
  sync "$tmp" 2>/dev/null || sync
  mv -f "$tmp" "$2" || return 1
  TMP_FILE=""
}

# (4) Decide backups up front so nothing is touched when any destination is unusable.
plan_install() {
  local name dest backup
  for name in "${binaries[@]}"; do
    dest="$DEST_DIR/$name"
    if [[ -L "$dest" ]]; then
      die 3 "destination is a symlink; the versioned layout is not supported here: $dest"
    fi
    if [[ -e "$dest" && ! -f "$dest" ]]; then
      die 3 "destination exists but is not a regular file: $dest"
    fi
    backup=""
    if [[ -f "$dest" ]]; then backup="$dest.bak.$STAMP"; fi
    [[ -z "$backup" || ! -e "$backup" ]] || die 3 "backup for stamp $STAMP already exists: $backup"
    plan_names+=("$name"); plan_backups+=("$backup")
  done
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

write_record() { # record path; argv groups: name=backup..., "--", units..., "--", path snap...
  local i entries=() pairs=()
  for i in "${!plan_names[@]}"; do entries+=("${plan_names[$i]}=${plan_backups[$i]}"); done
  for i in "${!data_paths[@]}"; do pairs+=("${data_paths[$i]}" "${data_snaps[$i]}"); done
  python3 - "$1" "$STAMP" "$BUNDLE" "$DEST_DIR" "$MANIFEST_COMMIT" "${entries[@]}" -- "${units[@]}" -- "${pairs[@]}" <<'PY'
import datetime, json, os, sys
record, stamp, bundle, dest_dir, commit = sys.argv[1:6]
rest = sys.argv[6:]
split = rest.index("--")
units = rest[split + 1:]
pairs = []
if "--" in units:
    cut = units.index("--")
    units, pairs = units[:cut], units[cut + 1:]
value = {
    "schema": 1, "stamp": stamp, "bundle": bundle, "dest_dir": dest_dir, "commit": commit,
    "binaries": {name: backup or None for name, _, backup in (e.partition("=") for e in rest[:split])},
    "units": units, "data_snapshots": dict(zip(pairs[0::2], pairs[1::2])),
    "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
}
temporary = f"{record}.tmp.{os.getpid()}"
with open(temporary, "w", encoding="utf-8") as stream:
    json.dump(value, stream, indent=2, sort_keys=True)
    stream.write("\n")
os.replace(temporary, record)
PY
}

read_record_units() { # record path -> fills `units`
  local listed
  listed="$(python3 -c '
import json, sys
try:
    units = json.load(open(sys.argv[1], encoding="utf-8")).get("units", [])
except (OSError, ValueError, AttributeError) as error:
    sys.exit(f"cannot read deploy record: {error}")
if not isinstance(units, list) or not all(isinstance(unit, str) for unit in units):
    sys.exit("deploy record has invalid units")
print("\n".join(units))' "$1")" || die 1 "invalid deploy record: $1"
  units=()
  if [[ -n "$listed" ]]; then mapfile -t units <<<"$listed"; fi
}

read_record_snapshots() { # record path -> fills data_paths and data_snaps (path and snapshot per line)
  local listed i
  listed="$(python3 -c '
import json, sys
try:
    snapshots = json.load(open(sys.argv[1], encoding="utf-8")).get("data_snapshots", {})
except (OSError, ValueError, AttributeError) as error:
    sys.exit(f"cannot read deploy record: {error}")
if not isinstance(snapshots, dict) or not all(isinstance(p, str) and isinstance(s, str) for p, s in snapshots.items()):
    sys.exit("deploy record has invalid data_snapshots")
for path, snap in sorted(snapshots.items()):
    print(path)
    print(snap)' "$1")" || die 1 "invalid deploy record: $1"
  data_paths=(); data_snaps=()
  [[ -n "$listed" ]] || return 0
  local lines=()
  mapfile -t lines <<<"$listed"
  for ((i = 0; i + 1 < ${#lines[@]}; i += 2)); do
    data_paths+=("${lines[$i]}"); data_snaps+=("${lines[$i + 1]}")
  done
}

# (6) Apply a systemctl verb (restart, stop or start) to every unit. restart and
# start wait until the unit reports active; stop does not. --no-restart skips all.
unit_action() { # verb
  local verb="$1" doing="" unit
  case "$verb" in restart) doing=restarting ;; stop) doing=stopping ;; start) doing=starting ;; esac
  if [[ "$NO_RESTART" == 1 ]]; then log "unit ${verb}s skipped (--no-restart)"; return 0; fi
  for unit in "${units[@]}"; do
    if [[ "$DRY_RUN" == 1 ]]; then log "[dry-run] would $verb unit: $unit"; continue; fi
    log "$doing unit: $unit"
    "$SYSTEMCTL" "$verb" "$unit" || { echo "$PROGNAME: systemctl $verb failed for unit: $unit" >&2; return 1; }
    if [[ "$verb" != stop ]] && ! retry "$RESTART_RETRIES" "$SYSTEMCTL" is-active --quiet "$unit"; then
      echo "$PROGNAME: unit did not become active after $RESTART_RETRIES checks: $unit" >&2
      return 1
    fi
  done
  return 0
}
restart_units() { unit_action restart; }
stop_units() { unit_action stop; }
start_units() { unit_action start; }

probe_once() { # url token_file
  local args=(-fsS -m 5)
  if [[ -n "$2" ]]; then args+=(-H "Authorization: Bearer $(cat "$2")"); fi
  "$CURL" "${args[@]}" "$1"
}

# (7) curl's own stderr is shown (it never contains request headers).
run_probes() {
  local i url token_file
  for i in "${!probe_urls[@]}"; do
    url="${probe_urls[$i]}"; token_file="${probe_tokens[$i]}"
    if [[ "$DRY_RUN" == 1 ]]; then
      log "[dry-run] would probe $url${token_file:+ (bearer token from $token_file)}"
      continue
    fi
    log "probing $url${token_file:+ (bearer token from $token_file)}"
    if ! retry "$PROBE_RETRIES" probe_once "$url" "$token_file" >/dev/null; then
      echo "$PROGNAME: probe failed after $PROBE_RETRIES attempts: $url" >&2
      return 1
    fi
    log "probe ok: $url"
  done
  return 0
}

cmd_deploy() {
  local i name dest backup
  [[ -n "$BUNDLE" ]] || usage_error "deploy requires --bundle DIR"
  [[ -d "$BUNDLE" ]] || die 2 "bundle directory does not exist: $BUNDLE"
  [[ ${#data_dirs[@]} -eq 0 || ${#units[@]} -gt 0 ]] || usage_error "--data-dir requires at least one --unit (units are stopped around the snapshot)"
  BUNDLE="$(cd "$BUNDLE" && pwd)"
  if [[ ${#binaries[@]} -eq 0 ]]; then binaries=(opencoder-server); fi
  STAMP="${STAMP:-$(date +%Y%m%d%H%M%S)}" # (3)
  validate_stamp
  check_environment
  verify_bundle
  plan_install
  plan_data_dirs
  for i in "${!plan_names[@]}"; do
    name="${plan_names[$i]}"; dest="$DEST_DIR/$name"; backup="${plan_backups[$i]}"
    if [[ "$DRY_RUN" == 1 ]]; then
      if [[ -n "$backup" ]]; then log "[dry-run] would back up $dest -> $backup"; fi
      log "[dry-run] would install $BUNDLE/bin/$name -> $dest"
      continue
    fi
    if [[ -n "$backup" ]]; then
      log "backing up $dest -> $backup"
      cp -a "$dest" "$backup" || fail_with_rollback 3 "backup failed: $dest"
    fi
    log "installing $BUNDLE/bin/$name -> $dest"
    replace_file "$BUNDLE/bin/$name" "$dest" 0755 || fail_with_rollback 3 "install failed: $name"
  done
  if [[ ${#data_paths[@]} -gt 0 ]]; then
    # The rename above left the running process on its old binary; it must be stopped
    # before its state is copied, or the copy would be inconsistent.
    stop_units || fail_with_rollback 4 "unit stop failed"
    snapshot_data_dirs || fail_with_rollback 3 "data snapshot failed"
  fi
  if [[ "$DRY_RUN" == 1 ]]; then log "[dry-run] would write deploy record: $(record_path)"; else
    write_record "$(record_path)" || fail_with_rollback 3 "cannot write deploy record: $(record_path)"
    log "wrote deploy record: $(record_path)"
  fi
  if [[ ${#data_paths[@]} -gt 0 ]]; then
    start_units || fail_with_rollback 4 "unit start failed"
  else
    restart_units || fail_with_rollback 4 "unit restart failed"
  fi
  run_probes || fail_with_rollback 5 "probe failed"
  log "deploy summary (stamp $STAMP):"
  for i in "${!plan_names[@]}"; do
    log "  installed $DEST_DIR/${plan_names[$i]} (backup: ${plan_backups[$i]:-none})"
  done
  log "  units: $(describe_list "${units[@]}") (restarted, or stopped and started around the data snapshots; skipped with --no-restart)"
  log "  data snapshots: $(describe_list "${data_snaps[@]}")"
  log "  probes ok: ${#probe_urls[@]}"
  log "  rollback with: $(rollback_command)"
}

cmd_rollback() {
  local path name dest candidates=() restorable=() restored=()
  [[ -n "$STAMP" ]] || usage_error "rollback requires --stamp STAMP"
  [[ -z "$BUNDLE" && ${#binaries[@]} -eq 0 ]] || usage_error "--bundle/--binaries only apply to deploy"
  validate_stamp
  check_environment
  if [[ ${#units[@]} -eq 0 && -f "$(record_path)" ]]; then
    log "using units from deploy record: $(record_path)"
    read_record_units "$(record_path)"
  fi
  if [[ ${#data_dirs[@]} -eq 0 && -f "$(record_path)" ]]; then read_record_snapshots "$(record_path)"; fi
  if [[ ${#data_dirs[@]} -eq 0 && ${#data_paths[@]} -gt 0 ]]; then log "using data snapshots from deploy record: $(record_path)"; fi
  shopt -s nullglob
  candidates=("$DEST_DIR"/*.bak."$STAMP")
  shopt -u nullglob
  for path in "${candidates[@]}"; do if [[ -f "$path" && ! -L "$path" ]]; then restorable+=("$path"); fi; done
  if [[ ${#restorable[@]} -eq 0 ]]; then die 1 "no backup files match stamp $STAMP in $DEST_DIR"; fi
  plan_rollback_data
  if [[ ${#data_paths[@]} -gt 0 ]]; then
    if [[ "$NO_RESTART" == 1 ]]; then
      log "warning: units keep running while data dirs are restored (--no-restart); the result may be inconsistent"
    fi
    stop_units || die 4 "unit stop failed before rollback"
    restore_data_dirs || die 3 "data restore failed"
  fi
  for path in "${restorable[@]}"; do
    name="${path#"$DEST_DIR/"}"; name="${name%.bak."$STAMP"}"; dest="$DEST_DIR/$name"
    if [[ "$DRY_RUN" == 1 ]]; then log "[dry-run] would restore $path -> $dest"; continue; fi
    log "restoring $path -> $dest"
    replace_file "$path" "$dest" || die 3 "restore failed: $path"
    restored+=("$dest")
  done
  if [[ ${#data_paths[@]} -gt 0 ]]; then start_units || die 4 "unit start failed after rollback"
  else restart_units || die 4 "unit restart failed after rollback"; fi
  run_probes || die 5 "probe failed after rollback"
  log "rollback summary (stamp $STAMP): restored $(describe_list "${restored[@]}")"
  log "  data dirs restored from snapshots: $(describe_list "${data_paths[@]}")"
}

cmd_list() {
  [[ ${#data_dirs[@]} -eq 0 ]] || usage_error "--data-dir only applies to deploy and rollback"
  if [[ ! -d "$DEST_DIR" ]]; then log "no deploy records: directory does not exist: $DEST_DIR"; return 0; fi
  python3 - "$DEST_DIR" "$SELF" "$PROGNAME" "$RECORD_PREFIX" <<'PY'
import json, pathlib, sys
dest_dir, self, progname, prefix = sys.argv[1:5]
records = sorted(pathlib.Path(dest_dir).glob(f"{prefix}*.json"))
if not records:
    print(f"{progname}: no deploy records in {dest_dir}")
for path in records:
    stamp = path.name[len(prefix):-len(".json")]
    try:
        record = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError, AttributeError) as error:
        print(f"{progname}: {path.name}: invalid record: {error}", file=sys.stderr)
        continue
    units = record.get("units", [])
    snapshots = record.get("data_snapshots", {})
    unit_args = "".join(f" --unit {unit}" for unit in units)
    binaries = ",".join(record.get("binaries", {})) or "none"
    print(f"{stamp} commit={record.get('commit', '?')} binaries={binaries} units={','.join(units) or 'none'}"
          f" data-snapshots={len(snapshots) if isinstance(snapshots, dict) else 0}"
          f" rollback: {self} rollback --stamp {stamp} --dest-dir {dest_dir}{unit_args}")
PY
}

trap cleanup EXIT
parse_args "$@"
case "$COMMAND" in
  deploy) cmd_deploy ;;
  rollback) cmd_rollback ;;
  list) cmd_list ;;
esac
