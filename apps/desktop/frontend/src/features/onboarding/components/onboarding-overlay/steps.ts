import { Cpu, Palette, ShieldCheck } from '@keyline-icons/react';
import type { OnboardingStep } from '@/lib/settings-bus';

export const CONFIG_STEPS: {
	step: Exclude<OnboardingStep, 0>;
	label: string;
	heading: string;
	Icon: typeof Cpu;
}[] = [
	{
		step: 1,
		label: '外观主题',
		heading: '外观主题',
		Icon: Palette,
	},
	{
		step: 2,
		label: '配置模型',
		heading: '配置模型',
		Icon: Cpu,
	},
	{
		step: 3,
		label: '安全与开始',
		heading: '安全与开始',
		Icon: ShieldCheck,
	},
];
