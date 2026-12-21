import { useEffect, useState } from 'react';
import { Eraser, Globe, ShieldCheck } from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { ConfirmDialog } from '@/components/ui/confirm-dialog';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import { SettingRow, SettingsSection } from '@/features/settings/components';
import { browserSettings, type BrowserConfig } from '@/lib/agent-ipc/browser';
import { toast } from '@/lib/toast';

export function BrowserPane() {
	const [config, setConfig] = useState<BrowserConfig>();
	const [error, setError] = useState('');

	const [legacy, setLegacy] = useState(false);
	const [cleanup, setCleanup] = useState(false);
	const [disable, setDisable] = useState(false);
	const [busy, setBusy] = useState(false);
	useEffect(() => {
		void browserSettings('get')
			.then((data) => {
				setConfig(data.config);
				setLegacy(!!data.legacy);
			})
			.catch((e) => setError(String(e)));
	}, []);
	async function apply(next: BrowserConfig) {
		setBusy(true);
		try {
			await browserSettings('save', next);
			setConfig(next);
			setDisable(false);
		} catch (e) {
			toast.error('保存浏览器设置失败', { description: String(e) });
		} finally {
			setBusy(false);
		}
	}
	const locked = !config?.enabled || !!busy;
	if (error) return <p role="alert">{error}</p>;

	return (
		<div className="flex flex-col gap-6">
			<SettingsSection title="常规">
				<KvList>
					<KvListContent>
						<SettingRow
							title="启用浏览器"
							icon={<Globe className="size-4" />}
							description="在侧栏打开网页，保留当前标签的输入和滚动位置"
						>
							{config ? (
								<Switch
									aria-label="启用浏览器"
									checked={config.enabled}
									disabled={!!busy}
									onCheckedChange={(enabled) => {
										if (!enabled) setDisable(true);
										else void apply({ ...config, enabled });
									}}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>
			<SettingsSection title="智能体操作">
				<KvList>
					<KvListContent>
						{config && (
							<>
								<SettingRow
									icon={<ShieldCheck className="size-4" />}
									title="允许智能体操作网页"
									description="允许智能体直接操作当前网页，仍受会话权限约束。关闭后会停止正在执行的网页任务。"
								>
									<Switch
										aria-label="允许智能体操作网页"
										checked={!config.blockAgent}
										disabled={locked}
										onCheckedChange={(value) =>
											void apply({ ...config, blockAgent: !value })
										}
									/>
								</SettingRow>
								<SettingRow
									icon={<Globe className="size-4" />}
									title="高亮操作的元素"
									description="在侧栏网页中短暂标出智能体正在操作的控件"
								>
									<Switch
										aria-label="高亮操作的元素"
										checked={!config.disableHighlight}
										disabled={locked || config.blockAgent}
										onCheckedChange={(value) =>
											void apply({ ...config, disableHighlight: !value })
										}
									/>
								</SettingRow>
							</>
						)}
					</KvListContent>
				</KvList>
			</SettingsSection>
			{legacy && (
				<SettingsSection title="旧版数据">
					<SettingRow
						icon={<ShieldCheck className="size-4" />}
						title="旧版浏览器令牌"
						description="已停止使用，只在你确认后从系统钥匙串删除。"
					>
						<Button
							variant="outline"
							size="sm"
							className="h-7 gap-1.5 text-xs"
							disabled={busy}
							onClick={() => setCleanup(true)}
						>
							<Eraser className="h-3.5 w-3.5" aria-hidden="true" />
							清理令牌
						</Button>
					</SettingRow>
					<ConfirmDialog
						open={cleanup}
						onOpenChange={setCleanup}
						title="删除旧版浏览器令牌？"
						description="仅删除系统钥匙串中的旧连接令牌，保留聊天记录和附件。"
						confirmLabel="删除令牌"
						onConfirm={async () => {
							setBusy(true);
							try {
								await browserSettings('clearLegacy');
								setLegacy(false);
							} catch (e) {
								toast.error('清理令牌失败', { description: String(e) });
							} finally {
								setBusy(false);
								setCleanup(false);
							}
						}}
					/>
				</SettingsSection>
			)}
			{config && (
				<ConfirmDialog
					open={disable}
					onOpenChange={setDisable}
					title="关闭浏览器？"
					description="所有对话的网页标签都将关闭，未提交的输入会丢失。"
					confirmLabel="关闭浏览器"
					onConfirm={() => void apply({ ...config, enabled: false })}
				/>
			)}
		</div>
	);
}
