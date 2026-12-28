import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test } from 'vitest';
import { ModelPane } from '../index';
import { renderWithProviders } from '@/test/render';
import { deferred, mockCommand, tauri } from '@/test/tauri';

const providers = {
	alpha: {
		kind: 'anthropic',
		base_url: 'https://example.invalid/alpha',
		api_key: '••••',
		models: [],
	},
	beta: {
		kind: 'openai_responses',
		base_url: 'https://example.invalid/beta',
		api_key: '••••',
		models: [],
	},
	gamma: {
		kind: 'gemini',
		base_url: 'https://example.invalid/gamma',
		api_key: 'env:TEST_KEY',
		models: [],
	},
};

function lastSaved() {
	const payload = tauri.invoke.mock.calls
		.filter(([, args]) => args?.op === 'save_app_config')
		.at(-1)?.[1]?.payload as { config: unknown; revision: string } | undefined;
	return payload?.config;
}

test('the chain follows providers and adding, reordering and removing preserve the rest of the config', async () => {
	const user = userEvent.setup();
	const pending = deferred<{ success: boolean; revision: string }>();
	mockCommand(
		'agent_session',
		() => ({
			revision: 'v1',
			config: {
				providers,
				active_provider: 'gamma',
				fallback_chain: ['alpha', 'beta'],
			},
		}),
		'get_app_config'
	);
	mockCommand('agent_session', () => pending.promise, 'save_app_config');
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);

	const card = await screen.findByRole('region', { name: '模型降级链' });
	await within(card).findByRole('button', { name: '下移 alpha' });
	expect(
		card.compareDocumentPosition(screen.getByText('模型提供商')) &
			Node.DOCUMENT_POSITION_PRECEDING
	).toBeTruthy();
	const beta = within(card).getByRole('button', { name: '移除 beta' });
	await user.click(within(card).getByRole('button', { name: '下移 alpha' }));
	expect(lastSaved()).toMatchObject({
		fallback_chain: ['beta', 'alpha'],
		active_provider: 'gamma',
		providers,
	});
	expect(
		within(card).getByRole('button', { name: '添加备用提供商' })
	).toBeEnabled();
	expect(within(card).getByRole('button', { name: '移除 beta' })).toBe(beta);
	expect(beta).toBeEnabled();
	expect(screen.getByRole('button', { name: '添加 API' })).toBeEnabled();
	expect(within(card).queryByText('保存中…')).toBeNull();
	const names = () =>
		within(card)
			.getAllByRole('listitem')
			.map((row) => row.querySelector('[title]')?.textContent);
	expect(names()).toEqual(['beta', 'alpha']);
	await act(async () => pending.resolve({ success: true, revision: 'v2' }));
	expect(names()).toEqual(['beta', 'alpha']);
	expect(
		within(card).getByRole('button', { name: '上移 beta' })
	).toBeDisabled();
	expect(
		within(card).getByRole('button', { name: '下移 alpha' })
	).toBeDisabled();

	mockCommand(
		'agent_session',
		() => ({ success: true, revision: 'v3' }),
		'save_app_config'
	);
	await user.click(within(card).getByRole('button', { name: '移除 beta' }));
	await waitFor(() => expect(names()).toEqual(['alpha']));
	expect(lastSaved()).toMatchObject({ fallback_chain: ['alpha'], providers });

	await user.click(
		within(card).getByRole('button', { name: '添加备用提供商' })
	);
	expect(
		screen.queryByRole('menuitemradio', { name: 'alpha' })
	).not.toBeInTheDocument();
	await user.click(await screen.findByRole('menuitemradio', { name: 'gamma' }));
	await waitFor(() => expect(names()).toEqual(['alpha', 'gamma']));
	expect(
		tauri.invoke.mock.calls
			.filter(([, args]) => args?.op === 'save_app_config')
			.map(([, args]) => (args?.payload as { revision: string }).revision)
	).toEqual(['v1', 'v2', 'v3']);
	expect(lastSaved()).toMatchObject({
		fallback_chain: ['alpha', 'gamma'],
		active_provider: 'gamma',
		providers,
	});
});

test('a failed reorder keeps the saved order and retries using the existing camelCase config key', async () => {
	const user = userEvent.setup();
	mockCommand(
		'agent_session',
		() => ({
			config: { providers, fallbackChain: ['missing', 'beta'] },
		}),
		'get_app_config'
	);
	mockCommand(
		'agent_session',
		() => Promise.reject(new Error('write failed')),
		'save_app_config'
	);
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);

	const card = await screen.findByRole('region', { name: '模型降级链' });
	expect(await within(card).findByText('提供商已不存在')).toBeInTheDocument();
	await user.click(within(card).getByRole('button', { name: '上移 beta' }));
	await waitFor(() =>
		expect(
			within(card).getByRole('button', { name: '上移 beta' })
		).toBeEnabled()
	);
	expect(
		within(card).getByRole('button', { name: '上移 missing' })
	).toBeDisabled();

	mockCommand('agent_session', () => ({ success: true }), 'save_app_config');
	await user.click(within(card).getByRole('button', { name: '上移 beta' }));
	await waitFor(() =>
		expect(
			within(card).getByRole('button', { name: '上移 beta' })
		).toBeDisabled()
	);
	expect(lastSaved()).toMatchObject({
		fallbackChain: ['beta', 'missing'],
		providers,
	});
	expect(lastSaved()).not.toHaveProperty('fallback_chain');
});

