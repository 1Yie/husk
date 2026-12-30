import { useState } from 'react';
import { Input } from '@/components/ui/input';
import { FormDialog } from '@/features/settings/components/form-dialog';
import { Field } from '@/features/settings/components';
import { readPluginCatalog } from '@/lib/agent-ipc/plugins';
import { parseCatalog, type Manifest } from './catalog';

export function SourceDialog({
	onClose,
	onLoad,
}: {
	onClose: () => void;
	onLoad: (url: string, rows: Manifest[]) => void;
}) {
	const [url, setUrl] = useState('');
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState('');
	async function load() {
		setBusy(true);
		setError('');
		try {
			const items = parseCatalog(await readPluginCatalog(url.trim()));
			if (!items.length) throw new Error('目录中没有插件');
			onLoad(url.trim(), items);
		} catch (e) {
			setError(
				e instanceof Error
					? e.message
					: typeof e === 'string'
						? e
						: '读取目录失败'
			);
		} finally {
			setBusy(false);
		}
	}
	return (
		<FormDialog
			open
			onOpenChange={(v) => {
				if (!v && !busy) onClose();
			}}
			title="打开插件目录"
			submitLabel="读取目录"
			busyLabel="读取中…"
			disabled={!url.trim()}
			busy={busy}
			onSubmit={() => void load()}
		>
			<Field label="HTTPS 地址">
				<Input
					aria-label="目录地址"
					value={url}
					placeholder="https://example.org/plugins.json"
					disabled={busy}
					onChange={(e) => setUrl(e.target.value)}
				/>
			</Field>
			<p className="text-xs text-neutral-500">
				支持 JSON
				格式的插件列表或单个插件包。仅本次读取，安装前请核对来源和内容。
			</p>
			{error && (
				<p role="alert" className="text-xs text-red-600">
					{error}
				</p>
			)}
		</FormDialog>
	);
}
