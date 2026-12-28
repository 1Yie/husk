import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { KvRow } from '@/components/ui/kv-list';
import { Switch } from '@/components/ui/switch';
import { ItemRow, SettingRow } from '../item-list';

test('a switch uses its row title as a native label and toggles once per action', async () => {
	const user = userEvent.setup();
	const change = vi.fn();
	render(
		<SettingRow icon={null} title="监控面板" description="显示监控面板">
			<Switch onCheckedChange={change} />
		</SettingRow>
	);
	const toggle = screen.getByRole('switch', { name: '监控面板' });
	expect(toggle).toHaveAccessibleDescription('显示监控面板');
	await user.click(screen.getByText('监控面板'));
	expect(toggle).toBeChecked();
	await user.click(toggle);
	expect(toggle).not.toBeChecked();
	toggle.focus();
	await user.keyboard(' ');
	expect(change.mock.calls).toEqual([[true], [false], [true]]);
});

test('row labels respect disabled switches and preserve the existing control', async () => {
	const user = userEvent.setup();
	const change = vi.fn();
	const row = (disabled: boolean) => (
		<SettingRow icon={null} title="平滑移动">
			<Switch id="smooth" disabled={disabled} onCheckedChange={change} />
		</SettingRow>
	);
	const { rerender } = render(row(true));
	const toggle = screen.getByRole('switch', { name: '平滑移动' });
	expect(toggle.id).toBe('smooth');
	await user.click(screen.getByText('平滑移动'));
	expect(change).not.toHaveBeenCalled();
	rerender(row(false));
	await user.click(screen.getByText('平滑移动'));
	expect(toggle).toBeChecked();
	expect(change).toHaveBeenCalledTimes(1);
});

test('a row with more than one action keeps its title inert', async () => {
	const user = userEvent.setup();
	const change = vi.fn();
	render(
		<SettingRow icon={null} title="多项操作">
			<Switch aria-label="启用" onCheckedChange={change} />
			<button onClick={change}>配置</button>
		</SettingRow>
	);
	await user.click(screen.getByText('多项操作'));
	expect(change).not.toHaveBeenCalled();
});

test('list and key-value row labels toggle only their own switch', async () => {
	const user = userEvent.setup();
	render(
		<>
			<ItemRow icon={null} title="启用记忆" actions={<Switch />} />
			<KvRow label="允许独立委派">
				<Switch />
			</KvRow>
		</>
	);
	const memory = screen.getByRole('switch', { name: '启用记忆' });
	const delegation = screen.getByRole('switch', { name: '允许独立委派' });
	await user.click(screen.getByText('启用记忆'));
	expect(memory).toBeChecked();
	expect(delegation).not.toBeChecked();
	await user.click(screen.getByText('允许独立委派'));
	expect(memory).toBeChecked();
	expect(delegation).toBeChecked();
});
