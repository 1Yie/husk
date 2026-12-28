import { displayToolLabel } from '@/features/chat/components/tool-chips/display-label';
import {
	scriptToolStatus,
	type ScriptToolStatus,
} from '@/lib/agent-ipc/code-mode';
import { useEffect, useState } from 'react';

type Options = {
	active_provider: string;
	active_model: string;
	active_thinking_level?: string;
	active_fast_mode: string;
	active_permission_mode: string;
	permission_modes: string[];
	active_agent_mode: string;
	config_path: string;
	configured: boolean;
	models: {
		provider: string;
		model: string;
		name: string;
		reasoning: boolean;
		available_levels: string[];
		supports_fast_mode: boolean;
		supports_ultra_fast_mode: boolean;
	}[];
};
type Execution = ScriptToolStatus & {
	fallback_reason?: string;
	fallback_detail?: string;
	view_id?: string;
	revision: number;
	view?: { publication?: string };
};
const labels: Record<string, string> = {
	default: 'Default',
	readOnly: 'Read Only',
	acceptEdits: 'Accept Edits',
	auto: 'Auto',
	dontAsk: "Don't Ask",
	bypassPermissions: 'Full Access',
	build: 'Build',
	plan: 'Plan',
	goal: 'Goal',
	off: 'Off',
	fast: 'Fast',
	ultra_fast: 'Ultra Fast',
};
export function Controls({
	rpc,
	id,
	generation,
	onChange,
}: {
	rpc: <T>(op: string, args: Record<string, unknown>) => Promise<T>;
	id: number;
	generation: string;
	onChange: () => void;
}) {
	const [options, setOptions] = useState<Options>();
	const [execution, setExecution] = useState<Execution>();
	const [error, setError] = useState('');
	const [busy, setBusy] = useState(false);
	const send = <T,>(command: Record<string, unknown>) =>
		rpc<T>('session', { id, generation, command });
	async function update(command?: Record<string, unknown>) {
		setBusy(true);
		setError('');
		try {
			if (command) await send(command);
			const state = await send<Execution>({ op: 'execution' });
			setExecution(state);
			setOptions(await send<Options>({ op: 'options' }));
			if (command) onChange();
		} catch (e) {
			setError(String(e));
		} finally {
			setBusy(false);
		}
	}
	useEffect(() => {
		void update();
	}, []);
	const model = options?.models.find(
		(m) =>
			m.provider === options.active_provider && m.model === options.active_model
	);
	function select(
		title: string,
		key: string,
		chosen: string | undefined,
		values: string[]
	) {
		return (
			<label>
				{title}
				<select
					disabled={busy}
					value={chosen ?? ''}
					onChange={(e) => {
						const value = e.target.value;
						void update({ op: 'configure', key, value });
					}}
				>
					{(!chosen || !values.includes(chosen)) && (
						<option value={chosen ?? ''} disabled>
							{chosen ?? 'Default'}
						</option>
					)}
					{values.map((value) => (
						<option key={value} value={value}>
							{labels[value] ?? value}
						</option>
					))}
				</select>
			</label>
		);
	}
	return (
		<section className="controls">
			{options && (
				<>
					{options.configured ? (
						<label>
							模型
							<select
								disabled={busy}
								value={model ? options.models.indexOf(model) : -1}
								onChange={(e) => {
									const choice = options.models[Number(e.target.value)];
									void update({
										op: 'configure',
										key: 'model',
										provider: choice.provider,
										value: choice.model,
									});
								}}
							>
								{options.models.map((m, i) => (
									<option value={i} key={i}>
										{m.provider} / {m.name || m.model}
									</option>
								))}
							</select>
						</label>
					) : (
						<p>请在 {options.config_path} 配置模型并刷新。</p>
					)}
					{select('模式', 'mode', options.active_agent_mode, [
						'build',
						'plan',
						'goal',
					])}
					{select(
						'权限',
						'permission',
						options.active_permission_mode,
						options.permission_modes
					)}
					{model?.reasoning &&
						select(
							'思考',
							'thinking',
							options.active_thinking_level,
							model.available_levels
						)}
					{(model?.supports_fast_mode || model?.supports_ultra_fast_mode) &&
						select('速度', 'speed', options.active_fast_mode, [
							'off',
							...(model.supports_fast_mode ? ['fast'] : []),
							...(model.supports_ultra_fast_mode ? ['ultra_fast'] : []),
						])}
				</>
			)}
			{execution && (
				<>
					<label>
						<input
							type="checkbox"
							checked={scriptToolStatus(execution).requested}
							disabled={busy}
							onChange={(e) =>
								void update({ op: 'script_tool', enabled: e.target.checked })
							}
						/>
						脚本工具（{displayToolLabel('codemode')}）
					</label>
					<small>
						当前状态 ·{' '}
						{scriptToolStatus(execution).enabled ? '已开启' : '未开启'}{' '}
						{execution.fallback_detail ?? execution.fallback_reason}
					</small>
					{execution.view_id &&
						!['none', 'closed', 'published', 'discarded'].includes(
							execution.view?.publication ?? 'none'
						) && (
							<p>
								待处理变更 · {execution.view_id}
								{['publish', 'discard'].map((decision) => (
									<button
										disabled={busy}
										key={decision}
										onClick={() => {
											if (
												window.confirm(
													(decision === 'publish' ? '发布' : '丢弃') +
														'该工作区的待处理变更？'
												)
											)
												void update({
													op: 'resolve',
													decision,
													view_id: execution.view_id,
													revision: execution.revision,
												});
										}}
									>
										{decision === 'publish' ? '发布' : '丢弃'}
									</button>
								))}
							</p>
						)}
				</>
			)}
			<button disabled={busy} onClick={() => void update()}>
				刷新
			</button>
			{error && <p role="alert">{error}</p>}
		</section>
	);
}
