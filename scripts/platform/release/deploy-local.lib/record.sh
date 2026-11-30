# Function library for deploy-local.sh (sourced by it; never executed
# directly). The globals it reads, the globals it assigns for the entry's
# cleanup, and the helpers it calls (die/log/usage_error/retry) all live in
# the entry script, which is the only place shellcheck needs to check them.
# shellcheck shell=bash disable=SC2154,SC2034
# Deploy record (JSON) writing and reading.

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
