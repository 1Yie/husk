import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, test, vi } from 'vitest';
import { toast, useToastDetails } from '@/lib/toast';
import { Toaster } from '../notch-toaster';

afterEach(() => {
	act(() => {
		toast.dismiss();
		useToastDetails.setState({ current: null });
	});
});

test('short notifications float at the top center and replace the active title', () => {
	const { container } = render(<Toaster />);
	act(() => {
		toast.info('正在处理');
	});
	expect(
		container.querySelector('.nt-top-center.nt-floating [role=status]')
	).toBeInTheDocument();
	act(() => {
		toast.success('已保存');
	});
	expect(screen.getByLabelText('已保存')).toBeInTheDocument();
	expect(container.querySelectorAll('.nt-shell')).toHaveLength(1);
});

test('a multiline report stays compact with its full contents available on demand', async () => {
	const user = userEvent.setup();
	const report = '检查完成\n' + '检查记录\n'.repeat(20);
	render(<Toaster />);
	act(() => {
		toast.info(report);
	});
	expect(screen.getByLabelText('检查完成')).toBeInTheDocument();
	expect(screen.getByRole('status')).not.toHaveTextContent('检查记录');
	await user.click(screen.getByRole('button', { name: '查看' }));
	const dialog = screen.getByRole('dialog', { name: '检查完成' });
	const frame = dialog.querySelector('[data-scroll-shadow="both"]');
	expect(frame?.textContent).toBe(report);
	expect(frame).not.toContainElement(
		screen.getByRole('button', { name: 'Close' })
	);
	await user.click(screen.getByRole('button', { name: 'Close' }));
	expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
});

test('both actions remain accessible alongside long descriptions', async () => {
	const user = userEvent.setup();
	const save = vi.fn();
	render(<Toaster />);
	act(() => {
		toast.success('产物已生成', {
			description: 'long-file-name'.repeat(200),
			action: { label: '打开', onClick: vi.fn() },
			cancel: { label: '另存为', onClick: save },
		});
	});
	await user.click(screen.getByRole('button', { name: '查看' }));
	expect(screen.getByRole('button', { name: '打开' })).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: '另存为' }));
	expect(save).toHaveBeenCalledOnce();
});

test('a single action stays on the notch', async () => {
	const user = userEvent.setup();
	const open = vi.fn();
	render(<Toaster />);
	act(() => {
		toast.error('后台任务失败', {
			action: { label: '查看任务', onClick: open },
		});
	});
	await user.click(screen.getByRole('button', { name: '查看任务' }));
	expect(open).toHaveBeenCalledOnce();
});

test.each(['info', 'success', 'warning', 'error'] as const)(
	'%s always has a visible dismiss button',
	async (kind) => {
		const user = userEvent.setup();
		render(<Toaster />);
		act(() => {
			toast[kind]('测试消息');
		});
		const dismiss = screen.getByRole('button', {
			name: 'Dismiss notification',
		});
		await waitFor(() => expect(dismiss).toBeVisible());
		await user.click(dismiss);
	}
);
