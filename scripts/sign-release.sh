#!/usr/bin/env bash
# Writes latest.json for the release files in a folder: the version, the commit, and for every
# file its SHA-256 and the release key's Ed25519 signature of "prune-update\n<version>\n<file>\n<sha256>"
# (crates/prune-update/src/manifest.rs reads it and checks the signature). The key is
# PRUNE_UPDATE_KEY, a PEM private key; its public half is PUBLIC_KEY in crates/prune-update/src/lib.rs.
#
#   PRUNE_UPDATE_KEY="$(cat update-key.pem)" scripts/sign-release.sh release 0.1.42 [commit]
set -euo pipefail

DIR="${1:?Give the folder of release files.}"
VERSION="${2:?Give the version.}"
COMMIT="${3:-}"
[ -n "${PRUNE_UPDATE_KEY:-}" ] || { echo "sign-release: PRUNE_UPDATE_KEY is missing" >&2; exit 1; }

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
(umask 077 && printf '%s\n' "$PRUNE_UPDATE_KEY" > "$WORK/key.pem")

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

assets=""
for file in "$DIR"/Prune-* "$DIR"/Prune.apk; do
    [ -f "$file" ] || continue
    name="$(basename "$file")"
    sha="$(sha256 "$file")"
    printf 'prune-update\n%s\n%s\n%s' "$VERSION" "$name" "$sha" > "$WORK/statement"
    openssl pkeyutl -sign -inkey "$WORK/key.pem" -rawin -in "$WORK/statement" -out "$WORK/signature"
    signature="$(base64 < "$WORK/signature" | tr -d '\n')"
    assets="$assets${assets:+,}
    \"$name\": { \"sha256\": \"$sha\", \"signature\": \"$signature\" }"
    echo "Signed $name" >&2
done
[ -n "$assets" ] || { echo "sign-release: no Prune-* or Prune.apk files in $DIR" >&2; exit 1; }

cat > "$DIR/latest.json" <<JSON
{
  "version": "$VERSION",
  "commit": "$COMMIT",
  "assets": {$assets
  }
}
JSON
echo "Wrote $DIR/latest.json" >&2