test('rapid chain edits stay visible while writes advance one revision at a time', async () => {
	const user = userEvent.setup();
	const first = deferred<{ revision: string }>();
	const second = deferred<{ revision: string }>();
	const writes: unknown[] = [];
	mockCommand(
		'agent_session',
		() => ({
			revision: 'v1',
			config: { providers, fallback_chain: ['alpha', 'beta', 'gamma'] },
		}),
		'get_app_config'
	);
	mockCommand(
		'agent_session',
		(args) => {
			writes.push(args?.payload);
			return writes.length === 1 ? first.promise : second.promise;
		},
		'save_app_config'
	);
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);
	const order = () =>
		screen
			.getAllByRole('listitem')
			.map((row) => row.querySelector('[title]')?.textContent);
	await user.click(await screen.findByRole('button', { name: '下移 alpha' }));
	await user.click(screen.getByRole('button', { name: '移除 gamma' }));
	expect(order()).toEqual(['beta', 'alpha']);
	expect(writes).toHaveLength(1);
	await act(async () => first.resolve({ revision: 'v2' }));
	expect(order()).toEqual(['beta', 'alpha']);
	expect(writes[1]).toMatchObject({
		revision: 'v2',
		config: { providers, fallback_chain: ['beta', 'alpha'] },
	});
	await act(async () => second.reject(new Error('write failed')));
	expect(order()).toEqual(['beta', 'alpha', 'gamma']);
});

test('a provider rename waits for pending chain edits and passes the key-transfer hint only once', async () => {
	const user = userEvent.setup();
	const first = deferred<{ revision: string }>();
	const writes: unknown[] = [];
	mockCommand(
		'agent_session',
		() => ({
			revision: 'v1',
			config: { providers, fallback_chain: ['alpha', 'beta'] },
		}),
		'get_app_config'
	);
	mockCommand('agent_session', () => ({}), 'get_default_prefs');
	mockCommand(
		'agent_session',
		(args) => {
			writes.push(args?.payload);
			return writes.length === 1
				? first.promise
				: { revision: 'v' + (writes.length + 1) };
		},
		'save_app_config'
	);
	renderWithProviders(<ModelPane ov={null} reload={() => {}} />);
	await user.click(await screen.findByRole('button', { name: '下移 alpha' }));
	const card = screen.getByRole('region', { name: '模型降级链' });
	const beta = within(card).getByRole('button', { name: '移除 beta' });
	await user.click(screen.getAllByRole('button', { name: '编辑提供商' })[0]);
	const input = screen.getByPlaceholderText('openai / anthropic / …');
	await user.clear(input);
	await user.type(input, 'newname');
	await user.click(
		within(screen.getByRole('dialog')).getByRole('button', { name: '保存' })
	);
	expect(writes).toHaveLength(1);
	expect(beta).toBeEnabled();
	expect(within(card).queryByText('保存中…')).toBeNull();
	await act(async () => first.resolve({ revision: 'v2' }));
	expect(writes[1]).toMatchObject({
		revision: 'v2',
		config: {
			providers: { newname: { renamed_from: 'alpha' } },
			fallback_chain: ['beta', 'newname'],
		},
	});
	await user.click(await screen.findByRole('button', { name: '移除 beta' }));
	expect(writes[2]).toMatchObject({
		revision: 'v3',
		config: { fallback_chain: ['newname'] },
	});
	expect(writes[2]).not.toHaveProperty('config.providers.newname.renamed_from');
});

test('reopening models during a save reads the committed order, never a stale revision', async () => {
	const user = userEvent.setup();
	const pending = deferred<{ revision: string }>();
	let order = ['alpha', 'beta'];
	let reads = 0;
	mockCommand(
		'agent_session',
		() => {
			reads++;
			return {
				revision: 'v' + reads,
				config: { providers, fallback_chain: order },
			};
		},
		'get_app_config'
	);
	mockCommand(
		'agent_session',
		async () => {
			const result = await pending.promise;
			order = ['beta', 'alpha'];
			return result;
		},
		'save_app_config'
	);
	const mount = () =>
		renderWithProviders(<ModelPane ov={null} reload={() => {}} />);
	const first = mount();
	await user.click(await screen.findByRole('button', { name: '下移 alpha' }));
	first.unmount();
	mount();
	await act(async () => {});
	expect(reads).toBe(1);
	await act(async () => pending.resolve({ revision: 'v2' }));
	expect(
		await screen.findByRole('button', { name: '上移 beta' })
	).toBeDisabled();
	expect(reads).toBe(2);
});
