# Function library for deploy-local.sh (sourced by it; never executed
# directly). The globals it reads, the globals it assigns for the entry's
# cleanup, and the helpers it calls (die/log/usage_error/retry) all live in
# the entry script, which is the only place shellcheck needs to check them.
# shellcheck shell=bash disable=SC2154,SC2034
# systemctl stop/start/restart, transient-unit refusal and HTTP probes.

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

# (4) A transient unit (created by systemd-run) is unloaded by `systemctl stop`;
# the later `systemctl start` fails with "Unit not found", so the stop ->
# snapshot -> start sequence around --data-dir cannot work for it. Refused in
# the plan phase, before anything is touched. --no-restart never stops units,
# so it is not checked; an unknown answer (systemctl failure, empty output)
# counts as not transient and keeps the previous behaviour.
refuse_transient_units() {
  local unit answer
  [[ "$NO_RESTART" == 1 ]] && return 0
  for unit in "${units[@]}"; do
    answer="$("$SYSTEMCTL" show -p Transient --value "$unit" 2>/dev/null || true)"
    if [[ "$answer" == yes ]]; then
      die 4 "unit is transient (systemd-run): it is unloaded by systemctl stop and cannot be started again, so --data-dir cannot be used with it; stop it, snapshot manually and rebuild it with systemd-run: $unit"
    fi
  done
}
