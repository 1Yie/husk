// OPENUI_REPLAY=/path/to/responses.jsonl npm run eval:openui
// Each line is {user, answer, expected, contains?}. Render locally without
// real workspace data, a provider, navigation or outbound actions.
import { readFileSync } from 'node:fs';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup, render, waitFor } from '@testing-library/react';
import { z } from 'zod/v4';
import { MemoStreamdown } from '../chat-stream/markdown-stream';
import { emptyView } from '../../hooks/stream-view';
import { OpenUISession } from './session';

const selectors = {
	plain: '',
	table: 'table',
	trend: '.hui-trend',
	bars: '.hui-bars',
	share: '.hui-share',
	compare: '.hui-compare',
	targets: '.hui-targets',
	timeline: '.hui-timeline',
	options: '.hui-options',
	interactive: '.hui-adaptive .hui-content',
	input: '.hui-content input',
	chart: '.hui-content svg',
};
const scenario = z.object({
	user: z.string().min(1),
	answer: z.string().min(1).max(100000),
	expected: z.enum(Object.keys(selectors) as (keyof typeof selectors)[]),
	contains: z.array(z.string()).optional(),
});
const sales = '|月份|收入（元）|\n|---|---|\n|1月|200|\n|2月|300|\n|3月|500|';
const local = [
	{
		user: '一加一等于几？',
		answer: '等于 2。',
		expected: 'plain',
		contains: ['2'],
	},
	{ user: '分析收入趋势', answer: sales, expected: 'trend', contains: ['500'] },
	{ user: '请把这张表格画成趋势图', answer: sales, expected: 'trend' },
	{ user: '不需要趋势图，列出每月数据', answer: sales, expected: 'table' },
	{
		user: '只要表格，列出收入',
		answer: sales,
		expected: 'table',
		contains: ['200', '300', '500'],
	},
	{
		user: '找出缺少的月份',
		answer: sales.replace('2月', '5月'),
		expected: 'table',
	},
	{
		user: '比较优化前后的延迟',
		answer: '|模块|之前(ms)|之后(ms)|\n|---|---|---|\n|API|90|45|\n|UI|60|40|',
		expected: 'compare',
		contains: ['-50%'],
	},
	{
		user: '看渠道占比',
		answer: '|渠道|占比|\n|---|---|\n|直接|20%|\n|搜索|80%|',
		expected: 'share',
		contains: ['搜索', '80%'],
	},
	{
		user: '帮我做个按人数计算订阅费用的试算器',
		answer:
			'```openui-lang\nroot = Stack([Input("n","人数","number",{},$n),TextContent("费用 " + ($n * 12))])\n$n = "2"\n```',
		expected: 'input',
		contains: ['费用 24'],
	},
	{
		user: '查看最近工具调用次数',
		answer:
			'```openui-lang\nroot = Stack([TextContent("最近调用 " + @Count(activity.rows))])\nactivity = Query("session_activity",{},{rows:[]})\n```',
		expected: 'interactive',
		contains: ['最近调用 1'],
	},
];
const file = process.env.OPENUI_REPLAY;
const cases = z
	.array(scenario)
	.min(1)
	.parse(
		file
			? readFileSync(file, 'utf8')
					.trim()
					.split(/\r?\n/)
					.map((line) => JSON.parse(line))
			: local
	);
afterEach(() => {
	cleanup();
	localStorage.clear();
});
test.each(cases)(
	'replay %# → $expected',
	async ({ user, answer, expected, contains }) => {
		const send = vi.fn(async () => {});
		const view = emptyView();
		view.items = [
			{ kind: 'user', text: user },
			{ kind: 'tool', name: 'sample', args: '{}', ok: true },
			{ kind: 'assistant', text: answer, streaming: false },
		];
		const { container } = render(
			<OpenUISession.Provider
				value={{ key: 'offline', view: () => view, send }}
			>
				<MemoStreamdown surface="answer" visualAnswers text={answer} />
			</OpenUISession.Provider>
		);
		await waitFor(
			() => {
				expect(
					container.querySelector('.hui-skeleton,[aria-busy="true"]')
				).toBeNull();
				expect(container.querySelector('.hui-errors,.hui-review')).toBeNull();
				expect(container.textContent?.trim()).toBeTruthy();
				if (expected === 'plain' || expected === 'table')
					expect(
						container.querySelector('.hui-adaptive,.husk-visual')
					).toBeNull();
				if (expected === 'plain')
					expect(container.querySelector('table')).toBeNull();
				else expect(container.querySelector(selectors[expected])).toBeTruthy();
				for (const text of contains ?? [])
					expect(container.textContent).toContain(text);
			},
			{ timeout: 8000 }
		);
		expect(send).not.toHaveBeenCalled();
	},
	12000
);
