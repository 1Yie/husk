import { useEffect, useRef, useState } from 'react';
import { Skeleton } from '@/components/ui/skeleton';
import { SettingsCards, SettingsSection } from '@/features/settings/components';
import {
	THEMES,
	ThemePreview,
	type ThemeMode,
} from '@/features/settings/pages/appearance/theme-preview';
import {
	getAppearance,
	setAppearance,
	type AppearanceConfig,
} from '@/lib/agent-ipc/sessions';
import { applyAppearance, broadcastAppearance } from '@/lib/appearance';
import { toast } from '@/lib/toast';

export function OnboardingStepAppearance() {
	const [themeMode, setThemeModeState] = useState<ThemeMode>('system');
	const [loaded, setLoaded] = useState(false);
	const cfgRef = useRef<AppearanceConfig | null>(null);

	useEffect(() => {
		let alive = true;
		void getAppearance()
			.then((cfg) => {
				if (!alive) return;
				cfgRef.current = cfg;
				setThemeModeState(cfg.theme_mode);
				applyAppearance(cfg);
				setLoaded(true);
			})
			.catch(() => {
				if (alive) setLoaded(true);
			});
		return () => {
			alive = false;
		};
	}, []);

	const handleThemeChange = (mode: ThemeMode) => {
		setThemeModeState(mode);
		if (cfgRef.current) {
			const next = { ...cfgRef.current, theme_mode: mode };
			cfgRef.current = next;
			applyAppearance(next);
		}
		void setAppearance({ theme_mode: mode })
			.then(() => broadcastAppearance())
			.catch((e) => toast.error('保存外观失败', { description: String(e) }));
	};

	return (
		<div className="flex min-w-0 flex-col gap-8">
			<SettingsSection title="主题">
				{!loaded ? (
					<div
						className="grid animate-pulse
							grid-cols-[repeat(auto-fit,minmax(min(100%,160px),1fr))] gap-3"
						aria-busy="true"
					>
						{THEMES.map(({ value }) => (
							<Skeleton key={value} className="h-[178px] rounded-2xl" />
						))}
					</div>
				) : (
					<SettingsCards
						value={themeMode}
						onChange={(v) => handleThemeChange(v as ThemeMode)}
						className="grid-cols-[repeat(auto-fit,minmax(min(100%,160px),1fr))]"
						options={THEMES.map(({ value, label, Icon }) => ({
							value,
							label,
							icon: <Icon className="h-4 w-4" />,
							preview: <ThemePreview mode={value} />,
						}))}
					/>
				)}
			</SettingsSection>
		</div>
	);
}
