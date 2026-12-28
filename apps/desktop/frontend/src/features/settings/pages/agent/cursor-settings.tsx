import { Eye, Move, Target } from '@keyline-icons/react';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import { SettingRow, SettingsSection } from '@/features/settings/components';
import { CursorPreview } from './cursor-preview';

export type CursorOptions = {
	showCursor: boolean;
	smooth: boolean;
	clickFeedback: boolean;
};

export function CursorSettings({
	browser,
	computer,
	unavailable,
	disabled,
	onChange,
}: {
	browser?: CursorOptions;
	computer?: CursorOptions;
	unavailable: boolean;
	disabled: boolean;
	onChange: (key: keyof CursorOptions, value: boolean) => void;
}) {
	const options =
		browser && computer
			? {
					showCursor: browser.showCursor || computer.showCursor,
					smooth: browser.smooth || computer.smooth,
					clickFeedback: browser.clickFeedback || computer.clickFeedback,
				}
			: unavailable
				? (browser ?? computer)
				: undefined;
	if (unavailable && !options) return null;
	function row(
		key: keyof CursorOptions,
		title: string,
		detail: string,
		Icon: typeof Eye
	) {
		const mixed = browser && computer && browser[key] !== computer[key];
		return (
			<SettingRow
				icon={<Icon className="size-4" />}
				title={title}
				description={
					mixed
						? `当前仅${browser[key] ? '浏览器' : '电脑控制'}开启，修改后两端同步`
						: detail
				}
			>
				{options ? (
					<Switch
						aria-label={title}
						checked={options[key]}
						disabled={disabled || (key !== 'showCursor' && !options.showCursor)}
						onCheckedChange={(value) => onChange(key, value)}
					/>
				) : (
					<SkeletonControl kind="switch" />
				)}
			</SettingRow>
		);
	}
	return (
		<SettingsSection title="虚拟光标">
			<KvList>
				<KvListContent>
					<CursorPreview
						{...options}
						loading={!options}
						disabled={disabled}
					/>
					{row(
						'showCursor',
						'显示虚拟光标',
						'在网页和桌面上标出智能体的操作位置',
						Eye
					)}
					{row(
						'smooth',
						'平滑移动',
						'让光标从上一个位置滑向下一个操作点',
						Move
					)}
					{row(
						'clickFeedback',
						'点击反馈',
						'点击成功后，光标短暂缩小并显示波纹',
						Target
					)}
				</KvListContent>
			</KvList>
		</SettingsSection>
	);
}
