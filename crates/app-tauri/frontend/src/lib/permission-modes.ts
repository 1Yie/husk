import { Shield, ShieldX, PenLine, Zap, Ban, Eye } from '@keyline-icons/react';
// Each mode carries its own icon so the trigger and the menu tell the modes
// apart at a glance, instead of one shield for every choice.
export const PERMISSION_MODES = [
	{
		value: 'default',
		label: '默认',
		desc: '只读操作直接执行，修改和其他命令需要确认',
		icon: Shield,
		tone: 'text-emerald-700 dark:text-emerald-400',
	},
	{
		value: 'readOnly',
		label: '只读',
		desc: '只使用只读工具，禁止修改和终端命令',
		icon: Eye,
		tone: 'text-slate-600 dark:text-slate-300',
	},
	{
		value: 'acceptEdits',
		label: '接受编辑',
		desc: '自动应用常规编辑，删除、移动和非只读命令需要确认',
		icon: PenLine,
		tone: 'text-cyan-700 dark:text-cyan-400',
	},
	{
		value: 'auto',
		label: '自动',
		desc: '自动执行常规操作，风险未知或较高时需要确认',
		icon: Zap,
		tone: 'text-amber-700 dark:text-amber-400',
	},
	{
		value: 'dontAsk',
		label: '不询问',
		desc: '仅自动执行只读工具和只读命令，拒绝需审批的操作',
		icon: Ban,
		tone: 'text-slate-600 dark:text-slate-300',
	},
	{
		value: 'bypassPermissions',
		label: '完全访问',
		desc: '自动批准授权范围内的工具调用，包括高风险操作',
		icon: ShieldX,
		tone: 'text-red-600 dark:text-red-400',
	},
] as const;

export function availableModes(supported?: string[]) {
	return PERMISSION_MODES.filter((m) =>
		supported?.length ? supported.includes(m.value) : m.value !== 'readOnly'
	);
}

const REASONS = new Map([
	['scope', '目录授权'],
	['rule', '权限规则要求确认'],
	['mode', '当前模式要求确认'],
	['tool_policy', '工具要求单独授权'],
	['unknown', '操作风险未知'],
	['risk', '操作需要额外确认'],
	['critical', '高风险操作'],
	['approximate_match', '补丁未精确匹配'],
	['destructive_edit', '删除或移动文件'],
	['sensitive_edit', '敏感文件修改'],
	['bulk_edit', '批量修改'],
]);

export function approvalReason(reason?: string) {
	return reason ? REASONS.get(reason) : undefined;
}
