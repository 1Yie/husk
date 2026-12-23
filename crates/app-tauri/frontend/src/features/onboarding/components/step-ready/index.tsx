import { useEffect, useMemo, useState } from 'react';
import { ShieldCheck } from '@keyline-icons/react';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import {
	SettingRow,
	SettingsCards,
	SettingsSection,
	Tag,
	type SettingsCardOption,
} from '@/features/settings/components';
import { sandboxStatusMeta } from '@/features/settings/lib/sandbox-status';
import {
	getDefaultPrefs,
	getSandboxInfo,
	setDefaultPrefs,
	type SandboxInfo,
} from '@/lib/agent-ipc/sessions';
import { availableModes } from '@/lib/permission-modes';
import { toast } from '@/lib/toast';

export type OnboardingFinishAction = 'workspace' | 'office' | 'close';

export function OnboardingStepReady() {
	const [ready, setReady] = useState(false);
	const [permission, setPermission] = useState('default');
	const [supportedModes, setSupportedModes] = useState<string[] | undefined>();
	const [sandboxInfo, setSandboxInfo] = useState<SandboxInfo | null>(null);
	const [sandboxEnabled, setSandboxEnabled] = useState(false);
	const [sandboxSaving, setSandboxSaving] = useState(false);

	useEffect(() => {
		let alive = true;
		void Promise.all([
			getDefaultPrefs().catch(() => null),
			getSandboxInfo().catch(() => null),
		]).then(([prefs, info]) => {
			if (!alive) return;
			if (prefs) {
				setPermission(prefs.permission_mode || 'default');
				setSupportedModes(prefs.permission_modes);
				setSandboxEnabled(prefs.sandbox_enabled === true);
			}
			setSandboxInfo(info);
			setReady(true);
		});
		return () => {
			alive = false;
		};
	}, []);

	const permissionCards: SettingsCardOption[] = useMemo(
		() =>
			availableModes(supportedModes).map(
				({ value, label, desc, icon: Icon, tone }) => ({
					value,
					label,
					description: desc,
					badge:
						value === 'default' ? <Tag tone="success">推荐</Tag> : undefined,
					icon: <Icon className="h-4 w-4" />,
					iconTone: tone,
				})
			),
		[supportedModes]
	);

	const { isolated, status: sandboxStatus } = sandboxStatusMeta(
		sandboxInfo,
		sandboxEnabled
	);

	const handlePermissionChange = (next: string) => {
		const prev = permission;
		setPermission(next);
		void setDefaultPrefs({ permission_mode: next }).catch((e) => {
			setPermission(prev);
			toast.error('保存权限模式失败', { description: String(e) });
		});
	};

	const handleSandboxChange = async (enabled: boolean) => {
		setSandboxSaving(true);
		try {
			await setDefaultPrefs({ sandbox_enabled: enabled });
			setSandboxEnabled(enabled);
		} catch (e) {
			toast.error('沙盒设置保存失败', { description: String(e) });
		} finally {
			setSandboxSaving(false);
		}
	};

	return (
		<div className="flex min-w-0 flex-col gap-8">
			<SettingsSection title="默认权限模式">
				<SettingsCards
					loading={!ready}
					value={permission}
					onChange={handlePermissionChange}
					options={permissionCards}
				/>
			</SettingsSection>

			<SettingsSection title="沙盒">
				<KvList>
					<KvListContent>
						<SettingRow
							title="启用沙盒"
							description={sandboxStatus}
							icon={<ShieldCheck className="h-4 w-4" />}
						>
							{ready ? (
								<Switch
									checked={sandboxEnabled}
									disabled={
										sandboxSaving ||
										!sandboxInfo ||
										(!isolated && !sandboxEnabled)
									}
									aria-label="启用沙盒"
									onCheckedChange={(v) => void handleSandboxChange(v)}
								/>
							) : (
								<SkeletonControl kind="switch" />
							)}
						</SettingRow>
					</KvListContent>
				</KvList>
			</SettingsSection>
		</div>
	);
}
