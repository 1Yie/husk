// Stand in for the native session service. The normal entry point installs
// the real stream listener, sidebar, history fold, store and chat renderer.
import { unexpectedIpc } from '../terminal-reveal/fixture-ipc';
import { emit, invoke as sharedInvoke } from '../terminal-reveal/tauri';
import type {
	OnboardingStateResponse,
	SandboxInfo,
	UpdateCheck,
} from '@/lib/agent-ipc/sessions';
import type { CodeModeState } from '@/lib/agent-ipc/code-mode';
import type { AgentEventEnvelope, ProjectSessionRow, UiEvent } from '@/types';
export * from '../terminal-reveal/tauri';
export const getVersion = async () => '0.0.0';

const root = '/repo';
const name = 'repo';
const ids = [1, 2, 3, 4, 5, 6, 7, 8];
let active = 1;
const opens: number[] = [];
const advanced = new Set<number>();
const row = (id: number): ProjectSessionRow => ({
	id,
	title: `Conversation ${id}`,
	preview: '',
	active: id === active,
	updated_at: 100 - id,
	archived: false,
	running: false,
	pinned: false,
});
const recent = (id: number) => ({
	root,
	project: name,
	current: true,
	row: row(id),
});
const snapshot = (id: number) => ({
	active: id,
	stream: {
		instance: id,
		sequence: advanced.has(id) ? 2 : 1,
		running: false,
		conflict: false,
	},
	queue_revision: 1,
	revision: 'persisted',
	history:
		id === 7
			? []
			: [
					{ role: 'user', content: `Saved prompt ${id}` },
					{ role: 'assistant', content: `Saved reply ${id}` },
				],
});

const updates: Partial<Record<number, UiEvent>> = {
	2: { SystemMessage: 'Session restored' },
	3: { StateChanged: 'Idle' },
	4: {
		Custom: {
			kind: 'code_mode.publication',
			payload: {
				root,
				session_id: 4,
				revision: 5,
				view_id: 'fixture',
				execution_strategy: 'react',
				runtime_available: true,
				view: { publication: 'recovery_required' },
				publication_report: { applied: [{ path: 'recovery.ts' }] },
				drain_pending: false,
			} satisfies CodeModeState,
		},
	},
};

const recovery: string[] = [];
const fixture = {
	opens,
	advanced,
	recovery,
	waiting: 0,
	release: () => {},
	fault: 'reject',
	permission: 'bypassPermissions',
	trace: [] as string[],
	prompts: [] as string[],
};
Object.assign(window, { sessionFixture: fixture });

