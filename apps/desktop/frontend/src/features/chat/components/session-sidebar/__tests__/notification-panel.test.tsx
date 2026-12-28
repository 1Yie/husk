import { afterEach, test, expect, vi } from 'vitest';
import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { NotificationPanel } from '../notification-panel';
import {
	clearAll,
	markRead,
	notify,
	notificationsNow,
	setSessionTitles,
} from '@/lib/notifications';

afterEach(() => {
	clearAll();
	setSessionTitles([]);
});
test('filter, navigate without eager reads, remove a single row and clear', async () => {
	const user = userEvent.setup();
	const onOpen = vi.fn();
	setSessionTitles([{ root: '/a', sessions: [{ id: 1, title: '检查依赖' }] }]);
	const request = notify({
		root: '/a',
		session: 1,
		title: '等待确认',
		kind: 'attention',
	});
	markRead(request.id);
	notify({ root: '/b', session: 1, title: '后台任务失败', kind: 'error' });
	render(
		<NotificationPanel
			projects={[{ root: '/a', name: '项目 A' }]}
			onOpen={onOpen}
		/>
	);
	expect(screen.getByText('项目 A')).toBeVisible();
	await user.click(screen.getByRole('button', { name: /待处理/ }));
	expect(screen.queryByText('后台任务失败')).toBeNull();
	await user.click(screen.getByRole('button', { name: /^未读/ }));
	expect(screen.queryByText('等待确认')).toBeNull();
	await user.click(screen.getByText('后台任务失败'));
	expect(onOpen).toHaveBeenCalledWith('/b', 1);
	expect(notificationsNow()[0].read).toBe(false);
	await user.click(screen.getByRole('button', { name: /移除通知/ }));
	expect(notificationsNow()).toHaveLength(1);
	await user.click(screen.getByText('清空'));
	expect(screen.getByText('暂无通知')).toBeVisible();
});

test('empty filters are distinct and the last dismissal resets the inbox', async () => {
	const user = userEvent.setup();
	render(<NotificationPanel projects={[]} onOpen={vi.fn()} />);
	expect(screen.getByRole('status')).toHaveTextContent('暂无通知');
	expect(screen.queryByRole('button')).toBeNull();
	act(() => {
		notify({ root: '/a', session: 1, title: '本轮已完成', kind: 'turn' });
	});
	await user.click(screen.getByRole('button', { name: /待处理/ }));
	expect(screen.getByRole('status')).toHaveTextContent('暂无待处理事项');
	await user.click(screen.getByRole('button', { name: /^未读/ }));
	await user.click(screen.getByText('全部已读'));
	expect(screen.getByRole('status')).toHaveTextContent('通知已全部读完');
	act(() => clearAll());
	expect(screen.getByRole('status')).toHaveTextContent('暂无通知');
	act(() => {
		notify({ root: '/a', session: 2, title: '等待确认', kind: 'attention' });
	});
	expect(
		screen.getByRole('button', { name: /^全部/, pressed: true })
	).toHaveAttribute('aria-pressed', 'true');
});
