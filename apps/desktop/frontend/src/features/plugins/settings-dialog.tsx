import { useState } from 'react';
import { Input } from '@/components/ui/input';
import { Button } from '@/components/ui/button';
import { FormDialog } from '@/features/settings/components/form-dialog';
import { Field } from '@/features/settings/components';
import { savePluginSettings } from '@/lib/agent-ipc/plugins';
import type { PluginItem } from '@/lib/agent-ipc/sessions';
import { pluginError } from '@/features/settings/pages/agent/shared/plugin-grant';

export function PluginSettings({
	plugin,
	onReload,
}: {
	plugin: PluginItem;
	onReload: () => void;
}) {
	const [editing, setEditing] = useState<PluginItem>();
	const [values, setValues] = useState<Record<string, string>>({});
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState('');
	async function submit() {
		if (!editing || busy) return;
		setBusy(true);
		try {
			await savePluginSettings(editing, values);
			setEditing(undefined);
			onReload();
		} catch (e) {
			setError(pluginError(e));
		} finally {
			setBusy(false);
		}
	}
	return (
		<>
			<Button
				size="sm"
				variant="outline"
				className="h-7 px-2.5 text-xs"
				disabled={plugin.inUseElsewhere || plugin.oneShotInFlight}
				onClick={() => {
					setEditing(plugin);
					setValues(plugin.pluginSettings ?? {});
					setError('');
				}}
			>
				配置
			</Button>
			{editing && (
				<FormDialog
					open
					title={'配置 ' + editing.name}
					submitLabel="保存"
					busy={busy}
					onOpenChange={(open) => {
						if (!open && !busy) setEditing(undefined);
					}}
					onSubmit={() => void submit()}
				>
					{Object.entries(values).map(([name, value]) => (
						<Field key={name} label={name}>
							<Input
								aria-label={name}
								maxLength={1024}
								value={value}
								disabled={busy}
								onChange={(e) =>
									setValues({ ...values, [name]: e.target.value })
								}
							/>
						</Field>
					))}
					<p className="text-xs text-neutral-500">
						配置以明文保存到{editing.repoLocal ? '仓库' : '全局'}
						插件清单，会用于提示词。请勿输入凭据。修改后需重新授权。
					</p>
					{error && (
						<p role="alert" className="text-xs text-red-600">
							{error}
						</p>
					)}
				</FormDialog>
			)}
		</>
	);
}
