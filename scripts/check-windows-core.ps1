# Runs on disposable Windows accounts only. Known Folder APIs use the account
# profile even when HOME is set, so the maintenance test refuses existing data.
param(
    [Parameter(Mandatory)]
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string]$Target
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (-not $IsWindows -or $env:HUSK_DISPOSABLE_WINDOWS_RUNNER -ne 'yes') {
    throw 'Use a fresh disposable Windows test account.'
}
if ($PSVersionTable.PSVersion -lt [version]'7.4') {
    throw 'PowerShell 7.4 or later is required for native command errors.'
}
$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
if (($Target.StartsWith('aarch64') -and $arch -ne 'Arm64') -or
    ($Target.StartsWith('x86_64') -and $arch -ne 'X64')) {
    throw "Native Windows runner architecture $arch does not match $Target."
}
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
cargo build --locked -p husk-core -p husk-acp -p husk-worker --no-default-features --target $Target
$env:HUSK_TEST_ACP_BIN = (Resolve-Path "target/$Target/debug/husk-acp.exe").Path
# Cargo returns success if a renamed test no longer matches its filter.
# Check each required test in the group, even when its siblings passed.
function Invoke-RequiredTest([string[]]$Names, [string[]]$CargoArgs) {
    # Stream the transcript before checking Cargo's status. PowerShell 7.4
    # otherwise throws on exit 101 before the captured assertions are printed.
    $PSNativeCommandUseErrorActionPreference = $false
    cargo test --locked --target $Target @CargoArgs '--' '--format=pretty' '--color=never' |
        Tee-Object -Variable transcript
    if ($LASTEXITCODE -ne 0) {
        throw "Windows test command failed with exit code $LASTEXITCODE"
    }
    foreach ($name in $Names) {
        if (-not ($transcript -cmatch ('^test (?:.*::)?' + [regex]::Escape($name) + ' \.\.\. ok$'))) {
            throw "Missing or failed Windows test $name"
        }
    }
}
Invoke-RequiredTest @(
    'ticket_requires_a_private_acl_and_an_unlinked_file'
    'conflict_card_cannot_discard_a_reused_instance_after_reconnect'
    'approval_cards_never_resolve_in_a_reused_instance_after_reconnect'
) @('-p', 'husk-private-fs', '-p', 'husk-ipc', '--lib')
Invoke-RequiredTest @(
    'active_queue_claim_is_never_an_interruption_on_another_handle'
    'duplicate_and_changed_payloads_cannot_overwrite_durable_receipts'
    'index_write_failure_cannot_turn_a_committed_receipt_into_a_rejection'
    'rebuilding_many_receipts_rejects_a_torn_delete_after_the_last_commit'
) @('-p', 'husk-store', '--lib', 'files::requests::tests')
$rebuild = 'journal_rebuild_exposes_only_the_last_commit_at_every_edit_boundary'
Invoke-RequiredTest $rebuild @('-p', 'husk-store', '--lib', $rebuild)
$retirement = 'retirement_skips_contended_session_and_workspace_without_writing'
Invoke-RequiredTest $retirement @('-p', 'husk-store', '--lib', $retirement)
Invoke-RequiredTest @(
    'a_live_confirmation_does_not_expire_but_a_lost_lease_does'
    'polling_cannot_keep_a_half_transferred_result_alive'
    'revocation_during_image_validation_cancels_delivery_and_preview'
    'preview_uses_the_retained_descriptor_and_expires_on_eviction'
    'a_full_prefix_never_becomes_a_successful_result'
) @('-p', 'husk-host', '--lib', 'device::')
Invoke-RequiredTest @(
    'conflict_resolution_waits_for_reserved_commands_and_admission'
    'shutdown_probe_never_waits_behind_an_in_progress_workspace_write'
    'views_route_controls_independently_and_reject_stale_instances'
) @('-p', 'husk-host', '--lib', 'session_manager::views::tests')
Invoke-RequiredTest 'native_appcontainer_stdio_job_and_cancellation' @('-p', 'agent-sandbox', '--lib', 'windows_isolated::tests')
Invoke-RequiredTest 'separate_versions_and_tamper_rejection' @('-p', 'husk-host', '--lib', 'runtime::windows_runtime')
Invoke-RequiredTest 'isolated_worker_round_trip' @('-p', 'husk-worker', '--test', 'worker_transport')
Invoke-RequiredTest 'pending_records_are_private_to_the_user_and_survive_concurrent_writers' @('-p', 'husk-desktop', '--no-default-features', '--bin', 'husk', 'pending_records_are_private')
Invoke-RequiredTest 'office_alias_preserves_known_workspace_identity' @('-p', 'husk-core', '--no-default-features', '--bin', 'husk-core', 'office_alias_preserves_known_workspace_identity')
Invoke-RequiredTest 'native_update_barrier' @('-p', 'husk-core', '--no-default-features', '--test', 'maintenance')
Invoke-RequiredTest @(
    'wasi_timer_cancellation_frees_the_actor_runtime'
    'wasi_limits_apply_to_each_new_instance'
    'wasi_stops_unbounded_guest_work'
    'wasi_accepts_only_successful_process_exit'
) @('-p', 'husk-host', '--lib', '--features', 'wasm', 'session_manager::views::connectors::wasm::tests')
