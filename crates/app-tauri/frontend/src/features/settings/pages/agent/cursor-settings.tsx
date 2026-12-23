import { Eye, Move, Target } from '@keyline-icons/react';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import { SettingRow, SettingsSection } from '@/features/settings/components';

type CursorOptions = {
	showCursor: boolean;
	smooth: boolean;
	clickFeedback: boolean;
};

export function CursorSettings({
	options,
	description,
	disabled,
	onChange,
}: {
	options?: CursorOptions;
	description: string;
	disabled: boolean;
	onChange: (key: keyof CursorOptions, value: boolean) => void;
}) {
	function row(
		key: keyof CursorOptions,
		title: string,
		detail: string,
		Icon: typeof Eye
	) {
		return (
			<SettingRow
				icon={<Icon className="size-4" />}
				title={title}
				description={detail}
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
					{row('showCursor', '显示虚拟光标', description, Eye)}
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
