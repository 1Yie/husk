import {
	act,
	fireEvent,
	screen,
	waitFor,
	within,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, test } from 'vitest';
import type { FastModeConfig } from '@/lib/agent-ipc';
import { renderWithProviders } from '@/test/render';
import { deferred, mockCommand, tauri } from '@/test/tauri';
import { fastModeDraft, validateFastMode } from '../fast-mode';
import { ModelPane } from '../index';
import type { Config as OrchConfig } from '../orch-settings';

function config(
	fastMode?: FastModeConfig,
	kind = 'openai_responses',
	fastKey = 'fastMode'
) {
	return {
		providers: {
			Vendor: {
				kind,
				base_url: 'https://gateway.example.invalid/v1',
				api_key: '••••',
				default_model: 'model-a',
				headers: { 'X-Provider': 'keep' },
				fastMode: { mode: 'custom', params: { vendor_fast: true } },
				modelOverrides: {
					'model-b': { fast_mode: { mode: 'speed' }, params: { keep: true } },
				},
				models: [
					{
						id: 'model-a',
						name: 'Model A',
						reasoning: true,
						context_window: 128000,
						thinking_level_map: { high: 'high' },
						params: { temperature: 0.7 },
						custom_vendor_setting: { keep: true },
						cost: {
							input: 2,
							output: 8,
							cache_read: 0.25,
							tiers: [{ input: 3 }],
						},
						...(fastMode ? { [fastKey]: fastMode } : {}),
					},
					'model-b',
				],
			},
		},
		agent: {
			default_provider: 'Vendor',
			default_model: 'model-a',
			provider_chain: ['Vendor'],
		},
		unrelated: { keep: true },
	};
}

function lastSaved() {
	const payload = tauri.invoke.mock.calls
		.filter(([, args]) => args?.op === 'save_app_config')
		.at(-1)?.[1]?.payload as { config: unknown; revision: string } | undefined;
	return payload?.config as
		(ReturnType<typeof config> & { orch: OrchConfig }) | undefined;
}

async function openEditor(
	fastMode?: FastModeConfig,
	kind?: string,
	fastKey?: string
) {
	const user = userEvent.setup();
	const initial = config(fastMode, kind, fastKey);
	mockCommand('agent_session', () => ({ config: initial }), 'get_app_config');
	mockCommand('agent_session', () => ({ success: true }), 'save_app_config');
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);
	await user.click(await screen.findByRole('button', { name: /Model A/ }));
	const dialog = await screen.findByRole('dialog');
	return { user, dialog, initial, fields: within(dialog) };
}

async function selectMode(
	user: ReturnType<typeof userEvent.setup>,
	label: string | RegExp
) {
	await user.click(screen.getByRole('button', { name: 'Fast 模式' }));
	await user.click(await screen.findByRole('menuitemradio', { name: label }));
}

async function save(user: ReturnType<typeof userEvent.setup>) {
	await user.click(screen.getByRole('button', { name: '保存' }));
	await waitFor(() => expect(lastSaved()).toBeDefined());
	return lastSaved()!;
}

test('shows the thinking icon from the level map without the reasoning switch', async () => {
	const initial = config();
	const modelConfig = initial.providers.Vendor.models[0] as Record<string, any>;
	delete modelConfig.reasoning;
	modelConfig.thinking_level_map = { low: 'low', high: 'high' };
	modelConfig.input = ['text', 'image'];
	mockCommand('agent_session', () => ({ config: initial }), 'get_app_config');
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);
	const model = await screen.findByRole('button', { name: /Model A/ });
	const thinking = within(model).getByRole('img', {
		name: '思考 Low/High',
	});
	expect(thinking).toBeInTheDocument();
	expect(
		within(model).getByRole('img', { name: '文本输入' })
	).toBeInTheDocument();
	expect(
		within(model).getByRole('img', { name: '图片输入' })
	).toBeInTheDocument();
	expect(within(model).queryByText('思考')).not.toBeInTheDocument();
	expect(within(model).queryByText('Low/High')).not.toBeInTheDocument();
});