export async function invoke(
	command: string,
	args: {
		op?: string;
		root?: string;
		sessionId?: number;
		id?: number;
		path?: string;
		payload?: {
			archived?: boolean;
			ids?: number[];
			defaults?: boolean;
			after_changes?: boolean;
		};
		target?: { root: string; id: number };
		cmd?: { SetPermissionMode?: { mode: string }; Prompt?: { text: string } };
	} = {}
) {
	const { id = 0, op, payload } = args;
	const generation = String(opens.length + 1);
	if (command === 'check_update')
		return {
			current: '0.0.0',
			latest: '0.0.0',
			is_newer: false,
			url: null,
			notes: null,
			asset: null,
		} satisfies UpdateCheck;
	if (command === 'agent_cmd') {
		if (args.target?.root !== root || args.target.id !== active)
			throw new Error('Wrong first-send target');
		if (args.cmd?.SetPermissionMode) {
			const mode = args.cmd.SetPermissionMode.mode;
			fixture.trace.push(mode);
			if (fixture.fault === 'reject') throw new Error('Rejected setting');
			if (fixture.fault !== 'stale') fixture.permission = mode;
			if (fixture.fault === 'lost') throw new Error('Lost setting reply');
			return;
		}
		if (args.cmd?.Prompt) {
			fixture.trace.push('prompt');
			fixture.prompts.push(args.cmd.Prompt.text);
			return;
		}
		return unexpectedIpc(command, Object.keys(args.cmd ?? {})[0]);
	}
	if (command === 'agent_session') {
		switch (op) {
			case 'get_appearance':
			case 'git_info':
			case 'workspace_changes':
			case 'linked_roots':
				return sharedInvoke(command, { op });
			case 'get_dev_config':
				return { developer_ui: false };
			case 'get_default_prefs':
				return { permission_mode: 'bypassPermissions' };
			case 'notification_permission':
				return 'unavailable';
			case 'get_app_config':
				return { revision: 'fixture', config: { providers: {} } };
			case 'get_sandbox_info':
				return {
					backend: 'fixture',
					tier: 'full',
					is_fallback: false,
					filesystem: true,
					network: true,
					command_limits: true,
				} satisfies SandboxInfo;
			case 'get_onboarding_state':
				return {
					status: 'completed',
					version: 1,
					should_show: false,
					model_configured: true,
				} satisfies OnboardingStateResponse;
			case 'draft':
				if (args.path !== root) throw new Error('Wrong draft workspace');
				active = 0;
				return null;
			case 'new':
				if (args.path !== root) throw new Error('Wrong draft workspace');
				fixture.trace.push('new');
				active = ids.length + 1;
				ids.push(active);
				return { active };
			case 'attach_bytes':
				return {
					name: 'note.png',
					path: '/repo/note.png',
					kind: 'image',
					data_url:
						'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M/wHwAF/gL+Xw0dwwAAAABJRU5ErkJggg==',
				};
			case 'model_info':
				if (payload?.after_changes) {
					if (id !== active || args.path !== root)
						throw new Error('Wrong confirmation target');
					fixture.trace.push('confirm');
					if (fixture.fault === 'delayed')
						await new Promise<void>((resolve) => {
							fixture.release = resolve;
						});
				}
				return {
					active_model: 'fixture',
					active_provider: 'fixture',
					models: [],
					permission_modes: ['default', 'readOnly', 'bypassPermissions'],
					active_permission_mode: payload?.defaults
						? 'bypassPermissions'
						: fixture.permission,
				};
			case 'workspace_info':
				if (active === 8) recovery.push(op);
				return { root, name, active, recents: [] };
			case 'sidebar':
				return {
					generation,
					projects: [
						{
							root,
							name,
							current: true,
							total: ids.length,
							archived_total: 0,
							last_opened: 1,
						},
					],
					recents: ids.map(recent),
					active: recent(active),
				};
			case 'sidebar_page':
				return {
					root,
					generation,
					archived: !!payload?.archived,
					rows: payload?.archived ? [] : ids.map(row),
					next_cursor: null,
				};
			case 'sidebar_rows':
				return { generation, rows: payload?.ids?.map(row) ?? [], missing: [] };
			case 'sidebar_row':
				return { known_project: true, row: row(id) };
			case 'open':
				if (args.path !== root || !ids.includes(id))
					throw new Error('Unexpected open');
				active = id;
				opens.push(id);
				// The host selected 8 but its first reply never reached the window.
				if (id === 8 && !recovery.length) {
					recovery.push(op);
					throw new Error('Lost open reply');
				}
				return snapshot(id);
			case 'recover_view':
				if (id === 8) {
					if (active !== id || args.path !== root)
						throw new Error('Wrong recovery target');
					recovery.push(op);
				}
				return snapshot(id);
			case 'stream_status':
				return snapshot(id);
			case 'active_children': {
				// The stream cursor advances while the first open is folding.
				// None of these events supplies a transcript.
				const event = updates[id];
				const firstUpdate = event && !advanced.has(id);
				if (firstUpdate) {
					advanced.add(id);
					await emit('agent://event', {
						root,
						session: id,
						instance: id,
						session_seq: 2,
						event,
					} satisfies AgentEventEnvelope);
				}
				if ((id === 4 && firstUpdate) || id === 5) {
					await new Promise<void>((resolve) => {
						fixture.release = resolve;
						fixture.waiting = id;
					});
					fixture.waiting = 0;
				}
				return { children: [], approvals: [] };
			}
			case 'tool_rows_feed':
				return { rows: [] };
			case 'bg_list':
				return { jobs: [] };
			case 'peek_notification_click':
				return null;
		}
	}
	if (command === 'code_mode_state')
		return sharedInvoke(command, {
			root: args.root,
			sessionId: args.sessionId,
		});
	return unexpectedIpc(command, op);
}
