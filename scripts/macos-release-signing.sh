#!/bin/bash
# Only ephemeral release runners may install this self-signed identity.
set -euo pipefail
umask 077
fingerprint=D8AAFB685B9B7BD3694B8B859C7C11A4425672B3
bundle_id=husk.ingstar.im

if [[ ${1:-} == verify ]]; then
  app=${2:?missing app path}
  codesign --verify --deep --strict -R="identifier \"$bundle_id\" and certificate leaf = H\"$fingerprint\"" "$app"
  dr=$(codesign -dr - "$app" 2>&1 | sed -n 's/^designated => //p')
  expected="identifier \"$bundle_id\" and certificate root = H\"$(printf %s "$fingerprint" | tr A-F a-f)\""
  if [[ "$dr" != "$expected" ]]; then
    echo "Unexpected macOS designated requirement: $dr" >&2
    exit 1
  fi
  echo "Verified macOS identity: $dr"
  exit 0
fi

[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_OS:-} == macOS && ${SIGNING_RUNNER:-} == github-hosted ]] || {
  echo 'Signing setup requires a disposable GitHub-hosted macOS runner' >&2
  exit 1
}
dir=${RUNNER_TEMP:?}/husk-signing
kc=$dir/release.keychain-db
config=crates/app-tauri/tauri.release-signing.json
system=/Library/Keychains/System.keychain

case ${1:-} in
  prepare)
    : "${MACOS_CERTIFICATE:?Missing MACOS_CERTIFICATE}" "${MACOS_CERTIFICATE_PASSWORD:?Missing MACOS_CERTIFICATE_PASSWORD}"
    mkdir -m 700 "$dir"
    trap 'rm -f "$dir/signing.p12"' EXIT
    printf %s "$MACOS_CERTIFICATE" | base64 -D > "$dir/signing.p12"
    unset MACOS_CERTIFICATE
    password=$(openssl rand -hex 32)
    security create-keychain -p "$password" "$kc"
    security set-keychain-settings -lut 21600 "$kc"
    security unlock-keychain -p "$password" "$kc"
    security import "$dir/signing.p12" -k "$kc" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
    unset MACOS_CERTIFICATE_PASSWORD
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$kc" >/dev/null
    security find-certificate -c 'Husk Code Signing' -p "$kc" > "$dir/cert.pem"
    actual=$(openssl x509 -in "$dir/cert.pem" -noout -fingerprint -sha1 | cut -d= -f2 | tr -d ':')
    [[ $actual == "$fingerprint" ]] || { echo 'Unexpected signing certificate' >&2; exit 1; }
    # Trust the pinned public certificate only for code signing, never TLS.
    sudo -n security add-trusted-cert -d -r trustRoot -p codeSign -k "$system" "$dir/cert.pem"
    touch "$dir/trusted"
    security list-keychains -d user -s "$kc"
    security find-identity -v -p codesigning "$kc" | grep -F "$fingerprint"
    printf '{"bundle":{"macOS":{"signingIdentity":"%s"}}}\n' "$fingerprint" > "$config"
    ;;
  cleanup)
    [[ -d $dir ]] || exit 0
    # macOS security can wait for a GUI prompt even with noninteractive sudo.
    bounded_cleanup() {
      echo "Cleaning up: $*"
      python3 - "$@" <<'PY'
import subprocess, sys
try:
    subprocess.run(sys.argv[1:], stdin=subprocess.DEVNULL, timeout=15, check=True)
except (subprocess.SubprocessError, OSError) as error:
    print(f"::warning::Signing cleanup: {error}", flush=True)
    sys.exit(1)
PY
    }
    rm -f "$config" "$dir/signing.p12"
    if [[ -f $kc ]]; then
      bounded_cleanup security delete-keychain "$kc" || echo 'Removing temporary keychain files directly'
    fi
    # Private material must be gone before best-effort public trust cleanup.
    rm -f "$kc" "$kc"-wal "$kc"-shm "$kc"-journal
    [[ ! -e $kc && ! -e $dir/signing.p12 ]]
    if [[ -f $dir/trusted ]]; then
      bounded_cleanup sudo -n security remove-trusted-cert -d "$dir/cert.pem" || :
      bounded_cleanup sudo -n security delete-certificate -Z "$fingerprint" "$system" || :
    fi
    rm -f "$dir/cert.pem" "$dir/trusted"
    ;;
  *) echo 'Expected prepare, verify APP or cleanup' >&2; exit 2 ;;
esac
