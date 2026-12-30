import { readFileSync } from 'node:fs';
import {
	render,
	screen,
	fireEvent,
	cleanup,
	waitFor,
} from '@testing-library/react';
import { vi, expect, test, afterEach } from 'vitest';
import { MemoStreamdown } from '../chat-stream/markdown-stream';
import { OpenUISession, sessionTools, type UISession } from './session';
import { emptyView } from '../../hooks/stream-view';
import { copyAnswer, parseCard } from './protocol';
import { WorkspaceNavigationContext } from '@/lib/workspace-navigation';
const view = emptyView();
const session: UISession = {
	key: 'test:1',
	view: () => view,
	send: vi.fn(async () => {}),
};
const openWeb = vi.fn();
const wrap = (code: string, lang = 'openui-lang') =>
	['```' + lang, code, '```'].join('\n');
function show(code: string, lang = 'openui-lang', animating = false) {
	return (
		<OpenUISession.Provider value={session}>
			<WorkspaceNavigationContext.Provider
				value={{ openWeb, root: '/ws', linked: [], openFile: vi.fn() }}
			>
				<MemoStreamdown
					text={animating ? wrap(code, lang).slice(0, -4) : wrap(code, lang)}
					surface="answer"
					visualAnswers
					animating={animating}
				/>
			</WorkspaceNavigationContext.Provider>
		</OpenUISession.Provider>
	);
}
afterEach(() => {
	cleanup();
	localStorage.clear();
	view.items = [];
	delete document.documentElement.dataset.replyDisplay;
});
const estimate = `root = Stack([choice,preview])
$qty = "3"
choice = Form("estimate",Buttons([Button("Discuss estimate",@ToAssistant("Discuss this estimate","Seats: " + $qty))]),[FormControl("Seats",Input("seats","1","number",{required:true,min:1},$qty))])
preview = TextContent("Monthly total: " + ($qty * 12),"large-heavy")`;
test('real answer stream mounts interactive form, updates and restores state and reviews before sending', async () => {
	const { unmount } = render(show(estimate));
	const input = await screen.findByPlaceholderText('1', {}, { timeout: 9000 });
	await screen.findByText('Monthly total: 36');
	fireEvent.change(input, { target: { value: '5' } });
	await screen.findByText('Monthly total: 60');
	unmount();
	render(show(estimate));
	await screen.findByText('Monthly total: 60');
	fireEvent.click(screen.getByText('Discuss estimate'));
	expect(session.send).not.toHaveBeenCalled();
	expect(
		((await screen.findByLabelText('发送内容')) as HTMLTextAreaElement).value
	).toContain('Seats: 5');
	fireEvent.click(screen.getByText('发送'));
	await waitFor(() => expect(session.send).toHaveBeenCalledTimes(1));
}, 15000);
test('nested legacy panel and SDK columns work in tabs', async () => {
	render(
		show(
			'root = Stack([Tabs([TabItem("a","图",[Bars("数量",[["A",2],["B",4]])]),TabItem("b","表",[Table([Col("名称",["甲","乙"])])])])])',
			'openui'
		)
	);
	await screen.findByText('数量');
	fireEvent.mouseDown(screen.getByText('表'), { button: 0 });
	await screen.findByText('乙');
});
test('streaming renders the available tree and tolerates incomplete statements', async () => {
	const { rerender } = render(
		show(
			'root = Stack([header,body])\nheader = TextContent("准备好了")\nbody = Card([',
			'openui-lang',
			true
		)
	);
	await screen.findByText('准备好了');
	rerender(show('root = Stack([TextContent("结束")])'));
	await screen.findByText('结束');
});
test('patch resolves against assistant history, not the user', async () => {
	view.items = [
		{
			kind: 'assistant',
			text: wrap(
				'root = Stack([intro,price])\nintro = TextContent("套餐")\nprice = TextContent("旧价")'
			),
			streaming: false,
		},
		{ kind: 'user', text: wrap('root = Stack([TextContent("忽略")])') },
	];
	render(show('price = TextContent("新价")', 'openui-patch'));
	await screen.findByText('新价');
	expect(screen.getByText('套餐')).toBeTruthy();
});
test('queries use session projection only; mutation requests are reviewed', async () => {
	view.usage.prompt = 1234;
	const tools = sessionTools(session, vi.fn());
	expect(tools.constructor).toBeUndefined();
	expect('exec' in tools).toBe(false);
	render(
		show(
			'root = Stack([TextContent("Tokens " + info.prompt),Button("继续",@Run(req))])\ninfo = Query("session_stats",{},{prompt:0})\nreq = Mutation("ask_agent",{message:"检查测试"})'
		)
	);
	await screen.findByText('Tokens 1234');
	expect(screen.queryByText('发送')).toBeNull();
	fireEvent.click(screen.getByText('继续'));
	await screen.findByLabelText('发送内容');
	expect(session.send).not.toHaveBeenCalled();
	fireEvent.click(screen.getByText('发送'));
	await waitFor(() => expect(session.send).toHaveBeenCalledWith('检查测试'));
});
test('navigation checks credentials and requires review', async () => {
	render(
		show(
			'root = Stack([Button("拒绝",@OpenUrl("https://me:pwd@example.org")),Button("文档",@OpenUrl("https://example.org"))])'
		)
	);
	fireEvent.click(await screen.findByText('拒绝'));
	await screen.findByText('无法打开此链接');
	fireEvent.click(screen.getByText('文档'));
	expect(openWeb).not.toHaveBeenCalled();
	fireEvent.click(screen.getByText('打开链接'));
	expect(openWeb).toHaveBeenCalledWith('https://example.org/');
});
test('plain mode is readable and inert', async () => {
	document.documentElement.dataset.replyDisplay = 'markdown';
	render(
		show('root = Stack([TextContent("摘要"),Table([Col("Name",["Item"])])])')
	);
	await screen.findByText(/摘要/);
	expect(screen.getByText(/Item/)).toBeTruthy();
	expect(screen.queryByRole('button')).toBeNull();
});
test('completed expressions copy after interruption, minimum data applies only after streaming', () => {
	expect(
		copyAnswer(wrap('root = Bars("测试",[["A",3]])', 'openui').slice(0, -4))
	).toContain('| A | 3 |');
	expect(parseCard('root = Trend("m",[["a",1]])')).toBeNull();
	expect(parseCard('root = Metrics("m",[["a",1]])')).toBeNull();
	expect(parseCard('root = Trend("m",[["a",1],', true)?.rows).toHaveLength(1);
});
test('avoids activating write tools through query or automatic history replay', async () => {
	render(
		show(
			'root = Stack([TextContent("静态标题")])\nq = Query("ask_agent",{message:"test"},{})'
		)
	);
	await screen.findByText('查询只能读取当前会话公开的数据');
	expect(screen.queryByRole('group', { name: '确认操作' })).toBeNull();
	expect(session.send).not.toHaveBeenCalled();
});
test('tools must be in the current session and the request is only proposed', async () => {
	const review = vi.fn(async () => {});
	const tools = sessionTools(session, review);
	await expect(
		tools.request_tool({ name: 'unknown', args: {} })
	).rejects.toThrow();
	expect(review).not.toHaveBeenCalled();
	const snapshot = {
		...emptyView(),
		contextBreakdown: {
			system: 0,
			tools: 0,
			user: 0,
			memory: 0,
			assistant: 0,
			reasoning: 0,
			tool_calls: 0,
			tool_results: 0,
			other: 0,
			tool_inspection: {
				sent: {
					read_file: { description: 'read file', parameters: {}, tokens: 10 },
				},
				deferred: [],
				omitted: {},
				external: 0,
			},
		},
	};
	const connected = sessionTools({ ...session, view: () => snapshot }, review);
	await connected.request_tool({
		name: 'read_file',
		args: { path: 'report.csv' },
	});
	expect(review).toHaveBeenCalledWith(expect.stringContaining('report.csv'));
	expect(session.send).not.toHaveBeenCalled();
});
test('shows incomplete references and a manual repair path', async () => {
	render(show('root = Stack([TextContent("可见"),missing])'));
	await screen.findByText(/缺少定义：missing/);
	fireEvent.click(screen.getByText('请求修复'));
	expect(
		((await screen.findByLabelText('发送内容')) as HTMLTextAreaElement).value
	).toContain('missing');
	expect(session.send).not.toHaveBeenCalled();
});
test('copies the default calculated view, skips nested examples and never runs tools', async () => {
	const { copyPrograms } = await import('./adaptive');
	const example = '\n\n````md\n' + wrap(estimate) + '\n````';
	const copied = copyPrograms(wrap(estimate) + example, session);
	expect(copied.split(example)[0]).toContain('Monthly total: 36');
	expect(copied.endsWith(example)).toBeTruthy();
	expect(session.send).not.toHaveBeenCalled();
});
test('applies local state actions without dispatching a prompt', async () => {
	render(
		show(
			'root = Stack([TextContent("值=" + $a),Button("加一",@Set($a,$a+1)),Button("重置",@Reset($a))])\n$a = 4'
		)
	);
	await screen.findByText('值=4');
	fireEvent.click(screen.getByText('加一'));
	await screen.findByText('值=5');
	fireEvent.click(screen.getByText('重置'));
	await screen.findByText('值=4');
	expect(session.send).not.toHaveBeenCalled();
});
test('sensitive drafts and other sessions never hydrate this session', async () => {
	const { programKey, hydrate, persist } = await import('./program');
	const key = programKey(session, estimate, 0, 0);
	persist(key, estimate, { field: 'draft' });
	expect(
		hydrate(programKey({ ...session, key: 'other' }, estimate, 0, 0), estimate)
	).toBeUndefined();
	const sensitive = 'root = Input("password")';
	const blocked = programKey(session, sensitive, 0, 0);
	persist(blocked, sensitive, { field: 'do not save' });
	expect(hydrate(blocked, sensitive)).toBeUndefined();
});
test('reset clears local edits and blocks generated password controls', async () => {
	const { rerender } = render(show(estimate));
	const input = await screen.findByPlaceholderText('1');
	fireEvent.change(input, { target: { value: '20' } });
	await screen.findByText('Monthly total: 240');
	fireEvent.click(screen.getByText('重置输入'));
	await screen.findByText('Monthly total: 36');
	rerender(show('root = Stack([Input("secret","提示","password")])'));
	await screen.findByText('请勿在对话中填写密码');
	expect(screen.queryByPlaceholderText('提示')).toBeNull();
});
test('all SDK components and all catalog entries are present in the shared runtime', async () => {
	const { library } = await import('./library');
	const { openuiLibrary, openuiChatLibrary } =
		await import('@openuidev/react-ui/genui-lib');
	const names = Object.keys({
		...openuiLibrary.components,
		...openuiChatLibrary.components,
	});
	expect(Object.keys(library.components)).toEqual(
		expect.arrayContaining(names)
	);
	expect(Object.keys(library.components)).toHaveLength(names.length + 10);
});

