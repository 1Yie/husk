import { useState } from 'react';
import type { FastTier } from '@/lib/agent-ipc';
import { createRoot } from 'react-dom/client';
import { ModelPicker } from '../../src/features/chat/components/composer-bar/model-picker';
import type { OrchMode } from '../../src/lib/agent-ipc/sessions';
import { TooltipProvider } from '../../src/components/ui/tooltip';
import '../../src/index.css';

const query = new URLSearchParams(location.search);
document.documentElement.classList.toggle(
	'dark',
	query.get('theme') === 'dark'
);
if (query.has('font'))
	document.documentElement.style.setProperty('--husk-ui-font', 'Georgia');
const noReasoning = query.has('noReasoning');
const levels = noReasoning
	? []
	: [
			{ value: 'low', token: 'Low' },
			{ value: 'medium', token: 'Med' },
			{ value: 'high', token: 'High' },
			{ value: 'xhigh', token: 'Xhigh' },
		];

function Fixture() {
	const [fast, setFast] = useState<FastTier>('off');
	const [pending, setPending] = useState(false);
	const [mode, setMode] = useState<OrchMode>('off');
	const [thinking, setThinking] = useState('xhigh');
	const [selection, setSelection] = useState({
		provider: query.has('providers') ? 'OpenAI' : 'test',
		model: 'model-a',
	});
	return (
		<main className="flex h-full flex-col justify-between gap-6 p-4">
			<input aria-label="其他输入" placeholder="点击此处检查菜单关闭与焦点" />
			<div
				className={
					query.has('room') ? 'flex justify-end pr-64' : 'flex justify-end'
				}
			>
				<ModelPicker
					activeModel={selection.model}
					activeProvider={selection.provider}
					models={
						query.has('providers')
							? [
									{
										provider: 'Command Code',
										name: 'DeepSeek V4.1 Flash',
										model: 'deepseek/deepseek-v4.1-flash',
									},
									{ provider: 'Hezubus', model: 'gpt-6.2-sol' },
									{ provider: 'OpenAI', name: 'GPT 6 Astra', model: 'model-a' },
									{
										provider: 'OpenAI',
										name: 'GPT 6 Luna',
										model: 'gpt-6-luna',
									},
									{
										provider: 'OpenAI',
										name: 'Long context / extended reasoning model preview',
										model: 'long-context-reasoning-preview-extended',
									},
								]
							: [
									{
										provider: 'test',
										model: 'model-a',
										name: query.has('long')
											? '用户配置的很长的快速推理模型名称 / A long custom model name'
											: 'GPT 6 Astra',
										supports_fast_mode: !query.has('ultra-only'),
										supports_ultra_fast_mode:
											query.has('ultra') || query.has('ultra-only'),
									},
									...Array.from(
										{ length: query.has('many') ? 30 : 0 },
										(_, i) => ({
											provider: 'test',
											model: 'sample-' + i,
										})
									),
								]
					}
					orch={{
						mode,
						configured: true,
						pending: false,
						select: async (next) => setMode(next),
					}}
					onSelectModel={async (provider, model) => {
						setSelection({ provider, model });
						setMode('off');
					}}
					hasReasoning={!noReasoning}
					activeThinkingLevel={thinking}
					effectiveThinkingLevels={levels}
					onSelectThinkingLevel={async (level) => setThinking(level)}
					activeFastMode={fast}
					animateFastMode
					fastModePending={pending}
					onSelectFastMode={async (tier) => {
						if (pending) throw new Error('duplicate tier change');
						if (query.has('pending')) {
							setPending(true);
							await new Promise<void>((resolve) =>
								window.addEventListener('acknowledge', () => resolve(), {
									once: true,
								})
							);
						}
						setFast(tier);
						setPending(false);
					}}
					density={query.has('long') ? 'tight' : 'full'}
				/>
			</div>
		</main>
	);
}

createRoot(document.getElementById('root')!).render(
	<TooltipProvider>
		<Fixture />
	</TooltipProvider>
);
