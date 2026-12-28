#!/usr/bin/env bash
# check-unix-core.sh [--default | --delegated] [target]
set -euo pipefail
mode=lean
case ${1:-} in
  --default) mode=default; shift ;;
  --delegated) mode=delegated; shift ;;
esac
if [[ $# -gt 1 || ${1:-} == -* ]]; then
  echo "usage: $0 [--default | --delegated] [target]" >&2
  exit 2
fi
bin="${CARGO_TARGET_DIR:-target}/debug"
if [[ $# -gt 0 ]]; then
  bin="${CARGO_TARGET_DIR:-target}/$1/debug"
  set -- --target "$1"
fi

# A successful exit alone can mean that cfg disabled every test, or that a
# fixture silently skipped a feature. Keep the output visible on failure.
log=$(mktemp)
trap 'rm -f "$log"' EXIT
require_line() {
  local marker
  tee "$log"
  for marker in "$@"; do
    grep -Fxq -- "$marker" "$log" || { echo "Missing success marker: $marker" >&2; return 1; }
  done
}
require_tests() {
  local name
  tee "$log"
  for name in "$@"; do
    if ! grep -Eq "^test $name \.\.\. ok$" "$log"; then
      echo "No passing test matching $name" >&2
      return 1
    fi
  done
}
acp() {
  nice -n 10 python3 -B apps/acp/tests/stdio.py "$bin/husk-acp" "$@" | require_line 'ACP stdio OK'
}

if [[ $mode == default ]]; then
  nice -n 10 cargo build --locked -p husk-core -p husk-acp -p husk-worker --bins "$@"
  nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" |
    require_line 'Semantic load blocks shutdown, cancellation and unrelated settings OK' \
      'Same-name provider switch, first-send settings and cold-start billing OK' \
      'Full desktop window API, shared actor, fanout, isolation and restart safety OK'
  nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --sandbox-plugins --require-wasm |
    require_line 'WASM guest read stdin and returned its expected result without environment or preopens'
  exit 0
fi

check_sandbox() {
  if [[ "$(uname -s)" == Linux ]]; then
    export KOREI_TEST_CGROUP_PARENT="${HUSK_CODE_MODE_CGROUP:?requires a delegated cgroup v2 domain}"
    nice -n 10 cargo build --locked -p agent-sandbox --bin agent-sandbox-launcher "$@"
  else
    nice -n 10 cargo test --locked -p husk-worker --test code_mode_runtime "$@" -- \
      --format pretty --color never unused_handler_does_not_wait_for_the_session_writer_on_drop |
      require_tests unused_handler_does_not_wait_for_the_session_writer_on_drop
  fi
  nice -n 10 cargo test --locked -p agent-sandbox --test isolated_spawn "$@" -- --format pretty --color never |
    require_tests owned_pause_stops_private_writes_and_expires_with_the_process
  nice -n 10 cargo test --locked -p husk-worker --test worker_transport "$@" -- --format pretty --color never |
    require_tests isolated_worker_round_trip
  nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --worker |
    require_line 'Installed Worker returned the computed result once alongside direct tools'
  nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --worker --editor-first |
    require_line 'Installed Worker returned the computed result once alongside direct tools' \
      'ACP-started Core released both tickets and its profile after the desktop drain'
  acp --mcp
  acp --core --mcp
}

# The Linux CI service uses the binaries built by the unprivileged lean job.
if [[ $mode == delegated ]]; then
  if [[ $(uname -s) != Linux || $EUID == 0 ]]; then
    echo "--delegated requires an unprivileged Linux service with Delegate=yes" >&2
    exit 1
  fi
  domain=$(sed -n 's/^0:://p' /proc/self/cgroup)
  if [[ $domain != /* || $domain == / || ! -w /sys/fs/cgroup$domain/cgroup.procs ]]; then
    echo "Missing writable cgroup v2 delegation for $domain" >&2
    exit 1
  fi
  export HUSK_CODE_MODE_CGROUP="/sys/fs/cgroup$domain"
  check_sandbox "$@"
  exit 0
fi

nice -n 10 cargo build --locked -p husk-core -p husk-acp -p husk-worker --no-default-features "$@"
HUSK_TEST_ACP_BIN="$(cd "$bin" && pwd)/husk-acp"
export HUSK_TEST_ACP_BIN
nice -n 10 cargo test --locked -p husk-private-fs -p husk-ipc -p husk-device "$@"
nice -n 10 cargo test --locked -p husk-host --test profile_isolation --test sandbox_paths "$@"
nice -n 10 cargo test --locked -p agent-kernel --test compaction "$@" -- --format pretty --color never |
  require_tests split_prefix_keeps_all_fragments_and_commits_one_final_note \
    later_page_failure_never_publishes_an_intermediate_note \
    reserved_output_and_live_cost_cannot_displace_the_latest_tool_group \
    cancelling_either_kind_of_summary_never_starts_a_foreground_sample_or_suppresses_retry \
    routed_turn_compacts_before_select_using_the_foreground_budget_and_base_summarizer \
    live_threshold_slot_applies_on_the_next_round_and_recovers_from_poison
nice -n 10 cargo test --locked -p agent-tools-fs --features sandbox --test leased "$@" -- --format pretty --color never |
  require_tests host_ignore_configuration_matches_native_in_isolated_process \
    all_tools_use_private_bytes_and_ignore_files_and_stage_every_write \
    stale_preimages_live_grants_and_aliases_refuse_without_ambient_effects \
    dropped_commit_and_cancelled_waiter_keep_actual_io_alive_through_observer
office_tests=(office::tests::bundled_executable_must_be_an_absolute_regular_file
              office::tests::bundled_cli_uses_literal_arguments_and_synchronous_writes)
if [[ $(uname -s) == Darwin ]]; then
  office_tests+=(office::tests::leased_file_path_is_private_and_the_source_stays_unchanged)
fi
nice -n 10 cargo test --locked -p agent-tools-office --lib "$@" -- --format pretty --color never |
  require_tests "${office_tests[@]}"
nice -n 10 cargo test --locked -p husk-store --lib "$@" -- \
  --format pretty --color never files::requests::tests files::tests::journal_rebuild_exposes_only_the_last_commit_at_every_edit_boundary \
  files::tests::only_untouched_reservations files::tests::retirement_ \
  files::tests::fields_updates_and_tombstones_survive_parallel_repository_handles |
  require_tests 'files::requests::tests::.*' files::tests::journal_rebuild_exposes_only_the_last_commit_at_every_edit_boundary \
    'files::tests::only_untouched_reservations.*' 'files::tests::retirement_.*' \
    files::tests::fields_updates_and_tombstones_survive_parallel_repository_handles
nice -n 10 cargo test --locked -p agent-sandbox --bin agent-sandbox-launcher --test snapshot_security "$@"
nice -n 10 cargo test --locked -p husk-core -p husk-acp-server --no-default-features "$@"
nice -n 10 python3 -B apps/core/tests/storage.py "$bin/husk-core"
nice -n 10 python3 -B apps/core/tests/home_layout.py "$bin/husk-core"
nice -n 10 python3 -B apps/core/tests/managed.py "$bin/husk-acp"
nice -n 10 python3 -B apps/core/tests/pilot.py "$bin/husk-core" --faults
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --write-failure |
  require_line 'Pending settings saved after disk recovery while admission remained closed'
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --event-crash
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --compaction |
  require_line 'Verified compacted histories and costs after SIGKILL' \
    'Verified compacted histories and costs after graceful shutdown'
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --large-history
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --large-tools
soak_markers=('Full desktop window API, shared actor, fanout, isolation and restart safety OK')
if [[ $(uname -s) == Linux && -z ${HUSK_CODE_MODE_CGROUP:-} ]]; then
  soak_markers+=('Missing cgroup delegation reported before Worker startup')
fi
nice -n 10 python3 -B apps/core/tests/windows_ui.py "$bin/husk-core" --soak | require_line "${soak_markers[@]}"
acp
acp --core
# Unlike the fallback cases above, a sandbox-capable build has to execute a
# real tool through the installed Worker and return the result to the model.
if [[ "$(uname -s)" == Darwin || -n "${HUSK_CODE_MODE_CGROUP:-}" ]]; then
  check_sandbox "$@"
fi
for option in --crash --replay --drain; do
  nice -n 10 python3 -B apps/acp/tests/stdio.py "$bin/husk-acp" --core "$option" |
    require_line "Core fault case OK $option"
done
# Test the managed adapter separately from the lean Core used above.
nice -n 10 cargo test --locked -p husk-host --lib --features wasm "$@" -- \
  --format pretty --color never session_manager::views::tests session_manager::views::connectors::wasm::tests \
  device:: control::tests plugins::plugin_arguments_hide_inline_and_separate_values_without_losing_the_entrypoint |
  require_tests session_manager::views::tests::window_prompt_waits_for_queued_status_then_admits_once \
    'session_manager::views::connectors::wasm::tests::.*' \
    'device::.*' 'control::tests::.*' plugins::plugin_arguments_hide_inline_and_separate_values_without_losing_the_entrypoint
