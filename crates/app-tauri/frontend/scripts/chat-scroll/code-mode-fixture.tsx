import { createRoot } from 'react-dom/client';
import { useEffect, useState } from 'react';
import '../../src/index.css';
import { TooltipProvider } from '@/components/ui/tooltip';
import { ChatStream } from '@/features/chat/components/chat-stream';
import { ComposerBar } from '@/features/chat/components/composer-bar';
import { applyEvents } from '@/features/chat/hooks/apply-event';
import { emptyView } from '@/features/chat/hooks/stream-view';
import { viewFromHistory } from '@/features/chat/hooks/view-from-history';
import { useAgentStore } from '@/stores/agent-store';
import type { ChatMessage, UiEvent } from '@/types';
import { programEvent, root, scenario } from './code-mode-tauri';

function makeView(session = 7) {
	if (
		scenario === 'script' ||
		scenario === 'script-running' ||
		scenario === 'script-tools'
	) {
		const script = {
			name: 'codemode',
			call_id: 'outer',
			parent: null,
			child_id: null,
		};
		const source =
			scenario === 'script-tools'
				? [
						'await tools.smart_grep({ pattern: "workspace" });',
						'for (const path of [".", "crates"]) await tools.list_dir({ path });',
						'await tools.smart_read({ path: "Cargo.toml" });',
						'await tools.list_dir({ path: "crates/app-tauri/frontend/src" });',
						'return await tools.smart_read({ path: "README.md" });',
					].join('\n')
				: [
						'const results = await Promise.all([',
						'  tools.smart_read({ path: "README.md" }),',
						'  tools.smart_read({ path: "Cargo.toml" }),',
						']);',
						'return results.map(file => file.split("\\n")[0]);',
					].join('\n');
		const events: UiEvent[] = [
			{
				UserPrompt:
					scenario === 'script-tools'
						? '查看项目结构和工作区清单'
						: '看看项目说明和工作区清单的第一行',
			},
			{ ToolCallStarted: { ...script, args_preview: source } },
		];
		const calls =
			scenario === 'script-tools'
				? [
						['smart_grep', 'workspace'],
						['list_dir', '.'],
						['list_dir', 'crates'],
						['smart_read', 'Cargo.toml'],
						['list_dir', 'crates/app-tauri/frontend/src'],
						['smart_read', 'README.md'],
					]
				: [
						['smart_read', 'README.md'],
						['smart_read', 'Cargo.toml'],
					];
		for (const [name, path] of calls) {
			const child = {
				name,
				call_id: path,
				parent: 'outer',
				child_id: null,
			};
			if (scenario === 'script-running' && path === 'Cargo.toml') {
				events.push(
					{ StateChanged: 'Acting' },
					{ ToolCallStarted: { ...child, args_preview: path } }
				);
				return applyEvents(emptyView(), events);
			}
			events.push(
				{ ToolCallStarted: { ...child, args_preview: path } },
				{
					ToolCallFinished: {
						...child,
						ok: true,
						content: '完整读取内容',
						ui_type: undefined,
					},
				}
			);
		}
		events.push({
			ToolCallFinished: {
				...script,
				ok: true,
				ui_type: undefined,
				content: 'Script completed\nWall time: 0.23s\n["# Husk","[workspace]"]',
			},
		});
		return applyEvents(emptyView(), events);
	}
	const ids =
		scenario === 'concurrent'
			? ['a', 'b']
			: [session === 7 ? 'a' : 'other-session'];
	const payloads = ids.map((id) => programEvent(id, session));
	if (
		!scenario.startsWith('approval') &&
		scenario !== 'concurrent' &&
		scenario !== 'queued' &&
		scenario !== 'repeated-failures'
	) {
		const history: ChatMessage[] = [{ role: 'user', content: '运行一个程序' }];
		for (const payload of payloads)
			history.push(
				{
					role: 'assistant',
					content: '',
					tool_calls: [
						{
							id: payload.identity.call_id,
							type: 'function',
							function: { name: 'code_mode', arguments: '{}' },
						},
					],
				},
				{
					role: 'tool',
					tool_call_id: payload.identity.call_id,
					content: JSON.stringify({
						ui: scenario === 'missing-ui' ? undefined : payload,
					}),
					is_error: payload.ok === false,
				}
			);
		if (scenario === 'virtual')
			for (let index = 0; index < 85; index++)
				history.push(
					{ role: 'user', content: `后续提问 ${index}` },
					{
						role: 'assistant',
						content: `后续回复 ${index}。${'用于真实虚拟卸载的文本。'.repeat(20)}`,
					}
				);
		return viewFromHistory(history, null, 0);
	}
	const events: UiEvent[] = [
		{ UserPrompt: '运行一个程序' },
		{ StateChanged: 'Acting' },
	];
	for (const payload of payloads)
		events.push({
			[scenario === 'queued' ? 'ToolCallQueued' : 'ToolCallStarted']: {
				name: 'code_mode',
				args_preview: '',
				call_id: payload.identity.call_id,
				parent: null,
				child_id: null,
			},
		} as UiEvent);
	if (scenario !== 'queued')
		for (const payload of payloads) {
			if (scenario === 'repeated-failures') {
				for (const id of [1, 2, 3])
					events.push({
						Custom: {
							kind: 'code_mode.progress',
							payload: {
								...payload,
								phase: 'progress',
								ok: null,
								display: {
									...payload.display!,
									stage: 'execution.running',
									operation: {
										...payload.display!.operation!,
										id,
									},
								},
							},
						},
					});
			}
			events.push({
				Custom: {
					kind: 'code_mode.progress',
					payload: scenario.startsWith('approval')
						? { ...payload, request_id: 41 }
						: payload,
				},
			});
		}
	if (scenario === 'concurrent')
		for (const id of ids)
			events.push({
				ToolCallStarted: {
					name: 'list_dir',
					args_preview: `folder-${id}`,
					call_id: `inner-${id}`,
					parent: 'code_mode',
					child_id: null,
				},
			});
	if (scenario.startsWith('approval')) {
		events.push(
			{
				ApprovalRequested: {
					request_id: 41,
					tool_name: 'process.run',
					diff: 'process.run("echo", ["hello"])',
					fuzzy: false,
					actions:
						scenario === 'approval-actions'
							? [
									{
										id: 'grant-directory',
										label: '允许访问',
										description: '授予本目录访问权限',
									},
								]
							: undefined,
				},
			},
			{
				StateChanged: {
					AwaitingToolConfirmation: {
						tool_name: 'process.run',
						diff_summary: '运行子进程',
					},
				},
			}
		);
		if (scenario === 'approval-timeout')
			events.push({ ApprovalTimedOut: { request_id: 41 } });
	}
	return applyEvents(emptyView(), events);
}

