// 智能体 panes — one page per nav item under the 「智能体」 group.
import { useEffect, useState, useRef, useCallback } from 'react';
import { onCoreChange } from '@/lib/agent-ipc/events';
import { type AgentOverview, getAgentOverview } from '@/lib/agent-ipc/sessions';
import { InstructionsPane } from '@/features/settings/pages/agent/instructions/index';
import { RulesPane } from '@/features/settings/pages/agent/rules/index';
import { ModelPane } from '@/features/settings/pages/agent/model/index';
import { MemoryPane } from '@/features/settings/pages/agent/memory/index';
import { SkillsPane } from '@/features/settings/pages/agent/skills/index';
import { PluginsPane } from '@/features/settings/pages/agent/plugins/index';
import { ControlPane } from './control';
import { McpPane } from '@/features/settings/pages/agent/mcp/index';
import { SubagentPane } from '@/features/settings/pages/agent/subagent/index';

export type AgentTab =
	| 'instructions'
	| 'rules'
	| 'model'
	| 'memory'
	| 'skills'
	| 'plugins'
	| 'control'
	| 'mcp'
	| 'subagent';

/* ============================ 入口 ============================ */

export function AgentSettings({
	tab,
	initialModelTab,
}: {
	tab: AgentTab;
	initialModelTab?: 'model' | 'orch';
}) {
	const [ov, setOv] = useState<AgentOverview | null>(null);

	const pending = useRef(0);
	const reload = useCallback(() => {
		const turn = ++pending.current;
		void getAgentOverview()
			.then((overview) => {
				if (turn === pending.current) setOv(overview);
			})
			.catch(() => {});
	}, []);
	useEffect(() => {
		reload();
		const off = onCoreChange(({ control }) => {
			if (control === 'plugins' || control === 'workspace') reload();
		});
		return () => {
			pending.current++;
			void off.then((stop) => stop());
		};
	}, [reload]);

	// Each pane decides for itself which part waits on `ov` — the frame, the
	// headers and the controls stay usable while the overview is in flight.
	return (
		<div className="flex w-full flex-col gap-8">
			{tab === 'instructions' && <InstructionsPane />}
			{tab === 'rules' && <RulesPane ov={ov} reload={reload} />}
			{tab === 'model' && (
				<ModelPane ov={ov} reload={reload} initialTab={initialModelTab} />
			)}
			{tab === 'memory' && <MemoryPane />}
			{tab === 'skills' && <SkillsPane ov={ov} reload={reload} />}
			{tab === 'plugins' && <PluginsPane ov={ov} onReload={reload} />}
			{tab === 'control' && <ControlPane />}
			{tab === 'mcp' && <McpPane ov={ov} onReload={reload} />}
			{tab === 'subagent' && <SubagentPane ov={ov} reload={reload} />}
		</div>
	);
}
