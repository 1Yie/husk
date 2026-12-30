import { useLayoutEffect, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { TooltipSimple } from '@/components/ui/tooltip';
import { toast } from '@/lib/toast';
import { Select } from '@/components/ui/select';
import {
	setPluginEnabled,
	type PluginScope,
	type PluginItem,
} from '@/lib/agent-ipc/sessions';

// A connector can return arbitrary output, including credentials and paths.
// Only fixed validation messages from the host may be shown verbatim.
const safeMessages = new Set([
	'无效的插件配置',
	'插件配置仅支持文本',
	'插件配置项不存在',
	'插件命令名称重复',
	'插件文件过多',
	'插件包仅支持 skills/<id>/SKILL.md 和 agents/<id>.md',
	'插件技能内容为空',
	'插件子代理内容为空',
	'请在设置的连接器页面添加 MCP 服务',
	'插件已存在，请选择更新',
	'清单过大',
	'无效插件清单',
	'插件 ID 或名称无效',
	'无效的插件命令',
	'无法创建私有插件目录',
	'无法创建插件目录',
	'无法写入插件清单',
	'未找到可执行文件，请使用绝对路径',
	'请先打开工作区',
	'请在工作区会话空闲后启用或重连',
	'无效授权范围',
	'单次授权仅适用于工具调用',
	'此构建未启用 WASM',
	'插件状态或清单已更改，请刷新后重试',
	'窗口或会话已切换，请刷新插件列表后重新授权',
	'窗口、会话或插件已变化，请刷新后重新编辑',
	'其他窗口正在连接或编辑插件，请稍后再试',
	'此授权由其他窗口或会话持有',
	'此插件由其他窗口或会话使用',
	'另一个工作区仍在使用此插件，请先撤销临时授权',
	'请先结束调用或撤销单次授权',
	'同名插件已启用',
	'找不到插件入口或脚本',
	'沙箱或 MCP 握手失败，请检查入口、网络和授权',
	'需要有效的 HTTP(S) 地址',
	'远程 MCP 须使用不含凭据、查询和片段的 HTTPS 地址',
	'仓库内的清单不能保存请求头，请在私有配置中添加连接器',
	'仅允许私有配置使用安全的请求头，禁止重复名称和宿主环境引用',
	'服务地址已变化，请重新填写请求头',
	'原有请求头不存在，请重新填写',
	'无法读取 MCP OAuth 令牌，请重新授权',
]);

export function pluginError(error: unknown, operation?: 'connect') {
	const message = error instanceof Error ? error.message : error;
	if (typeof message === 'string' && safeMessages.has(message)) return message;
	if (message === '托管插件不能扩展文件系统挂载')
		return '此插件要求访问额外的文件夹，暂时无法启用。';
	if (message === '插件 ID 只能是小写字母/数字/-/ _')
		return '插件 ID 只能包含小写字母、数字、连字符和下划线。';
	return operation === 'connect'
		? '无法连接，请检查服务是否已启动。'
		: '请检查配置后重试。';
}

const scopes = {
	workspace: '工作区',
	client: '当前窗口',
	session: '当前会话',
	once: '单次调用',
	process: '当前进程',
};
export function grantOptions(p: PluginItem): PluginScope[] {
	const options: PluginScope[] = ['workspace', 'client'];
	if (p.hasSession) {
		options.push('session');
		if (
			p.entry &&
			!p.hooks?.length &&
			!p.contexts &&
			(p.commandList ?? []).every((c) => c.action.startsWith('tool:'))
		)
			options.push('once');
	}
	return options;
}

export function pluginStatus(p: PluginItem) {
	// A saved workspace grant survives a failed handshake. A single-use
	// grant stays revocable until its in-flight call has actually finished.
	const granted = !!(p.trusted || p.scope === 'workspace' || p.oneShotInFlight);
	const pending = !!(
		p.repoLocal &&
		!granted &&
		!p.inUseElsewhere &&
		p.supported !== false
	);
	const enabled =
		!p.inUseElsewhere && (granted || (!p.repoLocal && !!p.enabled));
	return { pending, enabled };
}

// The grant reply already contains the full registry, including the epoch
// needed by the next click. A newer overview always takes precedence.
export function usePluginRows(
	rows: PluginItem[] | undefined,
	onReload: () => void
) {
	const [receipt, setReceipt] = useState<{
		before: PluginItem[];
		after: PluginItem[];
	}>();
	const visible = receipt && receipt.before === rows ? receipt.after : rows;
	const latest = useRef(visible);
	useLayoutEffect(() => {
		latest.current = visible;
	}, [visible]);
	function refresh(updated?: PluginItem[]) {
		if (rows && updated && latest.current === visible)
			setReceipt({ before: rows, after: updated });
		onReload();
	}
	return { rows: visible, refresh };
}

export function PluginGrant({
	plugin: p,
	onReload,
	scoped = false,
}: {
	plugin: PluginItem;
	scoped?: boolean;
	onReload: (updated?: PluginItem[]) => void;
}) {
	const [edit, setEdit] = useState<{
		epoch: PluginItem['epoch'];
		checked: boolean;
	}>();
	const { pending, enabled } = pluginStatus(p);
	const [selection, setSelection] = useState<PluginScope>('workspace');
	const options = grantOptions(p);
	const scope = options.includes(selection) ? selection : 'workspace';
	if (scoped && p.workspaceAvailable === false)
		return <span className="text-xs text-neutral-500">待打开工作区</span>;
	const locked = !!p.inUseElsewhere || (!enabled && p.supported === false);
	// Explicit trust still waits for acknowledgement. A regular switch can
	// reflect its request without losing focus or fading while the host saves.
	const checked =
		edit && edit.epoch === p.epoch && !pending && !locked
			? edit.checked
			: enabled;
	const change = async (checked: boolean) => {
		if (edit || locked || checked === enabled) return;
		setEdit({ epoch: p.epoch, checked });
		let receipt: PluginItem[] | undefined;
		try {
			// Bind consent to the exact source, revision, epoch and selection
			// the user saw. Reloading a list must never create a grant.
			const { plugins } = await setPluginEnabled(p, checked, scope);
			const updated = plugins.find((x) => x.dir === p.dir && x.id === p.id);
			if (checked && (!updated?.enabled || updated.revision !== p.revision))
				throw new Error(updated?.error || '插件状态或清单已更改，请刷新后重试');
			if (updated && updated.grantTarget === p.grantTarget) receipt = plugins;
			toast.success(
				(pending ? '已信任 ' : checked ? '已启用 ' : '已禁用 ') + p.id
			);
		} catch (e) {
			toast.error(pending ? '信任失败' : '切换失败', {
				description: pluginError(e),
			});
		} finally {
			setEdit(undefined);
			onReload(receipt);
		}
	};
	const trustHint = p.hooks?.length
		? '仓库内插件在信任前不会加载（其钩子会执行本地命令）'
		: '仓库内插件在信任前不会加载';
	const tooltip = p.inUseElsewhere
		? '其他窗口或会话正在使用'
		: p.oneShotInFlight
			? '调用中，关闭开关可撤销授权'
			: locked
				? pluginError(p.error)
				: pending
					? trustHint
					: enabled
						? p.hooks?.length
							? '禁用后该插件的钩子不再生效'
							: '禁用后该服务的工具不再提供给模型'
						: '启用并授权至' + scopes[scope];
	const controls = (
		<>
			{scoped && !enabled && !locked && (
				<Select
					ariaLabel={'授权范围 ' + p.id}
					value={scope}
					disabled={!!edit}
					onChange={(v) => setSelection(v as PluginScope)}
					options={options.map((value) => ({ value, label: scopes[value] }))}
					triggerClassName="h-7 min-w-0 gap-1 px-2 text-xs"
				/>
			)}
			{scoped && enabled && p.scope && (
				<span
					className="border-hairline inline-flex h-7 shrink-0 items-center
						rounded-full border bg-[var(--husk-subtle-surface)] px-2.5 text-xs
						leading-none whitespace-nowrap text-neutral-600"
				>
					{scopes[p.scope]}
				</span>
			)}
			{pending && (
				<TooltipSimple content={trustHint}>
					<Button
						variant="ghost"
						size="sm"
						className="h-7 px-2.5 text-xs text-amber-600"
						disabled={!!edit}
						onClick={() => void change(true)}
					>
						信任
					</Button>
				</TooltipSimple>
			)}
			{/* Keep the tooltip's data-state off the switch thumb. */}
			<TooltipSimple content={tooltip}>
				<span
					className={
						scoped
							? 'inline-flex h-7 shrink-0 items-center'
							: 'mx-1 inline-flex shrink-0 items-center'
					}
				>
					<Switch
						checked={checked}
						disabled={locked || pending}
						aria-busy={!!edit}
						aria-disabled={edit ? true : undefined}
						aria-label={(checked ? '撤销 ' : '启用 ') + p.id}
						onCheckedChange={(checked) => void change(checked)}
					/>
				</span>
			</TooltipSimple>
		</>
	);
	return scoped ? (
		<div className="flex shrink-0 items-center gap-2.5">{controls}</div>
	) : (
		controls
	);
}
