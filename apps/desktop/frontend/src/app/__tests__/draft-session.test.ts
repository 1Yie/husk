import { expect, test } from 'vitest';
import { applyDraftSettings } from '../draft-session';
import { deferred, mockCommand, modelInfo, tauri } from '@/test/tauri';

const target = { root: '/project', id: 4 };
const manual = {
	provider: 'alternate',
	model: 'model-a',
	permissionMode: 'readOnly',
	agentMode: 'plan',
	thinkingLevel: 'medium',
	fastMode: 'fast',
	orch: 'off',
} as const;
const applied = {
	...modelInfo(),
	active_provider: manual.provider,
	active_model: manual.model,
	active_thinking_level: manual.thinkingLevel,
	active_permission_mode: manual.permissionMode,
	active_agent_mode: manual.agentMode,
	active_fast_mode: manual.fastMode,
	active_orch: manual.orch,
};

function install() {
	mockCommand('agent_session', () => applied, 'model_info');
	mockCommand('agent_session', () => ({ fast_mode: 'fast' }), 'set_fast_mode');
	mockCommand('agent_session', () => ({ mode: 'off' }), 'set_orch');
}
function operations() {
	return tauri.invoke.mock.calls.map(([, args]) =>
		args?.cmd ? Object.keys(args.cmd)[0] : args?.op
	);
}
const expected = [
	'SetPermissionMode',
	'SetAgentMode',
	'SetModel',
	'SetThinkingLevel',
	'model_info',
	'set_fast_mode',
	'set_orch',
	'model_info',
];

test('the confirmed deployment precedes Fast and the final read verifies every setting', async () => {
	install();
	const fence = deferred<typeof applied>();
	mockCommand('agent_session', () => fence.promise, 'model_info');
	const configuring = applyDraftSettings(target, manual, () => true);
	await expect.poll(() => operations()).toEqual(expected.slice(0, 5));
	fence.resolve(applied);
	expect(await configuring).toBe(true);
	expect(operations()).toEqual(expected);
	for (const [cmd, args] of tauri.invoke.mock.calls) {
		if (cmd === 'agent_cmd') expect(args?.target).toEqual(target);
		else expect(args).toMatchObject({ path: target.root, id: target.id });
		if (args?.op === 'model_info')
			expect(args?.payload).toEqual({ after_changes: true });
	}
});

test.each([...new Set(expected)])(
	'a rejected %s stops setup at the failing step',
	async (step) => {
		install();
		const fail = () => {
			throw new Error('unconfirmed');
		};
		if (step.startsWith('Set')) {
			mockCommand('agent_cmd', (args) => {
				if (args?.cmd && typeof args.cmd === 'object' && step in args.cmd)
					fail();
			});
		} else mockCommand('agent_session', fail, step);
		await expect(
			applyDraftSettings(target, manual, () => true)
		).rejects.toThrow('unconfirmed');
		expect(operations()).toEqual(expected.slice(0, expected.indexOf(step) + 1));
	}
);

test.each([
	{ active_provider: 'test' },
	{ active_model: 'model-b' },
	{ active_agent_mode: 'build' },
	{ active_permission_mode: 'bypassPermissions' },
	{ active_thinking_level: 'low' },
	{ active_fast_mode: 'off' },
	{ active_orch: 'on' },
])('an acknowledged but mismatched actor cannot send (%o)', async (stale) => {
	install();
	mockCommand('agent_session', () => ({ ...applied, ...stale }), 'model_info');
	await expect(applyDraftSettings(target, manual, () => true)).rejects.toThrow(
		'尚未生效'
	);
});

test('navigation during setup stops further commands on the old selection', async () => {
	let current = true;
	mockCommand('agent_cmd', () => {
		current = false;
	});
	expect(await applyDraftSettings(target, manual, () => current)).toBe(false);
	expect(operations()).toEqual(['SetPermissionMode']);
});

test('no explicit choices leave an ordinary first send free of extra requests', async () => {
	expect(await applyDraftSettings(target, {}, () => true)).toBe(true);
	expect(operations()).toEqual([]);
});

test('switching to Orch ignores stale manual speed and thinking but keeps permissions and agent mode', async () => {
	mockCommand('agent_session', () => ({ mode: 'on' }), 'set_orch');
	mockCommand(
		'agent_session',
		() => ({
			...modelInfo(),
			active_permission_mode: manual.permissionMode,
			active_agent_mode: manual.agentMode,
			active_orch: 'on',
		}),
		'model_info'
	);
	expect(
		await applyDraftSettings(target, { ...manual, orch: 'on' }, () => true)
	).toBe(true);
	expect(operations()).toEqual([
		'SetPermissionMode',
		'SetAgentMode',
		'set_orch',
		'model_info',
	]);
});
