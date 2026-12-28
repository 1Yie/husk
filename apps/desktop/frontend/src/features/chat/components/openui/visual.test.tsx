import {
	render,
	screen,
	fireEvent,
	within,
	cleanup,
} from '@testing-library/react';
import { afterEach, expect, test } from 'vitest';
import { catalog, parseCard, copyAnswer, toSource } from './protocol';
import { OpenUIFence } from './fence';
const example = 'root = Bars("每月收入", [["一月", 120], ["二月", -80]], "元")';
afterEach(() => {
	cleanup();
	delete document.documentElement.dataset.replyDisplay;
});
test('keeps only complete rows during generation, accepts the final unit and preserves markdown for copy', () => {
	const partial = example.slice(0, example.indexOf('80') + 1);
	expect(parseCard(partial, true)?.rows).toEqual([['一月', 120]]);
	expect(parseCard(partial)).toBeNull();
	const card = parseCard(example)!;
	expect(parseCard(toSource(card))).toEqual(card);
	const response = ['总结', '', '```openui', example, '```', '', '后续'].join(
		'\n'
	);
	const copied = copyAnswer(response);
	expect(copied).toContain('数值（元）');
	expect(copied).toContain('| 二月 | -80 |');
	expect(copied).not.toContain('root =');
	expect(copyAnswer('````md\n' + response + '\n````')).toContain(example);
});
test('disallows expressions, tools, mismatched shapes and oversized data', () => {
	for (const code of [
		'root = Query("read")',
		'root = Bars("title", [["x",call()]])',
		example + '\na = Mutation("delete")',
		'root = Metrics("m", [[{},"ok"]])',
		'root = Table("t", [["x","y"],[1]])',
		'root = Trend("trend", [["x",1e500]])',
		'root = Steps("steps", ' + JSON.stringify(Array(13).fill(['x', 'y'])) + ')',
		example + ' '.repeat(32768),
	])
		expect(parseCard(code)).toBeNull();
});
test('renders a chart from persisted source and switches to sortable data', async () => {
	render(<OpenUIFence code={example} language="openui" isIncomplete={false} />);
	const card = await screen.findByRole(
		'region',
		{ name: '每月收入' },
		{ timeout: 5000 }
	);
	fireEvent.click(within(card).getByText('数据'));
	fireEvent.click(within(card).getByText('数值（元）'));
	expect(within(card).getAllByRole('row')[1].textContent).toContain('二月');
	fireEvent.click(within(card).getByText('图表'));
	expect(within(card).getByText('-80 元')).toBeTruthy();
});
test('shows fallback text in Markdown mode or for malformed source', () => {
	document.documentElement.dataset.replyDisplay = 'markdown';
	const { rerender } = render(
		<OpenUIFence code={example} language="openui" isIncomplete={false} />
	);
	expect(screen.getByText(/数值（元）/)).toBeTruthy();
	rerender(
		<OpenUIFence
			code={'root = Mutation("no")'}
			language="openui"
			isIncomplete={false}
		/>
	);
	const details = screen.getByText(/Mutation/).closest('details');
	expect(details?.open).toBe(false);
	fireEvent.click(screen.getByText(/查看原文/));
	expect(details?.open).toBe(true);
});

test('groups only small Share slices and keeps original data for copy and replay', async () => {
	const code =
		'root = Share("上下文占用分布",[["对话",26],["工具定义",10584],["固定契约与各类指令",1944],["实时状态",1177],["工作区",1081],["工具结果",1291],["工具调用",108],["记忆召回",56]],"tok","发送前估算")';
	render(<OpenUIFence code={code} language="openui" isIncomplete={false} />);
	const region = within(
		await screen.findByRole('region', { name: '上下文占用分布' })
	);
	expect(region.getByText('其他（3 项）')).toBeTruthy();
	expect(region.getByText('190')).toBeTruthy();
	fireEvent.click(region.getByText('数据'));
	expect(region.getByText('对话')).toBeTruthy();
	expect(region.getByText('记忆召回')).toBeTruthy();
	const copied = copyAnswer(['```openui', code, '```'].join('\n'));
	expect(copied).toContain('| 对话 | 26 |');
	expect(copied).toContain('来源：发送前估算');
	expect(copied).not.toContain('其他（');
});

test('falls back to raw table values without deriving misleading rates', () => {
	const code = 'root = Share("分布",[["A",-1],["B",1]],"kg")';
	render(<OpenUIFence code={code} language="openui" isIncomplete={false} />);
	expect(screen.getByText('-1')).toBeTruthy();
	expect(screen.queryByText('占比')).toBeNull();
	expect(copyAnswer(['```openui', code, '```'].join('\n'))).toContain(
		'| A | -1 |'
	);
	for (const rows of [
		'[["A",{}]]',
		'[["A",1],["B"]]',
		'[["A",call()]]',
		JSON.stringify(Array(51).fill(['A', 1])),
	]) {
		expect(parseCard(`root = Share("x",${rows})`, false, true)).toBeNull();
	}
});

