import { fireEvent, screen } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { emptyView, type StreamItem } from '@/features/chat/hooks/stream-view';
import { renderWithProviders } from '@/test/render';
import * as activity from '../../tool-chips/tool-activity';
import { ChatStream } from '../index';

const tool = (id: number) => ({
	kind: 'tool' as const,
	name: 'smart_read',
	args: `file-${id}.ts`,
	callId: `call-${id}`,
	content: `output ${id}`,
});
const thought = (text: string, done = false) => ({
	kind: 'thinking' as const,
	text,
	done,
});
const turn = (items: StreamItem[], streaming = true) => (
	<ChatStream
		sessionKey="activity:1"
		view={{ ...emptyView(), items, streaming }}
	/>
);

test('a thinking delta skips completed phases and a tool update skips its siblings', () => {
	const actions = vi.spyOn(activity, 'toolAction');
	const rows = [tool(0), thought('settled', true), tool(1), tool(2)];
	const { rerender } = renderWithProviders(turn([...rows, thought('start')]));
	expect(actions).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole('button', { expanded: false }));
	expect(actions).toHaveBeenCalledTimes(3);
	expect(screen.queryByText(/查看更早/)).toBeNull();
	actions.mockClear();
	rerender(turn([...rows, thought('start and continue')]));
	expect(screen.getAllByText('start and continue')).toHaveLength(2);
	expect(actions).not.toHaveBeenCalled();

	const updated = { ...tool(2), content: 'new result' };
	rerender(
		turn([...rows.slice(0, -1), updated, thought('start and continue')])
	);
	expect(actions).toHaveBeenCalledTimes(1);
	expect(actions.mock.calls[0][0].callId).toBe('call-2');
	const changed = screen.getByText('file-2.ts').closest('button')!;
	fireEvent.click(changed);
	expect(changed.parentElement).toHaveTextContent('new result');
});

test('one click reveals all mixed records in order and preserves open rows across updates and reopens', () => {
	const rows = Array.from({ length: 38 }, (_, i) => [
		thought(`trace ${i}`, true),
		tool(i),
	]).flat();
	const { rerender } = renderWithProviders(turn(rows));
	const summary = screen.getByRole('button', { expanded: false });
	expect(screen.queryByText('file-0.ts')).toBeNull();
	fireEvent.click(summary);
	expect(screen.queryByText(/查看更早/)).toBeNull();
	expect(
		screen
			.getAllByText(/^(trace \d+|file-\d+\.ts)$/)
			.map((el) => el.textContent)
	).toEqual(rows.map((row) => (row.kind === 'thinking' ? row.text : row.args)));
	const row = screen.getByText('file-6.ts').closest('button')!;
	const trace = screen.getByText('trace 6').closest('button')!;
	expect(row).toHaveAttribute('aria-expanded', 'false');
	fireEvent.click(row);
	expect(row.parentElement).toHaveTextContent('output 6');
	fireEvent.click(trace);
	rerender(turn([...rows, thought('latest')]));
	expect(screen.getByText('file-6.ts').closest('button')).toBe(row);
	expect(row).toHaveAttribute('aria-expanded', 'true');
	expect(trace).toHaveAttribute('aria-expanded', 'true');
	fireEvent.click(summary);
	fireEvent.click(summary);
	expect(screen.getByText('file-6.ts').closest('button')).toHaveAttribute(
		'aria-expanded',
		'true'
	);
	expect(
		screen.getByRole('button', { expanded: true, name: /思考过程/ })
	).toBeInTheDocument();
	expect(screen.queryByText(/查看更早/)).toBeNull();
	expect(
		screen.getAllByText(/^file-\d+\.ts$/).map((el) => el.textContent)
	).toEqual(Array.from({ length: 38 }, (_, i) => tool(i).args));
});

test('a long tools phase shows completed calls alongside pending nested approvals and active calls', () => {
	const items: StreamItem[] = [
		{ ...tool(101), name: 'batch_execute' },
		{ ...tool(102), parent: 'call-101', approval: { requestId: 5 } },
		{ ...tool(103), content: undefined, queued: true },
		{ ...tool(104), content: undefined },
		...Array.from({ length: 40 }, (_, i) => tool(i)),
	];
	renderWithProviders(turn(items));
	fireEvent.click(screen.getByRole('button', { expanded: false }));
	expect(screen.getByText('待批准')).toBeInTheDocument();
	expect(screen.getByText('file-102.ts')).toBeInTheDocument();
	expect(screen.getByText('file-103.ts')).toBeInTheDocument();
	expect(screen.getByText('file-104.ts')).toBeInTheDocument();
	expect(screen.queryByText(/查看更早/)).toBeNull();
	expect(screen.getByText('file-0.ts')).toBeInTheDocument();
	expect(screen.getAllByText('file-102.ts')).toHaveLength(1);
});

test('replayed tool lists show every call on first expansion', () => {
	const rows = Array.from({ length: 65 }, (_, i) => tool(i));
	renderWithProviders(turn(rows, false));
	fireEvent.click(screen.getByRole('button', { expanded: false }));
	expect(
		screen.getAllByText(/^file-\d+\.ts$/).map((el) => el.textContent)
	).toEqual(rows.map((row) => row.args));
});
