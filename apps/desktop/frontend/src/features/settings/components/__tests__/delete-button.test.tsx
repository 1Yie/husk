import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { DeleteButton } from '../delete-button';
import { renderWithProviders } from '@/test/render';

test('a row delete asks in a dialog and runs only on confirm', async () => {
	const user = userEvent.setup();
	const onConfirm = vi.fn();
	renderWithProviders(
		<DeleteButton
			confirmTitle="删除技能"
			confirmDescription="确定要删除技能「a」吗？"
			onConfirm={onConfirm}
		/>
	);
	await user.click(screen.getByRole('button', { name: '删除' }));
	const dialog = await screen.findByRole('dialog');
	expect(dialog).toHaveTextContent('删除技能');
	expect(dialog).toHaveTextContent('确定要删除技能「a」吗？');
	await user.click(screen.getByRole('button', { name: '取消' }));
	expect(onConfirm).not.toHaveBeenCalled();
	expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

	await user.click(screen.getByRole('button', { name: '删除' }));
	await user.click(await screen.findByRole('button', { name: '删除' }));
	expect(onConfirm).toHaveBeenCalledTimes(1);
	expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
});

test('the text variant titles the dialog with its label and custom confirm text', async () => {
	const user = userEvent.setup();
	const onConfirm = vi.fn();
	renderWithProviders(
		<DeleteButton
			variant="text"
			label="全部清空"
			confirmLabel="全部清空"
			onConfirm={onConfirm}
		/>
	);
	await user.click(screen.getByRole('button', { name: '全部清空' }));
	expect(
		await screen.findByRole('heading', { name: '全部清空' })
	).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: '全部清空' }));
	expect(onConfirm).toHaveBeenCalledTimes(1);
});

test('inside an open dialog, DeleteButton confirms in a popover instead of stacking a second dialog', async () => {
	const user = userEvent.setup();
	const onConfirm = vi.fn();
	renderWithProviders(
		<Dialog defaultOpen>
			<DialogContent aria-describedby={undefined}>
				<DialogTitle>编辑提供商</DialogTitle>
				<DeleteButton
					variant="text"
					label="删除提供商"
					confirmDescription="确定要删除提供商吗？"
					onConfirm={onConfirm}
				/>
			</DialogContent>
		</Dialog>
	);
	expect(document.querySelectorAll('.dialog-content')).toHaveLength(1);
	await user.click(screen.getByRole('button', { name: '删除提供商' }));
	// Still only one modal dialog: the confirmation lives in a popover.
	expect(document.querySelectorAll('.dialog-content')).toHaveLength(1);
	expect(document.querySelector('[data-confirm-popover]')).toBeInTheDocument();
	expect(screen.getByText('确定要删除提供商吗？')).toBeInTheDocument();
	await user.click(screen.getByRole('button', { name: '删除' }));
	expect(onConfirm).toHaveBeenCalledTimes(1);
});