test('primary submissions validate, local actions and error correction stay available', async () => {
	render(
		show(
			estimate.replace(
				'Buttons([Button',
				'Buttons([Button("Restore",@Reset($qty)),Button'
			)
		)
	);
	const input = await screen.findByPlaceholderText('1');
	fireEvent.change(input, { target: { value: '' } });
	fireEvent.click(screen.getByText('Discuss estimate'));
	await screen.findByRole('alert');
	expect(screen.queryByLabelText('发送内容')).toBeNull();
	fireEvent.click(screen.getByText('Restore'));
	await screen.findByText('Monthly total: 36');
	fireEvent.change(input, { target: { value: '9' } });
	expect(screen.queryByRole('alert')).toBeNull();
	fireEvent.click(screen.getByText('Discuss estimate'));
	await screen.findByLabelText('发送内容');
	expect(session.send).not.toHaveBeenCalled();
});
test('streaming controls stay disabled and separate answers use distinct label targets', async () => {
	const pending =
		'root = Stack([FormControl("备注",TextArea("notes","填写备注",3)),Button("发送备注")])';
	const { rerender } = render(show(pending, 'openui-lang', true));
	const field = await screen.findByLabelText('备注');
	expect((field as HTMLTextAreaElement).disabled).toBe(true);
	expect((screen.getByText('发送备注') as HTMLButtonElement).disabled).toBe(
		true
	);
	rerender(
		<>
			{show(pending)}
			{show(pending)}
		</>
	);
	await waitFor(() => expect(screen.getAllByLabelText('备注')).toHaveLength(2));
	const [first, second] = screen.getAllByLabelText(
		'备注'
	) as HTMLTextAreaElement[];
	expect(first.id).not.toEqual(second.id);
	expect(first.disabled).toBe(false);
});
test('the live Husk palette reaches every chart theme and font shorthand', async () => {
	const { CHART_PALETTE_KEYS } =
		await import('@openuidev/react-components/theme');
	const { huskTheme } = await import('./theme');
	for (const key of CHART_PALETTE_KEYS)
		expect(huskTheme[key]).toContain('var(--husk-accent)');
	for (const key of [
		'textBodyDefault',
		'textHeadingMd',
		'textNumbersLgHeavy',
		'textLabelSm',
	] as const)
		expect(huskTheme[key]).toContain('var(--husk-ui-font)');
});