test('Ultra Fast can be configured and removed without changing the regular Fast profile', async () => {
	const { user, fields } = await openEditor({ mode: 'priority' });
	await user.click(fields.getByRole('button', { name: 'Ultra Fast 模式' }));
	await user.click(await screen.findByRole('menuitemradio', { name: 'model' }));
	const input = fields.getByRole('textbox', { name: 'Ultra Fast 模型 ID' });
	expect(fields.getByRole('button', { name: '保存' })).toBeDisabled();
	await user.type(input, 'model-ultra');
	const saved = await save(user);
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		fastMode: { mode: 'priority' },
		ultraFastMode: { mode: 'model', model: 'model-ultra' },
	});
	const model = screen.getByRole('button', { name: /Model A/ });
	expect(within(model).getByRole('img', { name: 'Fast' })).toBeInTheDocument();
	expect(
		within(model).getByRole('img', { name: 'Ultra Fast' })
	).toBeInTheDocument();
	await user.click(model);
	expect(
		screen.getByRole('textbox', { name: 'Ultra Fast 模型 ID' })
	).toHaveValue('model-ultra');
	await user.click(screen.getByRole('button', { name: 'Ultra Fast 模式' }));
	await user.click(
		await screen.findByRole('menuitemradio', { name: '不开启' })
	);
	await user.click(screen.getByRole('button', { name: '保存' }));
	await waitFor(() =>
		expect(lastSaved()!.providers.Vendor.models[0]).not.toHaveProperty(
			'ultraFastMode'
		)
	);
	expect(lastSaved()!.providers.Vendor.models[0]).toHaveProperty('fastMode', {
		mode: 'priority',
	});
});

test('ChatGPT Ultra Fast saves service_tier: ultrafast by default', async () => {
	const { user, fields } = await openEditor(
		undefined,
		'openai_codex_responses'
	);
	await user.click(fields.getByRole('button', { name: 'Ultra Fast 模式' }));
	await user.click(
		await screen.findByRole('menuitemradio', {
			name: 'service_tier: ultrafast',
		})
	);
	const saved = await save(user);
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		ultraFastMode: { mode: 'ultrafast' },
	});
});

test('Fast is model-level opt-in, not enabled by the provider block, and preserves unrelated config', async () => {
	const { user, fields, initial } = await openEditor();
	expect(fields.queryByText('价格')).not.toBeInTheDocument();
	expect(fields.queryByRole('switch')).not.toBeInTheDocument();
	expect(fields.getByRole('button', { name: 'Fast 模式' })).toHaveTextContent(
		'不开启'
	);
	await selectMode(user, 'service_tier: priority');
	expect(fields.getByRole('button', { name: 'Fast 模式' })).toHaveTextContent(
		'service_tier: priority'
	);
	const saved = await save(user);
	const originalModel = initial.providers.Vendor.models[0];
	expect(saved).toEqual({
		...initial,
		providers: {
			Vendor: {
				...initial.providers.Vendor,
				models: [
					{ ...(originalModel as object), fastMode: { mode: 'priority' } },
					'model-b',
				],
			},
		},
	});
});

test('Anthropic uses the explicit speed choice without a separate switch', async () => {
	const { user, fields } = await openEditor(undefined, 'anthropic');
	expect(fields.getByRole('button', { name: 'Fast 模式' })).toHaveTextContent(
		'不开启'
	);
	await selectMode(user, 'speed: fast');
	expect(fields.getByRole('button', { name: 'Fast 模式' })).toHaveTextContent(
		'speed: fast'
	);
	const saved = await save(user);
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		fastMode: { mode: 'speed' },
		reasoning: true,
		thinking_level_map: { high: 'high' },
	});
});

test('the mode selector saves an exact same-provider model ID and reopens the saved settings', async () => {
	const { user, fields } = await openEditor({ mode: 'priority' });
	await selectMode(user, 'model');
	expect(fields.getByRole('button', { name: '保存' })).toBeDisabled();
	expect(lastSaved()).toBeUndefined();
	const id = fields.getByRole('textbox', { name: 'Fast 模型 ID' });
	await user.type(id, '  vendor-exact-fast-id  ');
	const saved = await save(user);
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		id: 'model-a',
		fastMode: { mode: 'model', model: 'vendor-exact-fast-id' },
	});
	await waitFor(() =>
		expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
	);
	await user.click(screen.getByRole('button', { name: /Model A/ }));
	expect(screen.getByRole('textbox', { name: 'Fast 模型 ID' })).toHaveValue(
		'vendor-exact-fast-id'
	);
});

