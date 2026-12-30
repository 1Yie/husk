// Automated task (schedule) IPC wrappers — routed to husk-core via Tauri.

import { invoke } from './invoke';

export type ScheduleKind =
	| { kind: 'at'; run_at: string }
	| { kind: 'every'; interval_secs: number; anchor_at?: number }
	| { kind: 'cron'; expr: string };

export type MisfirePolicy = 'skip' | 'run_latest';

export type AutomationRunStatus =
	| 'planned'
	| 'running'
	| 'succeeded'
	| 'failed'
	| 'waiting_approval'
	| 'cancelled'
	| 'interrupted'
	| 'skipped';

export interface AutomationTask {
	id: string;
	name: string;
	prompt: string;
	workspace: string;
	schedule: ScheduleKind;
	timezone: string;
	enabled: boolean;
	permission_mode: 'dontAsk' | 'acceptEdits' | 'auto' | string;
	misfire: MisfirePolicy;
	timeout_secs: number;
	max_failures: number;
	consecutive_failures: number;
	created_at: number;
	updated_at: number;
	next_run_at?: number | null;
	last_run_at?: number | null;
	last_status?: AutomationRunStatus | null;
	last_session_id?: number | null;
}

export interface AutomationRun {
	run_id: string;
	task_id: string;
	task_name: string;
	workspace: string;
	scheduled_for: number;
	trigger: 'schedule' | 'manual';
	status: AutomationRunStatus;
	session_id?: number | null;
	started_at?: number | null;
	finished_at?: number | null;
	error?: string | null;
}

export interface AutomationListResponse {
	supported: boolean;
	tasks: AutomationTask[];
	running_ids: string[];
	active_runs: Record<string, { run_id: string; stopping: boolean }>;
	runs_count: number;
	server_time: number;
	system_timezone: string;
	load_error?: string | null;
}

export interface SaveAutomationInput {
	expected_enabled?: boolean;
	id?: string;
	name: string;
	prompt: string;
	workspace: string;
	schedule: ScheduleKind;
	timezone?: string;
	enabled: boolean;
	permission_mode?: string;
	misfire?: MisfirePolicy;
	timeout_secs?: number;
	max_failures?: number;
}

export function listAutomations() {
	return invoke<AutomationListResponse>('agent_session', {
		op: 'automation_list',
	});
}

export function listAutomationRuns(taskId?: string, limit = 50) {
	return invoke<{ runs: AutomationRun[] }>('agent_session', {
		op: 'automation_runs',
		payload: { task_id: taskId, limit },
	});
}

export function saveAutomation(input: SaveAutomationInput) {
	return invoke<{ task: AutomationTask }>('agent_session', {
		op: 'automation_save',
		payload: input,
	});
}

export function toggleAutomation(id: string, enabled: boolean) {
	return invoke<{ task: AutomationTask }>('agent_session', {
		op: 'automation_toggle',
		payload: { id, enabled },
	});
}

export function deleteAutomation(id: string) {
	return invoke<{ deleted: string }>('agent_session', {
		op: 'automation_delete',
		payload: { id },
	});
}

export function runAutomationNow(id: string) {
	return invoke<{ run: AutomationRun }>('agent_session', {
		op: 'automation_run_now',
		payload: { id },
	});
}

export function stopAutomation(id: string, run_id: string) {
	return invoke<{ stopping: boolean }>('agent_session', {
		op: 'automation_stop',
		payload: { id, run_id },
	});
}
