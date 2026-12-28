#!/bin/sh
# Validate coordinated Husk/korei changes without rewriting Husk's Git pins or
# lockfile. The temporary copy receives Cargo's path patches, not this checkout.
set -eu

usage() {
    printf 'Usage: %s /path/to/korei [--korei-ext /path/to/korei-ext] [cargo arguments...]\n' "$0" >&2
    exit 2
}
[ "$#" -ge 1 ] || usage
korei=$(CDPATH= cd "$1" && pwd)
shift
extensions=
if [ "${1:-}" = --korei-ext ]; then
    [ "$#" -ge 2 ] || usage
    extensions=$(CDPATH= cd "$2" && pwd)
    shift 2
fi
root=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/husk-local-korei.XXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM

python3 - "$root" "$work" "$korei" "$extensions" <<'PY'
import json
import re
from pathlib import Path
import shutil
import subprocess
import sys

root, work = map(Path, sys.argv[1:3])
files = subprocess.check_output([
    'git', '-C', str(root), 'ls-files', '--cached', '--others', '--exclude-standard', '-z', '--', '.', ':(exclude).scratch/**',
]).split(b'\0')
for name in files:
    if not name:
        continue
    relative = Path(name.decode())
    source, destination = root / relative, work / relative
    if not source.exists() and not source.is_symlink():
        continue  # A tracked deletion is absent from the validation copy too.
    destination.parent.mkdir(parents=True, exist_ok=True)
    if source.is_symlink():
        destination.symlink_to(source.readlink())
    elif source.is_file():
        shutil.copy2(source, destination)

# Do not resolve the same package twice from two different path sources.
# Keep vendored extensions when checking just the kernel.
manifest = work / 'Cargo.toml'
manifest.write_text(manifest.read_text().replace(', "vendor/korei/kernel"', ''))
if sys.argv[4]:
    text = re.sub(r',\s*"vendor/korei-ext/[^"]+"', '', manifest.read_text())
    manifest.write_text(text)

# Use the temporary workspace's auto-discovered config, not just a --config
# argument: tests spawn cargo metadata subprocesses, which must see it too.
config = work / '.cargo' / 'config.toml'
config.parent.mkdir(parents=True, exist_ok=True)
original = config.read_text() if config.exists() else ''
patches = []
for repo, directory, required in [
    ('korei', sys.argv[3], 'agent-kernel'),
    ('korei-ext', sys.argv[4], 'agent-sandbox'),
]:
    if not directory:
        continue
    metadata = json.loads(subprocess.check_output([
        'cargo', 'metadata', '--format-version', '1', '--no-deps',
        '--manifest-path', str(Path(directory) / 'Cargo.toml'),
    ]))
    if required not in {p['name'] for p in metadata['packages']}:
        sys.exit(f'{directory} is not a {repo} workspace: missing {required}')
    patches.append(f'[patch."https://github.com/1Yie/{repo}.git"]')
    for package in metadata['packages']:
        path = Path(package['manifest_path']).parent
        patches.append(f'{json.dumps(package["name"])} = {{ path = {json.dumps(str(path))} }}')
config.write_text(original + '\n' + '\n'.join(patches) + '\n')
PY

if [ "$#" -eq 0 ]; then
    set -- test --offline -p husk-llm -p husk-host
fi
printf 'Validating temporary Husk workspace against %s%s\n' "$korei" "${extensions:+ and $extensions}" >&2
cd "$work"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
# Resolve path sources in the copy before callers run Cargo with --locked.
case " $* " in
    *" --offline "*|*" --frozen "*) export CARGO_NET_OFFLINE=true ;;
esac
case " $* " in
    *" --locked "*|*" --frozen "*)
        nice -n 10 cargo metadata --format-version 1 --filter-platform "$(rustc --print host-tuple)" >/dev/null ;;
esac
nice -n 10 cargo "$@"
