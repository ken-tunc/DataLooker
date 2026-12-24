#!/usr/bin/env bash
set -euo pipefail

# Have Verus prove what `src-tauri/verus/lib.rs` lists. Arguments go to Verus.
#
# Verus is fetched on the first run and kept under `target`. It is pinned by
# hash, and each release works with one version of Rust alone, which it names and
# which has nothing to do with the one the app is built with.

VERSION="0.2026.12.20.7c69201"
case "$(uname -s)-$(uname -m)" in
Linux-x86_64)
	PLATFORM="x86-linux"
	HASH="eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365"
	;;
Darwin-arm64)
	PLATFORM="arm64-macos"
	HASH="2b4d17369c8e8e19d20455cda8ac057685c0f0735483ea964f99f4c7ba56627c"
	;;
Darwin-x86_64)
	PLATFORM="x86-macos"
	HASH="0b9bceedafd35b5965216d9f4fa5e488e4e2fa2c9048e2c5293add2d9e68843a"
	;;
*)
	echo "Verus has no release for $(uname -s) on $(uname -m)" >&2
	exit 1
	;;
esac

cd "$(dirname "$0")/../src-tauri"
KEPT="target/verus-${VERSION}"

if [[ ! -d "${KEPT}" ]]; then
	mkdir -p target
	FETCHED="$(mktemp -d target/verus-fetch.XXXXXX)"
	trap 'rm -rf "${FETCHED}"' EXIT
	curl -sSfL --retry 3 -o "${FETCHED}/verus.zip" \
		"https://github.com/verus-lang/verus/releases/download/release/${VERSION}/verus-${VERSION}-${PLATFORM}.zip"
	echo "${HASH}  ${FETCHED}/verus.zip" | shasum -a 256 -c - >/dev/null
	unzip -q "${FETCHED}/verus.zip" -d "${FETCHED}"
	mv "${FETCHED}/verus-${PLATFORM}" "${KEPT}"
fi

RUST="$(sed -n 's/.*"toolchain": "\([0-9.]*\)-.*/\1/p' "${KEPT}/version.json")"
rustup --quiet toolchain install "${RUST}" --profile minimal --no-self-update >/dev/null

"${KEPT}/verus" --crate-type=lib verus/lib.rs "$@"