test('automatic visual answers keep the exact original table and obey display and user format', async () => {
	const text =
		'| 月份 | 销售额（元） |\n|---|---|\n|1月|1,200|\n|2月|950|\n|3月|1,500|';
	const answer = (animating: boolean, value = text) => (
		<OpenUISession.Provider value={session}>
			<MemoStreamdown
				surface="answer"
				visualAnswers
				animating={animating}
				text={value}
			/>
		</OpenUISession.Provider>
	);
	const { rerender } = render(answer(true));
	expect(screen.queryByText('图表')).toBeNull();
	rerender(answer(false));
	fireEvent.click(await screen.findByText('数据'));
	expect(screen.getByRole('table').textContent).toContain('1,200');
	expect(screen.getByLabelText('复制表格')).toBeTruthy();
	fireEvent.click(screen.getByText('图表'));
	document.documentElement.dataset.replyDisplay = 'markdown';
	await screen.findByRole('table');
	expect(screen.queryByText('图表')).toBeNull();
	view.items = [{ kind: 'user', text: '只要表格' }];
	delete document.documentElement.dataset.replyDisplay;
	rerender(answer(false, text + '\n'));
	await screen.findByRole('table');
	expect(screen.queryByText('图表')).toBeNull();
	view.items = [];
	rerender(answer(false, text.replace('1月', '[1月](https://example.org)')));
	await screen.findByRole('link');
});
test('session refresh preserves controls and never replays mutations', async () => {
	let emit = () => {};
	const unsubscribe = vi.fn();
	session.subscribe = (fn) => {
		emit = fn;
		return unsubscribe;
	};
	try {
		view.usage.prompt = 321;
		const { unmount } = render(
			show(
				'root = Stack([TextContent("Tokens " + info.prompt),Input("note","备注"),Button("申请",@Run(req))])\ninfo = Query("session_stats",{},{prompt:0})\nreq = Mutation("ask_agent",{message:"执行"})'
			)
		);
		await screen.findByText('Tokens 321');
		const input = screen.getByPlaceholderText('备注') as HTMLInputElement;
		fireEvent.change(input, { target: { value: '保留' } });
		view.usage.prompt = 765;
		emit();
		emit();
		await screen.findByText('Tokens 765', {}, { timeout: 2500 });
		fireEvent.click(screen.getByText('暂停自动更新'));
		view.usage.prompt = 999;
		fireEvent.click(screen.getByText('刷新数据'));
		await screen.findByText('Tokens 999');
		expect(input.value).toBe('保留');
		expect(screen.queryByLabelText('发送内容')).toBeNull();
		expect(session.send).not.toHaveBeenCalled();
		unmount();
		expect(unsubscribe).toHaveBeenCalled();
	} finally {
		delete session.subscribe;
	}
});
test('activity projection hides arguments and outputs and distinguishes incomplete calls', async () => {
	const tools = sessionTools(session, vi.fn());
	view.items = [
		{
			kind: 'tool',
			name: 'test',
			args: 'secret',
			content: 'private',
			ok: false,
			ts: 22,
			startedAt: 2,
		},
		{ kind: 'tool', name: 'read', args: 'private' },
	];
	expect(await tools.session_activity()).toEqual({
		rows: [
			{ name: 'read', state: 'interrupted' },
			{ name: 'test', state: 'failed', elapsedMs: 20 },
		],
	});
});
test('multiple patches inherit compatible edits across different Markdown block positions', async () => {
	const { resolveProgram, persist } = await import('./program');
	const first = resolveProgram(session, undefined, 4, estimate, false);
	persist(first.key, first.source, { $qty: '9' });
	const update = 'preview = TextContent("价格 " + ($qty * 2))';
	view.items = [
		{ kind: 'assistant', text: wrap(estimate), streaming: false },
		{ kind: 'assistant', text: wrap(update, 'openui-patch'), streaming: false },
	];
	const patch = 'preview = TextContent("费用 " + ($qty * 3))';
	expect(resolveProgram(session, undefined, 1, patch, true).inherited).toEqual({
		$qty: '9',
	});
	expect(
		resolveProgram(session, undefined, 1, '$qty = "4"', true).inherited
	).toBeUndefined();
	render(show(patch, 'openui-patch'));
	await screen.findByText('费用 27');
	fireEvent.click(screen.getByText('重置输入'));
	await screen.findByText('费用 9');
	cleanup();
	render(show(patch, 'openui-patch'));
	await screen.findByText('费用 9');
	expect(screen.queryByText('重置输入')).toBeNull();
});
test('only complete display literals are eligible for automatic repair', async () => {
	const { repair, migrate } = await import('./recovery');
	for (const s of [
		'Card([TextContent("未结束',
		'Button("点我",@Run(req))',
		'Query("session_stats",{},{}',
		'Mutation("ask_agent",{})',
		'Stack([Input("hidden")])',
		'Bars("t",[["A",2]',
	])
		expect(repair(s)).toBe(s);
	const code = 'Stack([TextContent("可恢复") ]';
	expect(repair(code)).toBe('root = ' + code + ')');
	render(show(code));
	await screen.findByText('可恢复');
	const old =
		'root = Form("f",Buttons([Button("确定")]),[Input("name"),Input("obsolete")])';
	const updated = old.replace(',Input("obsolete")', '');
	const name = { value: '已填写', componentType: 'Input' };
	expect(migrate(old, updated, { f: { name, obsolete: name } })).toEqual({
		f: { name },
	});
	expect(
		migrate(old, updated.replace('Input', 'TextArea'), { f: { name } })
	).toBeUndefined();
});