test('paired changes use the original baseline and keep source and methodology across copy and replay', async () => {
	const code =
		'root = Compare("耗时", [["本地",80,45],["远程",0,30]], "秒", "run.log", "三次中位数")';
	const response = '```openui\n' + code + '\n```';
	const copied = copyAnswer(response);
	expect(copied).toContain('| 本地 | 80 | 45 | -43.8% |');
	expect(copied).toContain('| 远程 | 0 | 30 | — |');
	expect(copied).toContain('来源：run.log');
	expect(copied).toContain('三次中位数');
	expect(copied).toContain('基准为零');
	render(<OpenUIFence code={code} language="openui" isIncomplete={false} />);
	const region = await screen.findByRole('region', { name: '耗时' });
	expect(within(region).getByText('-43.8%')).toBeTruthy();
	expect(within(region).getByText(/基准为零/)).toBeTruthy();
	fireEvent.click(within(region).getByText('数据'));
	expect(within(region).getByText('之前（秒）')).toBeTruthy();
	expect(within(region).getByText('来源：run.log')).toBeTruthy();
});

test('streaming skips partial rows even with brackets in quoted labels', () => {
	const partial = 'root = Compare("耗时", [["a",5,2],["b]x",4,1';
	expect(parseCard(partial, true)?.rows).toEqual([['a', 5, 2]]);
	expect(parseCard(partial + ']], "s", "incomplete', true)?.rows).toHaveLength(
		2
	);
	expect(parseCard('root = Compare("耗时", [["a",-1,2]])')).toBeNull();
	expect(parseCard('root = Compare("耗时", [["a",1]])')).toBeNull();
});

test.each(Object.entries(catalog))(
	'accepts the host example for %s and preserves it on replay',
	async (kind, spec) => {
		const code =
			'root = ' +
			kind +
			'(' +
			spec.example.map((arg) => JSON.stringify(arg)).join(',') +
			')';
		const card = parseCard(code)!;
		expect(card?.kind).toBe(kind);
		expect(parseCard(toSource(card))).toEqual(card);
		render(<OpenUIFence code={code} language="openui" isIncomplete={false} />);
		expect(
			await screen.findByRole('region', { name: card.title })
		).toBeTruthy();
	}
);
test('preserves completed metadata during streaming and in Markdown mode', () => {
	const code = 'root = Compare("耗时", [["本地",0,2]], "秒", "log", "样本")';
	expect(parseCard(code.slice(0, -3), true)).toMatchObject({
		unit: '秒',
		source: 'log',
		note: '',
	});
	document.documentElement.dataset.replyDisplay = 'markdown';
	render(<OpenUIFence code={code} language="openui" isIncomplete={false} />);
	expect(screen.getByText(/基准为零/)).toBeTruthy();
	expect(screen.getByText('来源：log')).toBeTruthy();
	expect(screen.getByText('样本')).toBeTruthy();
});

test.each(['', ...Object.keys(catalog)])(
	'uses a silent skeleton while waiting for %s data and clears it on interruption',
	(kind) => {
		const code = 'root = ' + kind + '(';
		const { rerender } = render(
			<OpenUIFence code={code} language="openui" isIncomplete />
		);
		const skeleton = screen.getByRole('status', { name: '正在加载可视化内容' });
		expect(skeleton.textContent).toBe('');
		expect(skeleton.getAttribute('aria-busy')).toBe('true');
		rerender(
			<OpenUIFence code={code} language="openui" isIncomplete={false} />
		);
		expect(screen.queryByRole('status')).toBeNull();
	}
);

test('plots only complete compositions and preserves rates in copied and sortable data', async () => {
	const code = 'root = Share("容量",[["文件",6],["缓存",2]],"GB")';
	expect(parseCard(code.slice(0, -2), true)).toBeNull();
	expect(copyAnswer(['```openui', code, '```'].join('\n'))).toContain(
		'| 文件 | 6 | 75% |'
	);
	render(<OpenUIFence code={code} language="openui" isIncomplete={false} />);
	const region = await screen.findByRole('region', { name: '容量' });
	expect(within(region).getByText('8 GB')).toBeTruthy();
	fireEvent.click(within(region).getByText('数据'));
	expect(within(region).getByText('25%')).toBeTruthy();
});
test('keeps overachievement and rejects misleading input', async () => {
	for (const code of [
		'Share("x",[["a",0],["b",0]])',
		'Share("x",[["a",-1],["b",3]])',
		'Targets("x",[["a",1,0]])',
		'Targets("x",[["a",-1,1]])',
		'Timeline("x",[["","",""]])',
		'Options("x",[["a","b","c"]])',
	])
		expect(parseCard('root = ' + code)).toBeNull();
	render(
		<OpenUIFence
			code={'root = Targets("销量",[["东区",12,10]])'}
			language="openui"
			isIncomplete={false}
		/>
	);
	expect(await screen.findByText('120%')).toBeTruthy();
});

test('copying a two-card Office report preserves the narrative, sources and order', () => {
	const block = (kind: 'Trend' | 'Share') => {
		const args = catalog[kind].example.map((arg) => JSON.stringify(arg));
		return [
			'```openui',
			'root = ' + kind + '(' + args.join(',') + ')',
			'```',
		].join('\n');
	};
	const report = [
		'季度结论',
		block('Trend'),
		'三月渠道构成',
		block('Share'),
		'缺少二月渠道数据',
	].join('\n\n');
	const copied = copyAnswer(report);
	expect(copied).not.toContain('```openui');
	expect(copied).toMatch(
		/季度结论[\s\S]*Sales!Q1[\s\S]*三月渠道构成[\s\S]*58.8%[\s\S]*Sales!March[\s\S]*缺少二月渠道数据/
	);
});