test('custom params and string headers save and survive reopening without changing normal parameters', async () => {
	const { user, fields } = await openEditor({ mode: 'priority' });
	await selectMode(user, '自定义参数');
	expect(fields.getByRole('button', { name: '保存' })).toBeDisabled();
	fireEvent.change(fields.getByRole('textbox', { name: 'Fast 参数 JSON' }), {
		target: { value: '{"service_tier":"priority","nested":{"keep":[1,true]}}' },
	});
	fireEvent.change(fields.getByRole('textbox', { name: 'Fast 请求头 JSON' }), {
		target: { value: '{"X-Fast":"enabled"}' },
	});
	const saved = await save(user);
	const expected = {
		mode: 'custom',
		params: { service_tier: 'priority', nested: { keep: [1, true] } },
		headers: { 'X-Fast': 'enabled' },
	};
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		params: { temperature: 0.7 },
		fastMode: expected,
		reasoning: true,
	});
	await waitFor(() =>
		expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
	);
	await user.click(screen.getByRole('button', { name: /Model A/ }));
	expect(
		JSON.parse(
			(
				screen.getByRole('textbox', {
					name: 'Fast 参数 JSON',
				}) as HTMLTextAreaElement
			).value
		)
	).toEqual(expected.params);
	expect(
		JSON.parse(
			(
				screen.getByRole('textbox', {
					name: 'Fast 请求头 JSON',
				}) as HTMLTextAreaElement
			).value
		)
	).toEqual(expected.headers);
});

test('switching to speed keeps explicit JSON overrides and never modifies thinking', async () => {
	const overrides = { params: { vendor: true }, headers: { 'X-Fast': '1' } };
	const { user } = await openEditor({ mode: 'custom', ...overrides });
	await selectMode(user, 'speed: fast');
	const saved = await save(user);
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		fastMode: { mode: 'speed', ...overrides },
		thinking_level_map: { high: 'high' },
		reasoning: true,
	});
});

test('invalid JSON stays editable, blocks page save, and disabling removes the entire Fast block', async () => {
	const { user, fields, initial } = await openEditor({
		mode: 'custom',
		params: { enabled: true },
		headers: { 'X-Fast': '1' },
	});
	const params = fields.getByRole('textbox', { name: 'Fast 参数 JSON' });
	fireEvent.change(params, { target: { value: '{"partial":' } });
	expect(params).toHaveValue('{"partial":');
	expect(fields.getByRole('alert')).toHaveTextContent('有效的 JSON 对象');
	expect(fields.getByRole('button', { name: '保存' })).toBeDisabled();
	await user.click(fields.getByRole('button', { name: '保存' }));
	expect(lastSaved()).toBeUndefined();
	await selectMode(user, '不开启');
	expect(fields.getByRole('button', { name: '保存' })).toBeEnabled();
	const saved = await save(user);
	expect(saved.providers.Vendor.models[0]).not.toHaveProperty('fastMode');
	expect(saved.providers.Vendor.fastMode).toEqual(
		initial.providers.Vendor.fastMode
	);
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		params: { temperature: 0.7 },
	});
});

test('optional protocol fields stay collapsed and use the shared form disclosure', async () => {
	const { user, fields } = await openEditor({ mode: 'priority' });
	expect(
		fields.queryByRole('textbox', { name: 'Fast 参数 JSON' })
	).not.toBeInTheDocument();
	const advanced = fields.getByRole('button', { name: '高级参数' });
	expect(advanced).toHaveAttribute('aria-expanded', 'false');
	await user.click(advanced);
	expect(advanced).toHaveAttribute('aria-expanded', 'true');
	expect(
		fields.getByRole('textbox', { name: 'Fast 参数 JSON' })
	).toBeInTheDocument();
	expect(
		fields.getByRole('textbox', { name: 'Fast 请求头 JSON' })
	).toBeInTheDocument();
	await user.click(advanced);
	expect(advanced).toHaveAttribute('aria-expanded', 'false');
});

