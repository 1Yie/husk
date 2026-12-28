import { useState } from 'react';
import { Eraser, Globe, ShieldCheck } from '@keyline-icons/react';
import { Button } from '@/components/ui/button';
import { ConfirmDialog } from '@/components/ui/confirm-dialog';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import { SettingRow, SettingsSection } from '@/features/settings/components';
import type { BrowserConfig } from '@/lib/agent-ipc/browser';

export function BrowserSection({
	config,
	legacy,
	apply,
	clearLegacy,
}: {
	config?: BrowserConfig;
	legacy?: boolean;
	apply: (
		patch: Partial<Pick<BrowserConfig, 'enabled' | 'blockAgent'>>
	) => void;
	clearLegacy: () => void;
}) {
	const [cleanup, setCleanup] = useState(false);
	const [disable, setDisable] = useState(false);

	return (
		<>
			<SettingsSection title="浏览器">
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
									onCheckedChange={(enabled) => {
										if (!enabled) setDisable(true);
										else apply({ enabled });
									}}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
						<SettingRow
							icon={<ShieldCheck className="size-4" />}
							title="允许智能体操作网页"
							description="允许智能体直接操作当前网页"
						>
							{config ? (
								<Switch
									aria-label="允许智能体操作网页"
									checked={!config.blockAgent}
									disabled={!config.enabled}
									onCheckedChange={(value) => apply({ blockAgent: !value })}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
						{legacy && (
							<SettingRow
								icon={<ShieldCheck className="size-4" />}
								title="旧版浏览器令牌"
								description="已停止使用，只在你确认后从系统钥匙串删除。"
							>
								<Button
									variant="outline"
									size="sm"
									className="h-7 gap-1.5 text-xs"
									onClick={() => setCleanup(true)}
								>
									<Eraser className="h-3.5 w-3.5" aria-hidden="true" />
									清理令牌
								</Button>
							</SettingRow>
						)}
					</KvListContent>
				</KvList>
			</SettingsSection>
			{legacy && (
				<ConfirmDialog
					open={cleanup}
					onOpenChange={setCleanup}
					title="删除旧版浏览器令牌？"
					description="仅删除系统钥匙串中的旧连接令牌，保留聊天记录和附件。"
					confirmLabel="删除令牌"
					onConfirm={clearLegacy}
				/>
			)}
			{config && (
				<ConfirmDialog
					open={disable}
					onOpenChange={setDisable}
					title="关闭浏览器？"
					description="所有对话的网页标签都将关闭，未提交的输入会丢失。"
					confirmLabel="关闭浏览器"
					onConfirm={() => apply({ enabled: false })}
				/>
			)}
		</>
	);
}
