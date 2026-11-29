#!/usr/bin/env bash
# gc_target.sh — garbage-collect stale cargo unit dirs so target/ cannot grow
# without bound.
#
# cargo >= 1.100 stores every compilation unit under
#   <target>/<profile>/build/<pkg>/<hash>/{fingerprint,out}
#   <target>/<profile>/incremental/<crate>-<hash>/
# and never garbage-collects them. Every new feature-set / profile / RUSTFLAGS
# / test-target combination mints a fresh <hash>, and a single debug test
# binary is 200-500M, so a target dir that is only ever built (never cleaned)
# grows by tens of GB per day. On one long-lived build host this leaked ~0.5T in nine days.
#
# Rules (deliberately conservative):
#   * skipped entirely while any cargo/rustc process is running;
#   * only <profile>/build/<pkg>/<hash> dirs carrying cargo's fingerprint/out
#     markers and <profile>/incremental/* are candidates, and only under
#     profile dirs that carry a cargo lock marker (so dag-rootfs etc. are never
#     touched);
#   * a candidate is removed only when its newest regular file is older than
#     GC_GRACE_HOURS (default 48);
#   * release/ artifacts are subject to the same age rule, nothing else under
#     target/ is examined.
#
# Usage: scripts/maintenance/target_gc/gc_target.sh [--grace HOURS] [--dry-run] [TARGET_DIR ...]
#   TARGET_DIR defaults to <repo>/target.   Env: GC_GRACE_HOURS, GC_DRY_RUN=1,
#   GC_FORCE=1 (skip the "cargo is running" guard; for --dry-run testing only).
# Exit code is 0 even when nothing is removable; 2 on usage errors.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"

usage() {
	cat <<'USAGE'
Usage: gc_target.sh [--grace HOURS] [--dry-run] [TARGET_DIR ...]
  Remove cargo unit dirs (build/<pkg>/<hash>/, incremental/*) whose newest file is
  older than HOURS (default GC_GRACE_HOURS=48). Skips entirely while cargo/rustc
  runs. TARGET_DIR defaults to <repo>/target. GC_DRY_RUN=1 lists without removing.
USAGE
}

grace="${GC_GRACE_HOURS:-48}"
dry_run="${GC_DRY_RUN:-0}"
force="${GC_FORCE:-0}"
targets=()

while [ $# -gt 0 ]; do
	case "$1" in
	--grace)
		[[ "${2:-}" =~ ^[0-9]+$ ]] || {
			echo "gc_target: --grace needs a whole number of hours" >&2
			exit 2
		}
		grace="$2"
		shift 2
		;;
	--dry-run) dry_run=1; shift ;;
	-h | --help) usage; exit 0 ;;
	-*) echo "gc_target: unknown option $1" >&2; usage >&2; exit 2 ;;
	*) targets+=("$1"); shift ;;
	esac
done
[ ${#targets[@]} -gt 0 ] || targets=("$repo_root/target")

cargo_running() {
	pgrep -x cargo >/dev/null 2>&1 || pgrep -x rustc >/dev/null 2>&1
}

is_cargo_profile_dir() { # $1 = dir
	local d
	for d in .cargo-lock .cargo-build-lock .cargo-artifact-lock; do
		[ -e "$1/$d" ] && return 0
	done
	return 1
}

is_stale() { # $1 = dir ; true when no regular file inside is newer than $grace hours
	[ -z "$(find "$1" -type f -newermt "-${grace} hours" -print -quit 2>/dev/null)" ]
}

remove_dir() { # $1 = dir
	[ -n "$1" ] && [ -d "$1" ] || return 0
	if [ "$dry_run" = 1 ]; then
		printf '  would remove %s\n' "${1%/}" >&2
	else
		rm -rf -- "${1%/}"
	fi
}

# collect unit dirs of one build/ dir: new layout build/<pkg>/<hash>/{fingerprint,out}
# and legacy layout build/<pkg>-<hash>/{out,output}.
collect_build_units() { # $1 = build dir ; prints one dir per line
	local pkg unit
	[ -d "$1" ] || return 0
	for pkg in "$1"/*/; do
		[ -d "${pkg}fingerprint" ] || [ -d "${pkg}out" ] || {
			for unit in "$pkg"*/; do
				[ -d "${unit}fingerprint" ] || [ -d "${unit}out" ] || continue
				printf '%s\n' "$unit"
			done
			continue
		}
		printf '%s\n' "$pkg"
	done
}

prune_empty_pkg_dirs() { # $1 = build dir
	[ -d "$1" ] || return 0
	find "$1" -mindepth 1 -maxdepth 1 -type d -empty -print -exec rmdir {} \; >/dev/null
}

gc_profile() { # $1 = profile dir (e.g. target/debug) ; echoes "<removed> <examined>"
	local profile="$1" unit removed=0 examined=0 candidates=()
	[ -d "$profile" ] || {
		echo "0 0"
		return 0
	}
	while IFS= read -r unit; do candidates+=("$unit"); done < <(collect_build_units "$profile/build")
	while IFS= read -r unit; do candidates+=("$unit"); done < <(find "$profile/incremental" -mindepth 1 -maxdepth 1 -type d 2>/dev/null)
	for unit in "${candidates[@]}"; do
		examined=$((examined + 1))
		is_stale "$unit" || continue
		remove_dir "$unit"
		removed=$((removed + 1))
	done
	[ "$dry_run" = 1 ] || prune_empty_pkg_dirs "$profile/build"
	echo "$removed $examined"
}

gc_target() { # $1 = target dir
	local target="$1" profile removed examined
	local total_removed=0 total_examined=0 before
	[ -d "$target" ] || {
		echo "gc_target: skip $target (not a directory)"
		return 0
	}
	target="${target%/}"
	before="$(df -h "$target" | awk 'NR==2 {print $3 " used, " $4 " avail"}')"
	echo "gc_target: $target (grace ${grace}h$( [ "$dry_run" = 1 ] && printf ', dry-run'))"
	# target/<profile>, target/<custom-profile>/<profile> and target/<triple>/<profile>
	while IFS= read -r profile; do
		is_cargo_profile_dir "$profile" || continue
		read -r removed examined < <(gc_profile "$profile")
		total_removed=$((total_removed + removed))
		total_examined=$((total_examined + examined))
		[ "$removed" -gt 0 ] && printf '  %-40s -%d/%d unit dirs\n' "${profile#"$target"/}" "$removed" "$examined"
	done < <(find "$target" -mindepth 1 -maxdepth 3 -type d \( -name debug -o -name release \) 2>/dev/null)
	printf '  %d/%d unit dirs removed; %s\n' "$total_removed" "$total_examined" "$before"
}

main() {
	if [ "$force" != 1 ] && cargo_running; then
		echo "gc_target: cargo/rustc is running — skipping this pass"
		return 0
	fi
	local t
	for t in "${targets[@]}"; do gc_target "$t"; done
}

main
