import { useEffect, useState } from 'react';
import { CursorSparkles } from '@keyline-icons/react';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import { SettingRow, SettingsSection } from '@/features/settings/components';
import {
	computerSettings,
	type ComputerSettings,
} from '@/lib/agent-ipc/computer';
import { toast } from '@/lib/toast';
import { CursorSettings } from './cursor-settings';

export function ComputerPane() {
	const [config, setConfig] = useState<ComputerSettings>();
	const [error, setError] = useState('');
	const [busy, setBusy] = useState(false);
	useEffect(() => {
		void computerSettings()
			.then(setConfig)
			.catch((e) => setError(String(e)));
	}, []);
	async function apply(next: ComputerSettings) {
		setBusy(true);
		try {
			setConfig(await computerSettings(next));
		} catch (e) {
			toast.error('保存电脑控制设置失败', { description: String(e) });
		} finally {
			setBusy(false);
		}
	}
	if (error) return <p role="alert">{error}</p>;

	return (
		<div className="flex flex-col gap-6">
			<SettingsSection title="常规">
				<KvList>
					<KvListContent>
						<SettingRow
							title="启用电脑控制"
							description="允许智能体按会话权限截屏、读取控件和操作应用"
							icon={<CursorSparkles className="size-4" />}
						>
							{config ? (
								<Switch
									aria-label="启用电脑控制"
									checked={config.enabled}
									disabled={busy}
									onCheckedChange={(enabled) =>
										void apply({ ...config, enabled })
									}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>
			<CursorSettings
				options={config}
				description="在屏幕上标出智能体的操作位置"
				disabled={busy || !config?.enabled}
				onChange={(key, value) => {
					if (config) void apply({ ...config, [key]: value });
				}}
			/>
		</div>
	);
}
