#!/usr/bin/env bash
set -euo pipefail

# Break the lines changed since `main` one at a time and name each change no test
# noticed: `scripts/mutants.sh frontend|backend`. Further arguments go to Stryker
# or to cargo-mutants, and MUTATE_SINCE names another commit than `main`'s.
#
# A survivor is not a failure. Some change nothing a test could see, and only a
# person can tell which.

HALF="${1:?frontend or backend}"
shift

cd "$(dirname "$0")/.."
MUTATE_SINCE="$(git merge-base "${MUTATE_SINCE:-origin/main}" HEAD)"
export MUTATE_SINCE

case "${HALF}" in
frontend)
	vp exec stryker run "$@"
	;;
backend)
	# The copies are made here, and are gigabytes each.
	SCRATCH="$(mktemp -d)"
	trap 'rm -rf "${SCRATCH}"' EXIT
	export TMPDIR="${SCRATCH}"
	git diff --relative=src-tauri "${MUTATE_SINCE}" >"${SCRATCH}/changes.diff"

	# A copy leaves out `package.json`, where the version is.
	export TAURI_CONFIG='{"version":"0.0.0"}'
	# A property only has to fail here; its smallest counterexample is of no use.
	export PROPTEST_MAX_SHRINK_ITERS=0
	export CARGO_PROFILE_DEV_DEBUG=0
	# A loop broken so that it never ends can also fill the memory before its time
	# is up. macOS has no such limit.
	ulimit -v 8000000 2>/dev/null || true
	cd src-tauri
	CODE=0
	cargo mutants --in-diff "${SCRATCH}/changes.diff" "$@" || CODE=$?
	# 2 is a survivor and 3 a mutant that ran out of time.
	[[ "${CODE}" == [023] ]] || exit "${CODE}"
	;;
*)
	echo "Neither frontend nor backend: ${HALF}" >&2
	exit 1
	;;
esac
