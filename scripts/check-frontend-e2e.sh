#!/usr/bin/env bash
# Run every browser scenario independently and report all failures together.
set -euo pipefail
cd -P "$(dirname "$0")/../apps/desktop/frontend"
if node -e 'process.exit(process.allowedNodeEnvironmentFlags.has("--no-experimental-webstorage") ? 0 : 1)'; then
  export NODE_OPTIONS="${NODE_OPTIONS:+$NODE_OPTIONS }--no-experimental-webstorage"
fi
# Test harnesses must also work on fresh runners without developer skills.
if git grep -nE '/(Users|home)/[^/]+/\.(agents|codex)/' -- scripts; then
  echo 'Browser tests must not load scripts from a personal skills directory.' >&2
  exit 1
fi
out="$PWD/test-results/browser"
# The scroll harness appends the name reported by Playwright itself.
export CHAT_SCROLL_OUTPUT="$out/code-mode"
failed=()

check_engine() {
  local name=$1 engine=$2 log=$3
  case $name in
    browser-page) grep -Fxq 'chromium passed' "$log" && grep -Fxq 'webkit passed' "$log" ;;
    session) grep -q "^$engine passed:" "$log" ;;
    *) grep -q "^Playwright browser: $engine " "$log" ;;
  esac
}

run_case() {
  local name=$1 engine=$2
  shift 2
  local dir="$out/$name/$engine" run_dir
  mkdir -p "$dir"
  run_dir=$(mktemp -d "$dir/run.XXXXXXXX")
  printf '\nRunning %s/%s  %s\n' "$name" "$engine" "$*"
  if ! CHAT_TERMINAL_OUTPUT="$run_dir" MARKDOWN_REMOTE_EVIDENCE="$run_dir" FAST_MODE_ARTIFACTS="$run_dir" \
      SETTINGS_SHELL_OUTPUT="$run_dir/settings" WELCOME_RESPONSIVE_OUTPUT="$run_dir/welcome" \
      "$@" 2>&1 | tee "$dir/run.log"; then
    failed+=("$name/$engine")
  elif ! check_engine "$name" "$engine" "$dir/run.log"; then
    failed+=("$name/$engine (missing browser confirmation)")
  fi
}

run_engine() {
  local engine=$1 scenario
  shift
  run_case session "$engine" npm run test:session -- "$@"
  run_case scroll "$engine" npm run test:scroll -- "$@"
  run_case code-mode "$engine" npm run test:scroll -- --code-mode "$@"
  run_case csp "$engine" npm run test:terminal:production -- --csp "$@"
  for scenario in --panels --menu --markdown-resources --remote-badges --settings-shell; do
    run_case "${scenario#--}" "$engine" npm run test:terminal -- "$scenario" "$@"
  done
}

run_case browser-page both node scripts/browser-page.mjs
run_case fast-mode chromium node scripts/fast-mode/check.mjs
run_case fast-settings chromium node scripts/fast-mode/check.mjs --settings
run_case welcome-responsive chromium npm run test:terminal -- --welcome-responsive
run_engine chromium
run_engine webkit --webkit
if (( ${#failed[@]} )); then
  printf 'Browser check failed: %s\n' "${failed[@]}" >&2
  exit 1
fi
