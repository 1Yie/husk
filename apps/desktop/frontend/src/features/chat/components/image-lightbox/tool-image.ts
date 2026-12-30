import { invoke } from '@tauri-apps/api/core';
import { resolveWorkspaceLink } from '@/features/workspace-files/lib/file-reference';
import type { FilePreview } from '@/features/workspace-files/types';

export interface ToolImages {
	paths: string[];
	root: string;
	linked?: string[];
	sessionKey?: string;
}

export class ExpiredDeviceImage extends Error {}

// Both the availability check and the viewer resolve the same authorized target.
// A device frame is a handle in the selected session, never a workspace file.
export async function readToolImage(
	{ root, linked, sessionKey }: Omit<ToolImages, 'paths'>,
	target: string,
	checkOnly = false
) {
	const observation =
		/(?:^|[\\/])device-observations[\\/](husk-observation-[\w-]+\.png)$/.exec(
			target
		)?.[1];
	const expired = '截图已过期或不属于当前会话';
	let result: FilePreview | null;
	if (observation) {
		const id = sessionKey?.startsWith(root + ':')
			? Number(sessionKey.slice(root.length + 1))
			: undefined;
		if (!id || !Number.isSafeInteger(id) || id < 1) throw Error(expired);
		result = await invoke<FilePreview | null>('agent_session', {
			op: 'device_image',
			path: root,
			id,
			payload: { name: observation, ...(checkOnly && { check_only: true }) },
		}).catch(() => {
			throw Error(expired);
		});
		if (!result) throw new ExpiredDeviceImage(expired);
	} else {
		const selected = resolveWorkspaceLink(target, root, linked);
		if (!selected?.path) throw Error('图片不在已授权的工作区内');
		result = await invoke<FilePreview>('workspace_preview_file', {
			root: selected.linkedRoot ?? root,
			path: selected.path,
			...(checkOnly && { checkOnly: true }),
		}).catch(() => null);
		if (!result) throw Error('无法读取图片，文件可能已移动或删除');
	}
	if (result.kind === 'too_large') throw Error('图片超过 8 MiB，无法预览');
	if (
		result.kind !== 'image' ||
		!/^image\/(png|jpeg|gif|webp)$/.test(result.mime ?? '') ||
		(!checkOnly && !result.data)
	)
		throw Error('不支持此图片格式');
	return result;
}
