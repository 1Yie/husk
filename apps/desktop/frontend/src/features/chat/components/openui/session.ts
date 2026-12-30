import { createContext } from 'react';
import type { SessionView } from '../../hooks/stream-view';

export interface UISession {
	key: string;
	view: () => SessionView | undefined;
	subscribe?: (listener: () => void) => () => void;
	send: (message: string) => Promise<void>;
}
export const OpenUISession = createContext<UISession | null>(null);

export const projections = {
	session_tools: (view: SessionView) => {
		const sent = view.contextBreakdown?.tool_inspection?.sent ?? {};
		return {
			rows: Object.keys(sent).map((name) => ({
				name,
				description: sent[name].description,
			})),
		};
	},
	session_stats: (view: SessionView) => {
		const { usage, bgJobs, changes } = view;
		return {
			prompt: usage.prompt,
			completion: usage.completion,
			contextWindow: usage.contextWindow,
			jobs: bgJobs.length,
			changes: changes.length,
		};
	},
	session_jobs: (view: SessionView) => ({
		rows: view.bgJobs.map(({ id, state, elapsed_ms }) => ({
			id,
			state: state.kind,
			elapsedMs: elapsed_ms,
		})),
	}),
	session_changes: (view: SessionView) => ({
		rows: view.changes
			.filter((c) => !c.pending)
			.map(({ path, kind, adds, dels }) => ({ path, kind, adds, dels })),
	}),

	session_activity: (view: SessionView) => {
		const rows = [];
		let active = view.turnOpen || view.streaming;
		for (let i = view.items.length - 1; i >= 0 && rows.length < 20; i--) {
			const item = view.items[i];
			if (item.kind === 'user' && !item.steer) active = false;
			if (item.kind !== 'tool') continue;
			rows.push({
				name: item.name,
				state:
					item.ok === true
						? 'succeeded'
						: item.ok === false
							? 'failed'
							: active
								? 'running'
								: 'interrupted',
				...(item.ts != null &&
				item.startedAt != null &&
				item.ts >= item.startedAt
					? { elapsedMs: item.ts - item.startedAt }
					: {}),
			});
		}
		return { rows };
	},
};
export type QueryName = keyof typeof projections;
// Only project fields already visible in this conversation. Never pass the
// desktop IPC object, raw tool output or a general MCP connection to a program.
export function sessionTools(
	session: UISession | null,
	review: (text: string) => Promise<void>
) {
	function view() {
		const current = session?.view();
		if (!current) throw Error('当前会话不可用');
		return current;
	}
	const tools = {
		session_tools: async () => projections.session_tools(view()),
		session_jobs: async () => projections.session_jobs(view()),
		session_changes: async () => projections.session_changes(view()),
		session_stats: async () => projections.session_stats(view()),
		session_activity: async () => projections.session_activity(view()),
		request_tool: async ({ name, args }: Record<string, unknown>) => {
			const sent = view().contextBreakdown?.tool_inspection?.sent ?? {};
			if (
				typeof name !== 'string' ||
				!Object.hasOwn(sent, name) ||
				!args ||
				typeof args !== 'object' ||
				Array.isArray(args)
			)
				throw Error('工具不可用或参数无效');
			await review(
				'请在当前权限范围内使用工具 ' +
					name +
					'，参数如下。\n' +
					JSON.stringify(args, null, 2)
			);
			return { status: 'sent' };
		},
		ask_agent: async ({ message }: Record<string, unknown>) => {
			if (typeof message !== 'string' || !message.trim())
				throw Error('需要提供消息内容');
			await review(message);
			return { status: 'sent' };
		},
	};
	// Keep inherited Object methods out of the SDK's lookup table.
	return Object.setPrototypeOf(tools, null);
}

// Respect the format requested for this answer, including replayed turns.
export function wantsTable(session: UISession | null, step?: string) {
	const items = session?.view()?.items;
	if (!items) return false;
	const hi = step?.startsWith('text:') ? Number(step.slice(5)) : undefined;
	let i =
		hi == null
			? items.length
			: items.findIndex((item) => item.kind === 'assistant' && item.hi === hi);
	while (--i >= 0) {
		const item = items[i];
		if (item.kind === 'user') {
			const request = item.text.split('```', 1)[0].slice(0, 1600);
			if (
				/纯文本|只要文字|(?:不要|不用|不需要|禁止|不想要|无需).{0,6}(?:图|可视化)|不画图|只要表格|仅表格|\b(?:plain text|no charts?|table only|markdown only)\b/i.test(
					request
				)
			)
				return true;
			if (
				/画图|绘图|可视化|转成图|趋势图|图表|折线图|柱状图|条形图|饼图|环形图|\b(?:charts?|plot|visualize)\b/i.test(
					request
				)
			)
				return false;
			return /表格|原表|源码|\b(?:table|markdown|tsv|csv)\b/i.test(request);
		}
	}
	return false;
}
