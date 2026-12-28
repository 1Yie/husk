import { createRoot } from 'react-dom/client';
import { useState } from 'react';
import '../../src/index.css';
import { TooltipProvider } from '@/components/ui/tooltip';
import { MemoStreamdown } from '@/features/chat/components/chat-stream/markdown-stream';
import { SessionDock } from '@/features/chat/components/dock';
import { ChatStream } from '@/features/chat/components/chat-stream';
import { ToolChips } from '@/features/chat/components/tool-chips';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { viewFromHistory } from '@/features/chat/hooks/view-from-history';
import type { ChatMessage } from '@/types';

// One long agentic turn deliberately exceeds the cross-turn mount budget.
// Five interleaved reasoning/tool phases share a disclosure between prose
// blocks. Keep over 300 steps after grouping to exercise virtualization.
const history: ChatMessage[] = [
	{ role: 'user', content: '检查长会话的混排滚动' },
];
for (let i = 0; i < 500; i++) {
	// Separate the next standalone thought from the preceding tool group.
	if (i > 0 && i % 5 === 0)
		history.push({ role: 'assistant', content: `第 ${i} 步检查完成。` });
	history.push({
		role: 'assistant',
		reasoning:
			`Reasoning phase ${i}: inspect the diff and check the boundary cases. `.repeat(
				5
			),
		content:
			i % 5 === 0
				? `第 ${i} 步，先检查变更，再验证边界情况。\n\n${'普通文本说明 '.repeat(25)}`
				: '',
		tool_calls: [
			{
				id: `tool-${i}`,
				type: 'function',
				function: {
					name: 'bash',
					arguments: JSON.stringify({
						command: `cargo test -p example-${i} --lib`,
					}),
				},
			},
		],
	});
	history.push({
		role: 'tool',
		tool_call_id: `tool-${i}`,
		content: `tool phase ${i}\n${'test unit ... ok\n'.repeat(15)}`,
	});
}
history.push({
	role: 'assistant',
	content: '检查完成。\n\n```ts\nconst ready = true;\n```\n',
});
const ordinaryHistory: ChatMessage[] = Array.from({ length: 72 }, (_, i) => [
	{ role: 'user' as const, content: `User turn ${i}` },
	{
		role: 'assistant' as const,
		content: `Answer ${i}. ${'A settled response with enough scroll travel. '.repeat(35)}`,
	},
]).flat();
const params = new URLSearchParams(location.search);
const view = params.has('stream')
	? applyEvents(emptyView(), [
			{ UserPrompt: '检查流式回答' },
			{ StateChanged: 'Reasoning' },
			{ TextDelta: { text: '正在输出正文。', parent: null } },
		])
	: viewFromHistory(params.has('turns') ? ordinaryHistory : history, null, 0);
const paging = params.has('paging');
// The first message of a page may be an answer or part of a long tool run.
// Prepend the older items separately, preserving references like the store.
const page = params.get('paging');
const messages = page === 'mixed' ? history : ordinaryHistory;
const start = page === 'mixed' ? 44 : page ? 43 : 4;
const slice = messages.slice(start, page ? start + 80 : 24);
// Lots of short lines: a length estimate can end above the viewport even
// though the reader is in the middle of the actual answer.
if (page === 'long')
	slice[0] = {
		role: 'assistant',
		content: 'Answer 21.\n\n' + '短段落。\n\n'.repeat(32),
	};
const recent = {
	...viewFromHistory(slice, null, start),
	historyStart: start,
};
const complete = {
	...recent,
	items: [
		...viewFromHistory(messages.slice(0, start), null, 0).items,
		...recent.items,
	],
	historyStart: 0,
};
function Fixture() {
	const [loaded, setLoaded] = useState(false);
	const [session, setSession] = useState(0);
	return (
		<TooltipProvider>
			<div
				style={{
					height: '100vh',
					width: '100vw',
					display: 'flex',
					flexDirection: 'column',
					position: 'relative',
				}}
			>
				<button
					data-testid="switch-session"
					style={{ position: 'absolute', right: 0, zIndex: 10 }}
					onClick={() => setSession((s) => s + 1)}
				>
					Switch session
				</button>
				<ChatStream
					key={session}
					view={paging ? (loaded ? complete : recent) : view}
					hasMore={paging && !loaded}
					onLoadOlder={async () => {
						await new Promise<void>((resolve) =>
							window.addEventListener('release-page', () => resolve(), {
								once: true,
							})
						);
						setLoaded(true);
						return true;
					}}
					sessionKey={`/scroll:regression-${session}`}
					bottomPad={32}
					suppressPills
				/>
			</div>
		</TooltipProvider>
	);
}
function TableFixture() {
	const rows = Array.from(
		{ length: 30 },
		(_, i) => `| Runtime ${i} | 1.2.3 | ${'WideColumn'.repeat(7)} | Available |`
	);
	return (
		<div style={{ width: 420, margin: 24 }}>
			<MemoStreamdown
				surface="answer"
				text={[
					'| Tool | Version | Location | Status |',
					'|---|---|---|---|',
					...rows,
					'',
					'| A | B |',
					'|---|---|',
					'| 1 | 2 |',
				].join('\n')}
			/>
		</div>
	);
}

// A single expanded tool round can outgrow the step virtualization window.
function DockFixture() {
	const [open, setOpen] = useState(false);
	const [rows] = useState(() =>
		Array.from({ length: 32 }, (_, i) => ({
			id: String(i),
			label: 'bash',
			chip: `echo step-${i}`,
			status: 'done' as const,
			detail: [`step-${i}\n${'output\n'.repeat(50)}`],
		}))
	);
	return (
		<TooltipProvider>
			<div className="flex h-screen">
				<div data-output-list="" className="min-w-0 flex-1 overflow-auto">
					<ToolChips rows={rows} />
				</div>
				<button onClick={() => setOpen(!open)}>Toggle</button>
				<SessionDock changes={[]} artifacts={[]} open={open} />
			</div>
		</TooltipProvider>
	);
}

function CodeFixture() {
	const lines = ['const x = 1;', `const y = "${'abc'.repeat(70)}";`];
	return (
		<TooltipProvider>
			<div style={{ width: 360, margin: 24 }}>
				<MemoStreamdown
					surface="answer"
					text={['~~~ts', ...lines, '~~~'].join('\n')}
				/>
				<ToolChips
					rows={[
						{
							id: 'read',
							label: 'smart_read',
							chip: 'sample.ts',
							status: 'done',
							detail: lines.map((line, i) => `${i + 1} │ ${line}`),
						},
					]}
				/>
			</div>
		</TooltipProvider>
	);
}

createRoot(document.getElementById('root')!).render(
	params.has('dock') ? (
		<DockFixture />
	) : params.has('code') ? (
		<CodeFixture />
	) : params.has('table') ? (
		<TableFixture />
	) : (
		<Fixture />
	)
);
