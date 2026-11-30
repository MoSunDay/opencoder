# Function library for deploy-local.sh (sourced by it; never executed
# directly). The globals it reads, the globals it assigns for the entry's
# cleanup, and the helpers it calls (die/log/usage_error/retry) all live in
# the entry script, which is the only place shellcheck needs to check them.
# shellcheck shell=bash disable=SC2154,SC2034
# Bundle verification, file replacement and install planning.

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