test('invalid headers block saving until corrected; header-only custom configuration is supported', async () => {
	const { user, fields } = await openEditor({ mode: 'priority' });
	await selectMode(user, '自定义参数');
	const headers = fields.getByRole('textbox', { name: 'Fast 请求头 JSON' });
	fireEvent.change(headers, { target: { value: '{"X-Fast":true}' } });
	expect(fields.getByRole('button', { name: '保存' })).toBeDisabled();
	expect(fields.getByRole('alert')).toHaveTextContent('字符串');
	fireEvent.change(headers, { target: { value: '{"X-Fast":"true"}' } });
	const saved = await save(user);
	expect(saved.providers.Vendor.models[0]).toMatchObject({
		fastMode: { mode: 'custom', headers: { 'X-Fast': 'true' } },
	});
});

test('fast_mode aliases round-trip without adding a duplicate fastMode and can be removed', async () => {
	const { user, fields, initial } = await openEditor(
		{ mode: 'speed' },
		undefined,
		'fast_mode'
	);
	expect(
		fields.getByRole('button', { name: 'Fast 模式' })
	).not.toHaveTextContent('不开启');
	let saved = await save(user);
	expect(saved.providers.Vendor.models[0]).toHaveProperty('fast_mode', {
		mode: 'speed',
	});
	expect(saved.providers.Vendor.models[0]).not.toHaveProperty('fastMode');
	expect(saved.providers.Vendor.modelOverrides).toEqual(
		initial.providers.Vendor.modelOverrides
	);
	await waitFor(() =>
		expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
	);
	await user.click(screen.getByRole('button', { name: /Model A/ }));
	await selectMode(user, '不开启');
	await user.click(screen.getByRole('button', { name: '保存' }));
	await waitFor(() =>
		expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
	);
	saved = lastSaved()!;
	expect(saved.providers.Vendor.models[0]).not.toHaveProperty('fast_mode');
	expect(saved.providers.Vendor.models[0]).not.toHaveProperty('fastMode');
	expect(saved.providers.Vendor.modelOverrides).toEqual(
		initial.providers.Vendor.modelOverrides
	);
});

describe('Fast draft validation', () => {
	test.each(['{', '[]', 'null', 'true', '1', '"text"'])(
		'rejects non-object params %s',
		(params) => {
			expect(
				validateFastMode({ ...fastModeDraft({ mode: 'custom' }), params }).error
			).toBeTruthy();
		}
	);
	test.each(['{', '[]', 'null', '{"X":1}', '{"X":null}', '{"X":{}}'])(
		'rejects invalid headers %s',
		(headers) => {
			expect(
				validateFastMode({ ...fastModeDraft({ mode: 'priority' }), headers })
					.error
			).toBeTruthy();
		}
	);
	test('requires a non-blank alternate ID and ignores incomplete drafts when disabled', () => {
		const draft = {
			...fastModeDraft({ mode: 'model' }),
			model: '  ',
			params: '{',
		};
		expect(validateFastMode(draft).error).toContain('模型 ID');
		expect(validateFastMode({ ...draft, enabled: false })).toEqual({});
	});
	test('does not infer a Fast capability or model ID from provider names', () => {
		expect(fastModeDraft(undefined, 'MiniMax-highspeed')).toEqual({
			enabled: false,
			mode: 'custom',
			model: '',
			params: '',
			headers: '',
		});
	});
	test('custom params and headers must not both be empty objects', () => {
		expect(
			validateFastMode({
				...fastModeDraft({ mode: 'custom' }),
				params: '{}',
				headers: '{}',
			}).error
		).toContain('非空');
	});
	test('Codex responses defaults to priority without automatically enabling Fast', () => {
		expect(fastModeDraft(undefined, 'openai_codex_responses')).toMatchObject({
			enabled: false,
			mode: 'priority',
		});
	});
	test.each([
		'openai_completions',
		'openai_responses',
		'openai_codex_responses',
	])('Ultra Fast defaults to service_tier: ultrafast for %s', (kind) => {
		expect(fastModeDraft(undefined, kind, 'ultra_fast')).toMatchObject({
			enabled: false,
			mode: 'ultrafast',
		});
	});
	test.each(['fastMode', 'fast_mode', 'model'])(
		'rejects app-only or identity parameter %s',
		(key) => {
			expect(
				validateFastMode({
					...fastModeDraft({ mode: 'custom' }),
					params: JSON.stringify({ [key]: 'value' }),
				}).error
			).toBeTruthy();
		}
	);
	test.each([
		{ '': 'value' },
		{ 'Bad Header': 'value' },
		{ 'Bad:Header': 'value' },
		{ 'X-Fast': 'value\r\nInjected: true' },
		{ 'X-Fast': 'value\n' },
		{ 'X-Fast': 'value\u0000' },
		{ 'X-Fast': 'value\u007f' },
	])('rejects invalid HTTP header %j', (headers) => {
		expect(
			validateFastMode({
				...fastModeDraft({ mode: 'priority' }),
				headers: JSON.stringify(headers),
			}).error
		).toContain('请求头');
	});
});