function Fixture() {
	const [session, setSession] = useState(7);
	const [view, setView] = useState(() => makeView());
	const [mounted, setMounted] = useState(true);
	useEffect(() => {
		if (scenario === 'pending' || scenario === 'drain')
			useAgentStore.getState().setCodeMode(root, session, {
				root,
				session_id: session,
				execution_strategy: 'code_mode',
				runtime_available: true,
				revision: 1,
				view_id: 'view-fixture',
				view: { publication: 'pending' },
				drain_pending: scenario === 'drain',
			});
		window.__codeModeFixture = {
			switchSession: () => {
				setSession(8);
				setView(makeView(8));
			},
			lateProgress: () =>
				setView((value) =>
					applyEvents(value, [
						{
							Custom: {
								kind: 'code_mode.progress',
								payload: {
									...programEvent('a', session),
									display: {
										...programEvent('a', session).display!,
										stage: 'execution.running',
									},
								},
							},
						},
					])
				),
			unmount: () => setMounted(false),
			remount: () => setMounted(true),
		};
		window.__codeModeDecision = (decision) => {
			setView((value) => ({
				...value,
				state: 'Acting',
				items: value.items.map((item) =>
					item.kind === 'tool' &&
					item.approval?.requestId === decision.request_id
						? {
								...item,
								approval: {
									...item.approval,
									resolved: true,
									approved: decision.approved,
								},
							}
						: item.kind === 'approval' && item.requestId === decision.request_id
							? { ...item, resolved: true, approved: decision.approved }
							: item
				),
			}));
		};
	}, [session]);
	return (
		<TooltipProvider>
			<div
				style={{
					width: '100vw',
					height: '100dvh',
					display: 'flex',
					flexDirection: 'column',
				}}
			>
				<div
					style={{
						position: 'relative',
						display: 'flex',
						flex: 1,
						minHeight: 0,
					}}
				>
					{mounted && (
						<ChatStream
							view={view}
							sessionKey={`${root}:${session}`}
							workspaceRoot={root}
							bottomPad={24}
							suppressPills
						/>
					)}
				</div>
				{scenario.startsWith('approval') && (
					<ComposerBar
						view={view}
						workspaceRoot={root}
						sessionKey={`${root}:${session}`}
					/>
				)}
			</div>
		</TooltipProvider>
	);
}
createRoot(document.getElementById('root')!).render(<Fixture />);