test('invalid pie and series lengths preserve all supplied values, including extra points', async () => {
	const { rerender } = render(show('root = PieChart(["甲","乙"],[2,-1])'));
	await screen.findByText('图表数据不匹配，已保留原始值');
	expect(screen.getByText('-1')).toBeTruthy();
	rerender(show('root = LineChart(["甲","乙"],[Series("收入",[3,8,19])])'));
	await screen.findByText('19');
	expect(screen.getByText('—')).toBeTruthy();
});
test('large SDK tables search all pages and reset the page when filtered', async () => {
	render(
		show(
			'root = Table([Col("名称",["甲","乙","丙","丁","戊","己","庚","辛","壬","癸","其他"])])'
		)
	);
	fireEvent.click(await screen.findByText('下一页'));
	await screen.findByText('其他');
	fireEvent.change(screen.getByLabelText('筛选数据'), {
		target: { value: '甲' },
	});
	await screen.findByText('甲');
	expect(screen.queryByText('其他')).toBeNull();
	expect(screen.getByText('上一页').hasAttribute('disabled')).toBe(true);
});
test('the browser gallery covers every currently renderable definition and legacy Slice is data only', async () => {
	const { scenes } = await import('../../../../../scripts/openui/scenes');
	const { library } = await import('./library');
	const { parser } = await import('./recovery');
	const used = new Set<string>();
	for (const scene of scenes) {
		const result = parser.parse('root = ' + scene);
		expect(result.meta.errors, scene).toHaveLength(0);
		for (const [, name] of scene.matchAll(/\b([A-Z]\w*)\(/g)) used.add(name);
	}
	expect(
		Object.keys(library.components).filter((name) => !used.has(name))
	).toEqual(['Slice']);
	const slice = parser.parse('root = Slice("云端",80)');
	expect(slice.root?.props).toMatchObject({ category: '云端', value: 80 });
});
test('time series with distinct units have independent axes and a shared source table', async () => {
	const text =
		'|月份|收入（元）|人数|\n|---|---|---|\n|1月|200|5|\n|2月|300|8|\n|3月|500|10|';
	render(<MemoStreamdown surface="answer" visualAnswers text={text} />);
	await screen.findByText('500 元');
	fireEvent.click(screen.getByText('人数'));
	expect(screen.getByText('10')).toBeTruthy();
	fireEvent.click(screen.getByText('数据'));
	expect(screen.getAllByRole('columnheader')).toHaveLength(3);
});
test('suggested follow-ups use reviewed Husk actions', async () => {
	render(show('root = FollowUpBlock([FollowUpItem("继续核对")])'));
	fireEvent.click(await screen.findByText('继续核对'));
	await screen.findByLabelText('发送内容');
	expect(session.send).not.toHaveBeenCalled();
});

test('tool proposals wait for review and the public activity query tracks the actual outcome', async () => {
	const { emptyView } = await import('../../hooks/stream-view');
	const local = emptyView();
	const call = {
		kind: 'tool' as const,
		name: 'sample',
		args: 'private',
		ok: undefined as boolean | undefined,
	};
	local.items = [call];
	local.turnOpen = true;
	const actions = vi.fn(async () => {});
	let emit = () => {};
	const code =
		'root = Stack([TextContent("状态 " + activity.rows.state),Button("请检查",@Run(req))])\nactivity = Query("session_activity",{},{rows:[]})\nreq = Mutation("ask_agent",{message:"检查结果"})';
	render(
		<OpenUISession.Provider
			value={{
				key: 'tools',
				view: () => local,
				send: actions,
				subscribe: (fn) => {
					emit = fn;
					return () => {};
				},
			}}
		>
			<MemoStreamdown surface="answer" visualAnswers text={wrap(code)} />
		</OpenUISession.Provider>
	);
	await screen.findByText(/状态 .*running/);
	expect(screen.queryByText(/private/)).toBeNull();
	call.ok = false;
	local.turnOpen = false;
	emit();
	await screen.findByText(/状态 .*failed/);
	fireEvent.click(screen.getByText('请检查'));
	await screen.findByLabelText('发送内容');
	expect(actions).not.toHaveBeenCalled();
	fireEvent.click(screen.getByText('发送'));
	await waitFor(() => expect(actions).toHaveBeenCalledWith('检查结果'));
	expect(screen.getByText(/状态 .*failed/)).toBeTruthy();
});

// Exercise the actual snippets injected by husk-host, including the follow-up patch.
function promptExample(name: string) {
	const source = readFileSync(
		'../../../crates/host/assets/openui/' + name + '.txt',
		'utf8'
	);
	const match = source.match(
		/\x60{3}(openui-lang|openui-patch)\n([\s\S]+?)\n\x60{3}/
	);
	if (!match) throw Error('Missing UI example: ' + name);
	return { code: match[2], lang: match[1] };
}
test('host estimate recalculates locally and accepts the rate patch', async () => {
	const { code } = promptExample('estimate');
	const { unmount } = render(show(code));
	await screen.findByText('Monthly USD 36');
	const input = screen.getByPlaceholderText('Seats');
	fireEvent.change(input, { target: { value: '5' } });
	await screen.findByText('Monthly USD 60');
	fireEvent.click(screen.getByText('Reset'));
	await screen.findByText('Monthly USD 36');
	expect(session.send).not.toHaveBeenCalled();
	unmount();
	view.items = [{ kind: 'assistant', text: wrap(code), streaming: false }];
	const patch = promptExample('patch');
	render(show(patch.code, patch.lang));
	await screen.findByText('Monthly USD 45');
});
test('host choice reviews the current selection before sending', async () => {
	render(show(promptExample('choice').code));
	fireEvent.keyDown(await screen.findByText('Monday'), { key: 'Enter' });
	fireEvent.click(await screen.findByText('Tuesday'));
	fireEvent.click(screen.getByText('Plan delivery'));
	expect(
		((await screen.findByLabelText('发送内容')) as HTMLTextAreaElement).value
	).toContain('Day: Tue');
	expect(session.send).not.toHaveBeenCalled();
});
test('host trend exposes underlying measurements', async () => {
	render(show(promptExample('trend').code));
	fireEvent.mouseDown(await screen.findByText('Values'), { button: 0 });
	await screen.findByText('45');
});
test.each([
	['compare', 'Local'],
	['session', 'Recent calls: 0'],
])('host %s example renders', async (name, text) => {
	render(show(promptExample(name).code));
	await screen.findByText(text);
});
test('host filter updates the count and table without a round trip', async () => {
	render(show(promptExample('filter').code));
	await screen.findByText('Rows: 2');
	fireEvent.click(screen.getByText('Open only'));
	await screen.findByText('Rows: 1');
	expect(screen.queryByText('Done')).toBeNull();
	fireEvent.click(screen.getByText('Show all'));
	await screen.findByText('Done');
	expect(session.send).not.toHaveBeenCalled();
});