async function openOrch() {
	const user = userEvent.setup();
	const original = config();
	mockCommand('agent_session', () => ({ config: original }), 'get_app_config');
	mockCommand('agent_session', () => ({ success: true }), 'save_app_config');
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);
	expect(await screen.findByRole('tab', { name: '模型' })).toHaveAttribute(
		'aria-selected',
		'true'
	);
	await user.click(screen.getByRole('tab', { name: '编排器' }));
	const fields = within(
		await screen.findByRole('tabpanel', { name: '编排器' })
	);
	await user.click(await fields.findByRole('button', { name: '浏览' }));
	const choose = async (name: string, label: string | RegExp) => {
		await user.click(fields.getByRole('button', { name }));
		await user.click(await screen.findByRole('menuitemradio', { name: label }));
	};
	return { user, original, fields, choose };
}

test('one configuration binds four roles independently and preserves provider data', async () => {
	const { user, original, fields, choose } = await openOrch();
	expect(fields.getByRole('button', { name: '保存' })).toBeDisabled();
	await choose('模型提供商', 'Vendor');
	await choose('角色模型', 'Model A');
	await user.click(
		fields.getByRole('button', { name: '为未配置角色使用此模型' })
	);
	await user.click(fields.getByRole('button', { name: '推理' }));
	await choose('推理等级', 'High');
	await user.click(fields.getByRole('button', { name: '浏览' }));
	await choose('角色模型', 'model-b');
	await choose('添加备用模型', /Model A/);
	await user.click(screen.getByRole('tab', { name: '模型' }));
	expect(screen.queryByRole('button', { name: '角色模型' })).toBeNull();
	await user.click(screen.getByRole('tab', { name: '编排器' }));
	expect(fields.getByRole('button', { name: '角色模型' })).toHaveTextContent(
		'model-b'
	);
	for (const label of [
		'审查',
		'全局设置',
		'选模策略',
		'上下文策略',
		'终止策略',
		'最大循环次数',
		'自动核验',
		'考虑缓存成本',
		'运行限制',
		'任务预算',
		'角色费用上限',
	])
		expect(fields.queryByText(label, { exact: false })).toBeNull();
	expect(fields.queryAllByRole('spinbutton')).toHaveLength(0);
	const saved = await save(user);
	expect(saved.providers).toEqual(original.providers);
	expect(saved).toMatchObject({
		orch: {
			roles: {
				browse: {
					target: { provider: 'Vendor', model: 'model-b' },
					tools: 'read_only',
					fallbacks: [{ provider: 'Vendor', model: 'model-a' }],
				},
				reasoning: { effort: 'high' },
				execution: { tools: 'session' },
				dispatch: { tools: 'none' },
			},
		},
	});
	await user.click(screen.getByRole('button', { name: '浏览' }));
	await user.click(screen.getByRole('button', { name: '浏览' }));
	expect(screen.getByRole('button', { name: '角色模型' })).toHaveTextContent(
		'model-b'
	);
	expect(Object.keys(saved.orch)).toEqual(['roles']);
	expect(Object.keys(saved.orch.roles)).toEqual([
		'browse',
		'reasoning',
		'execution',
		'dispatch',
	]);
	expect(Object.keys(saved.orch.roles.execution).sort()).toEqual([
		'target',
		'tools',
	]);
}, 15000);

