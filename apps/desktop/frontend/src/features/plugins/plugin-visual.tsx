import {
	Bot,
	FileSearch,
	FileText,
	Layers,
	NotebookPen,
	Package,
	Terminal,
	Sparkles,
	Wrench,
	Zap,
} from '@keyline-icons/react';
import { ItemIcon } from '@/features/settings/components';
import { cn } from '@/lib/utils';

const ICONS: Record<string, typeof Package> = {
	'change-review': FileSearch,
	'release-notes': FileText,
	'meeting-brief': NotebookPen,
};

export function PluginIcon({
	id,
	size = 'md',
	status,
	className,
}: {
	id: string;
	size?: 'sm' | 'md' | 'lg';
	status?: 'success' | 'danger' | 'warn' | 'idle';
	className?: string;
}) {
	const Icon = ICONS[id] ?? Package;
	const box =
		size === 'lg'
			? 'mt-0 h-14 w-14 rounded-2xl'
			: size === 'sm'
				? 'mt-0 h-8 w-8 rounded-lg'
				: 'mt-0 h-10 w-10 rounded-xl';
	const iconSize =
		size === 'lg' ? 'h-6 w-6' : size === 'sm' ? 'h-4 w-4' : 'h-[18px] w-[18px]';
	return (
		<ItemIcon
			status={status}
			className={cn(
				`border-hairline border bg-[var(--husk-panel)] text-neutral-700
				shadow-2xs`,
				box,
				className
			)}
		>
			<Icon className={iconSize} aria-hidden="true" />
		</ItemIcon>
	);
}

export interface CapabilityCounts {
	commands?: number;
	skills?: number;
	agents?: number;
	hooks?: number;
	tools?: number;
	contexts?: number;
}

/** Quiet monochrome inline capability summary for cards and detail headers. */
export function CapabilityStats({
	counts,
	className,
}: {
	counts: CapabilityCounts;
	className?: string;
}) {
	const items = [
		counts.commands
			? { key: 'commands', icon: Terminal, label: `${counts.commands} 命令` }
			: null,
		counts.skills
			? { key: 'skills', icon: Sparkles, label: `${counts.skills} 技能` }
			: null,
		counts.agents
			? { key: 'agents', icon: Bot, label: `${counts.agents} 子代理` }
			: null,
		counts.tools
			? { key: 'tools', icon: Wrench, label: `${counts.tools} 工具` }
			: null,
		counts.hooks
			? { key: 'hooks', icon: Zap, label: `${counts.hooks} 钩子` }
			: null,
		counts.contexts
			? { key: 'contexts', icon: Layers, label: `${counts.contexts} 上下文` }
			: null,
	].filter((item): item is NonNullable<typeof item> => item !== null);
	if (!items.length) return null;
	return (
		<div
			className={cn(
				`flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px]
				text-neutral-500`,
				className
			)}
		>
			{items.map(({ key, icon: Icon, label }) => (
				<span key={key} className="inline-flex items-center gap-1 tabular-nums">
					<Icon className="h-3 w-3 shrink-0 opacity-70" aria-hidden="true" />
					{label}
				</span>
			))}
		</div>
	);
}
