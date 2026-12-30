import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { renderWithProviders } from '@/test/render';
import { mockCommand } from '@/test/tauri';
import { SessionSidebar } from '../index';

const officeProject = {
	root: '/office',
	name: '工作',
	last_opened: 0,
	current: true,
	office: true,
	sessions: [
		{
			id: 1,
			title: '季度报告',
			preview: '',
			updated_at: 100,
			active: true,
			running: false,
			pinned: false,
			pinned_global: false,
			archived: false,
		},
	],
};

test('office sidebar opens binary docs via open_path and exposes linked roots', async () => {
	const user = userEvent.setup();
	const nowSec = Math.floor(Date.now() / 1000);
	const opened: string[] = [];
	mockCommand(
		'agent_session',
		() => [{ path: 'q1/Report.DOCX', name: 'Report.DOCX', mtime: nowSec }],
		'recent_artifacts'
	);
	mockCommand(
		'agent_session',
		(args) => {
			const payload = args?.payload as { path?: string } | undefined;
			if (payload?.path) opened.push(payload.path);
			return { success: true };
		},
		'open_path'
	);
	mockCommand('agent_session', () => [], 'linked_roots');

	const onNew = vi.fn();
	renderWithProviders(
		<SessionSidebar
			projects={[officeProject]}
			activeId={1}
			onNew={onNew}
			onOpenSession={vi.fn()}
			onSwitchMode={vi.fn()}
			onOpenAutomations={vi.fn()}
			onOpenPlugins={vi.fn()}
		/>
	);

	// Primary nav exposes 新对话 in office mode while hiding build-mode entries.
	await user.click(screen.getByRole('button', { name: '新对话' }));
	expect(onNew).toHaveBeenCalledOnce();
	expect(
		screen.queryByRole('button', { name: '自动任务' })
	).not.toBeInTheDocument();
	expect(
		screen.queryByRole('button', { name: '插件' })
	).not.toBeInTheDocument();

	// Office 会话 keeps its 45% cap while animating closed so it never jumps,
	// and reopens to its inner content height rather than the collapsed 0px.
	const sessionsToggle = screen.getByRole('button', { name: '会话' });
	const scroller = screen.getByTestId('sidebar-office-scroll');
	const sessionsWrap = scroller.parentElement!;
	const innerList = scroller.firstElementChild as HTMLElement;
	Object.defineProperty(sessionsWrap, 'scrollHeight', {
		configurable: true,
		value: 0,
	});
	vi.spyOn(innerList, 'getBoundingClientRect').mockReturnValue({
		height: 180,
		width: 240,
		top: 0,
		left: 0,
		bottom: 180,
		right: 240,
		x: 0,
		y: 0,
		toJSON: () => ({}),
	});
	expect(sessionsToggle).toHaveAttribute('aria-expanded', 'true');
	expect(sessionsWrap).toHaveClass('max-h-[45%]');
	await user.click(sessionsToggle);
	expect(sessionsToggle).toHaveAttribute('aria-expanded', 'false');
	expect(sessionsWrap).toHaveClass('max-h-[45%]');
	expect(sessionsWrap).toHaveAttribute('aria-hidden', 'true');
	expect(sessionsWrap.style.height).toBe('0px');
	await user.click(sessionsToggle);
	expect(sessionsToggle).toHaveAttribute('aria-expanded', 'true');
	expect(sessionsWrap.style.height).toBe('180px');

	// Artifacts section header collapses and re-expands smoothly.
	const artifactsToggle = screen.getByRole('button', { name: '产物' });
	expect(artifactsToggle).toHaveAttribute('aria-expanded', 'true');
	await user.click(artifactsToggle);
	expect(artifactsToggle).toHaveAttribute('aria-expanded', 'false');
	expect(
		screen.getByTestId('sidebar-artifacts-scroll').parentElement
	).toHaveAttribute('aria-hidden', 'true');
	await user.click(artifactsToggle);
	expect(artifactsToggle).toHaveAttribute('aria-expanded', 'true');

	// Linked workspace trigger is available in office mode.
	await user.click(screen.getByRole('button', { name: '关联工作区' }));
	expect(await screen.findByText(/关联工作区/)).toBeInTheDocument();
	await user.keyboard('{Escape}');

	// Expand the DOC bucket under today's group and click the external open button.
	const docGroup = await screen.findByText('DOC');
	await user.click(docGroup);
	const openBtn = await screen.findByRole('button', { name: '打开' });
	await user.click(openBtn);
	await waitFor(() => expect(opened).toEqual(['q1/Report.DOCX']));

	// Clicking the binary .DOCX row itself also opens via system app.
	await user.click(screen.getByText('Report.DOCX'));
	await waitFor(() =>
		expect(opened).toEqual(['q1/Report.DOCX', 'q1/Report.DOCX'])
	);
});

test('office artifact tree keeps extensionless files out of PDF/DOC and starts newly arrived buckets collapsed', async () => {
	const nowSec = Math.floor(Date.now() / 1000);
	let files = [
		{ path: 'report.docx', name: 'report.docx', mtime: nowSec },
		{ path: 'pdf', name: 'pdf', mtime: nowSec },
	];
	mockCommand('agent_session', () => files, 'recent_artifacts');

	const { rerender } = renderWithProviders(
		<SessionSidebar
			projects={[officeProject]}
			activeId={1}
			onNew={vi.fn()}
			onOpenSession={vi.fn()}
			onSwitchMode={vi.fn()}
		/>
	);

	// Extensionless file named `pdf` must classify under 其他, not PDF.
	expect(await screen.findByText('DOC')).toBeInTheDocument();
	expect(screen.getByText('其他')).toBeInTheDocument();
	expect(screen.queryByText('PDF')).not.toBeInTheDocument();

	// A newly produced PPTX arrives later: its bucket must stay collapsed by default.
	files = [
		...files,
		{ path: 'deck.pptx', name: 'deck.pptx', mtime: nowSec + 10 },
	];
	rerender(
		<SessionSidebar
			projects={[
				{
					...officeProject,
					sessions: [{ ...officeProject.sessions[0], updated_at: 200 }],
				},
			]}
			activeId={1}
			onNew={vi.fn()}
			onOpenSession={vi.fn()}
			onSwitchMode={vi.fn()}
		/>
	);
	expect(await screen.findByText('PPT')).toBeInTheDocument();
	expect(screen.queryByText('deck.pptx')).not.toBeInTheDocument();

	// Session action button stays in the tab order (opacity-0 instead of invisible)
	// so keyboard users can reach it.
	const moreBtn = screen.getByRole('button', { name: '会话操作' });
	expect(moreBtn).not.toHaveClass('invisible');
	expect(moreBtn).toHaveClass('opacity-0');
});
