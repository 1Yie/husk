import type { ReleaseSlides } from '../types';
import { CursorPreview } from '../components/cursor-preview';
import { BrowserPreview } from '../components/browser-preview';
import { OrchPreview } from '../components/orch-preview';

export default [
	{
		title: '用自然语言\n直接操控桌面应用',
		description:
			'全新电脑控制能力上线。智能体可以观察当前界面、识别控件，并在你的授权下完成跨应用操作。',
		primaryAction: {
			label: '立即体验',
			kind: 'draft',
			prefill: '/computer ',
		},
		media: { kind: 'preview', component: CursorPreview },
	},
	{
		title: '内置智能浏览器\n自动化完成流水线',
		description:
			'智能体可直接操控内置浏览器，串联浏览、提取与操作步骤，自动化完成流水线工作。',
		primaryAction: {
			label: '立即体验',
			kind: 'draft',
			prefill: '/browser ',
			dock: 'browser',
		},
		media: { kind: 'preview', component: BrowserPreview },
	},
	{
		title: '智能编排器\n按角色自动调度模型',
		description:
			'配置角色路由后，系统会根据任务自动分派不同模型协作执行，兼顾效果与成本。',
		primaryAction: {
			label: '前往设置',
			kind: 'settings',
			page: 'orch',
		},
		media: { kind: 'preview', component: OrchPreview },
	},
] as const satisfies ReleaseSlides;