test('an incomplete role map can be repaired without dropping the saved roles', async () => {
	const user = userEvent.setup();
	const original = config();
	const orch = {
		roles: {
			execution: {
				target: { provider: 'Vendor', model: 'model-a' },
				context_window: 64000,
				max_output_tokens: 2000,
				tools: 'session',
				timeout_seconds: 90,
				retries: 0,
				cost_limit_usd: 5,
			},
			perspective: {
				target: { provider: 'Vendor', model: 'model-a' },
				tools: 'read_only',
			},
		},
		strategy: 'balanced',
		dynamic: true,
		shared_context: true,
		shared_workspace: true,
		cache_aware: true,
		compression: 'relevant',
		max_iterations: 42,
		budget_usd: 5,
		auto_validate: true,
		recovery: true,
		delegation: false,
		termination: 'on_completion',
	};
	mockCommand(
		'agent_session',
		() => ({ config: { ...original, orch } }),
		'get_app_config'
	);
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);
	await user.click(await screen.findByRole('tab', { name: '编排器' }));
	const dialog = within(
		await screen.findByRole('tabpanel', { name: '编排器' })
	);
	expect(dialog.getByRole('button', { name: '保存' })).toBeDisabled();
	await user.click(dialog.getByRole('button', { name: '执行' }));
	expect(dialog.queryByRole('button', { name: '运行限制' })).toBeNull();
	expect(dialog.getByRole('button', { name: '角色模型' })).toHaveTextContent(
		'Model A'
	);
	await user.click(
		dialog.getByRole('button', { name: '为未配置角色使用此模型' })
	);
	expect(dialog.getByRole('button', { name: '保存' })).toBeEnabled();
	mockCommand('agent_session', () => ({ success: true }), 'save_app_config');
	const saved = await save(user);
	expect(Object.keys(saved.orch)).toEqual(['roles']);
	expect(saved.orch.roles).not.toHaveProperty('perspective');
	expect(saved.orch.roles.execution).toEqual({
		target: { provider: 'Vendor', model: 'model-a' },
		tools: 'session',
	});
});

test('only the dispatch role can opt into independent delegation with session tools', async () => {
	const { user, fields, choose } = await openOrch();
	await choose('模型提供商', 'Vendor');
	await choose('角色模型', 'Model A');
	await user.click(
		fields.getByRole('button', { name: '为未配置角色使用此模型' })
	);
	expect(fields.queryByRole('switch', { name: '允许独立委派' })).toBeNull();
	await user.click(fields.getByRole('button', { name: '调度' }));
	const toggle = fields.getByRole('switch', { name: '允许独立委派' });
	expect(toggle).toBeDisabled();
	await choose('工具权限', '跟随会话');
	await user.click(toggle);
	await choose('工具权限', '只读');
	expect(toggle).not.toBeChecked();
	expect(toggle).toBeDisabled();
	await choose('工具权限', '跟随会话');
	await user.click(toggle);
	expect(await save(user)).toHaveProperty('orch.delegation', true);
});

test('saving an orchestrator draft leaves other controls active and preserves edits made during the save', async () => {
	const { user, fields, choose } = await openOrch();
	await choose('模型提供商', 'Vendor');
	await choose('角色模型', 'Model A');
	await user.click(
		fields.getByRole('button', { name: '为未配置角色使用此模型' })
	);
	await user.click(fields.getByRole('button', { name: '调度' }));
	await choose('工具权限', '跟随会话');
	const toggle = fields.getByRole('switch', { name: '允许独立委派' });
	const pending = deferred<{ revision: string }>();
	mockCommand('agent_session', () => pending.promise, 'save_app_config');
	const submit = fields.getByRole('button', { name: '保存' });
	await user.click(submit);
	expect(toggle).toBeEnabled();
	await user.click(toggle);
	expect(toggle).toBeChecked();
	await act(async () => pending.resolve({ revision: 'v2' }));
	expect(toggle).toBeChecked();
	expect(submit).toBeEnabled();
});
