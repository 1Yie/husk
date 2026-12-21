import type { SandboxInfo } from '@/lib/agent-ipc/sessions';

export function sandboxStatusMeta(
	sandboxInfo: SandboxInfo | null,
	sandboxEnabled: boolean,
	hasLimits = false
) {
	const isolated = Boolean(sandboxInfo?.filesystem && sandboxInfo?.network);
	const limitsSupported = Boolean(isolated && sandboxInfo?.command_limits);
	const status = !sandboxInfo
		? '无法确认沙盒能力，请重新打开设置'
		: !isolated
			? `${sandboxInfo.backend} 无法同时隔离文件和网络，${sandboxEnabled ? '已阻止命令执行' : '当前命令未隔离'}`
			: !sandboxEnabled
				? `当前命令未隔离，启用后使用 ${sandboxInfo.backend}`
				: !limitsSupported && hasLimits
					? `${sandboxInfo.backend} 不支持已设上限，恢复默认值后才能执行命令`
					: `${sandboxInfo.backend} · 文件与网络隔离已启用`;
	return { isolated, limitsSupported, status };
}
