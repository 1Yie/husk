import { pluginUserText } from '@/features/plugins/message';
import { invoke } from '@tauri-apps/api/core';
import { createPortal } from 'react-dom';
import {
	Plug,
	ArrowUp,
	Database,
	MessageSquare,
	Plus,
	Square,
} from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import './core-pilot.css';
import { useCoreDevice, DeviceBrowser } from './core-device';
import { CorePlugins } from './core-plugins';
import { Controls } from './core-session-controls';

export type CoreInfo = {
	pid: number;
	version: number;
	transport: string;
	managed: boolean;
	profile: string;
	workspace: string;
	config: string;
	database: string;
};
type Row = {
	archived?: boolean;
	pinned?: boolean;
	id: number;
	title: string;
	running: boolean;
};
type Snapshot = {
	session: number;
	generation: string;
	queue?: string[];
	queue_revision: number;
	question?: {
		QuestionAsked?: {
			question: string;
			request_id: number;
			options: { label: string }[];
		};
	};
	total: number;
	revision: string;
	draft?: string;
	editor_active: boolean;
	recovery_unknown_tools?: number | null;
	status?: { running: boolean; instance: number };
	approval?: {
		ApprovalRequested?: { tool_name: string; request_id: number; diff: string };
	};
	history: { role: string; content?: string }[];
};
type Memory = {
	notes: { key: string; scope: string; value: string }[];
	facts: { text: string }[];
};
export function Pilot({
	onInfo,
	sidebar,
}: { onInfo?: (info: CoreInfo) => void; sidebar?: HTMLDivElement } = {}) {
	const rpc = useCallback(function rpc<T>(
		op: string,
		args: Record<string, unknown> = {}
	) {
		return invoke<T>('core_request', { action: { op, ...args } });
	}, []);
	const [plugins, setPlugins] = useState(false);

	const [info, setInfo] = useState<CoreInfo>();
	const [networkError, setNetworkError] = useState('');
	const [older, setOlder] = useState<Snapshot>();
	const [rows, setRows] = useState<Row[]>([]);
	const [id, setId] = useState<number | null>(null);
	const [snapshot, setSnapshot] = useState<Snapshot>();
	const [memory, setMemory] = useState<Memory>();
	// The main window retains unsent text per workspace, never in localStorage.
	const [drafts, setDrafts] = useState(() => new Map<number, string>());
	function writeDraft(id: number, value: string) {
		setDrafts((old) => {
			const next = new Map(old);
			if (value) next.set(id, value);
			else next.delete(id);
			return next;
		});
	}
	const [error, setError] = useState('');
	const [archive, setArchive] = useState(false);
	const [showOptions, setShowOptions] = useState(false);
	const [busy, setBusy] = useState(false);
	const [refresh, setRefresh] = useState(0);
	const history = useRef<HTMLDivElement>(null);
	const selected = rows.find((r) => r.id === id);
	const current = snapshot?.session === id ? snapshot : undefined;
	const deviceBinding = !!info?.managed;
	const device = useCoreDevice(
		deviceBinding,
		plugins ? null : id,
		{ kind: 'diagnostic', generation: current?.generation },
		setError
	);
	const prefix =
		current &&
		older?.session === id &&
		older?.revision === current.revision &&
		older?.generation === current.generation
			? older
			: undefined;
	// The journal cursor counts visible messages. A tool result can extend
	// the page back to its issuer, so use the actual number received.
	const before = current
		? Math.max(
				0,
				(current.total ?? 0) -
					current.history.length -
					(prefix?.history.length ?? 0)
			)
		: 0;
	async function loadMore() {
		if (!current || !before || busy) return;
		setBusy(true);
		try {
			const page = await rpc<Snapshot>('inspect', { id, before });
			if (
				page.generation !== current.generation ||
				page.revision !== current.revision
			)
				throw Error('历史已更新，请重新加载');
			setOlder({
				...page,
				history: [...page.history, ...(prefix?.history ?? [])],
			});
		} catch (e) {
			setError(String(e));
		} finally {
			setBusy(false);
		}
	}
	const running = !!current?.status?.running || !!selected?.running;
	const editor = current?.editor_active;
	const question = current?.question?.QuestionAsked;
	const approval = current?.approval?.ApprovalRequested;
	const text = id === null ? '' : (drafts.get(id) ?? '');

	useEffect(() => {
		let closed = false;
		let timer: number;
		let last: string | undefined;
		async function sync() {
			try {
				const version = await rpc<string>('tick');
				if (closed) return;
				setNetworkError('');
				if (last === version) return;
				if (last && last.split(':')[0] === version.split(':')[0]) {
					if (id) {
						const draft = await rpc<string | undefined>('draft', { id });
						if (!closed)
							setSnapshot((old) =>
								old?.session === id ? { ...old, draft } : old
							);
					}
					last = version;
					return;
				}
				if (last?.split('-')[0] !== version.split('-')[0]) {
					const details = await rpc<CoreInfo>('info');
					if (closed) return;
					setInfo(details);
					onInfo?.(details);
				}
				await reload();
				last = version;
			} catch (e) {
				if (!closed) {
					last = undefined;
					setNetworkError(String(e));
				}
			} finally {
				if (!closed) timer = window.setTimeout(sync, running ? 150 : 800);
			}
		}
		async function reload() {
			const list = await rpc<Row[]>('list');
			if (closed) return;
			setRows(list);
			if (
				id === null ||
				(id && !list.some((r) => r.id === id && !!r.archived === archive))
			) {
				setSnapshot(undefined);
				setId(list.find((r) => !!r.archived === archive)?.id ?? null);
				return;
			}
			if (id === 0) {
				const result = await rpc<Memory>('memory');
				if (!closed) setMemory(result);
			} else if (id) {
				const result = await rpc<Snapshot>('inspect', { id });
				if (!closed) setSnapshot(result);
			}
		}
		void sync();
		return () => {
			closed = true;
			window.clearTimeout(timer);
		};
	}, [id, refresh, running, archive, onInfo]);
	useEffect(() => {
		const panel = history.current;
		if (panel) panel.scrollTop = panel.scrollHeight;
	}, [id, current?.revision, current?.draft]);
	async function act(op: string, args: Record<string, unknown> = {}) {
		if (busy) return;
		setBusy(true);
		setError('');
		try {
			const controlling =
				op === 'prompt' &&
				deviceBinding &&
				/^\s*\/(browser|computer)(?:\s|$)/.test(text);
			let result: { id: number; warnings?: string[] } | undefined;
			if (controlling) await device.start(text);
			else result = await rpc<{ id: number; warnings?: string[] }>(op, args);
			if (result?.warnings?.length) setError(result.warnings.join('\n'));
			if (op === 'create' && result) {
				setArchive(false);
				setPlugins(false);
				setId(result.id);
			}
			if (
				id !== null &&
				(op === 'remember' ||
					op === 'prompt' ||
					(op === 'session' &&
						['enqueue', 'answer'].includes(
							(args.command as { op: string }).op
						)))
			)
				writeDraft(id, '');
		} catch (e) {
			setError(String(e));
		} finally {
			setBusy(false);
			setRefresh((n) => n + 1);
		}
	}
	const session = (command: Record<string, unknown>) =>
		act('session', { id, generation: current?.generation, command });
	const edit = (action: string, value: string) =>
		session({ op: 'edit', action, value });
	const submit = () => {
		if (id && running && text.trim() && !editor) {
			void session(
				question
					? {
							op: 'answer',
							request_id: question.request_id,
							answer: text,
							instance: current?.status?.instance,
						}
					: { op: 'enqueue', text, request_id: crypto.randomUUID() }
			);
			return;
		}
		if (id !== null && text.trim() && !running && !editor)
			void act(
				id === 0 ? 'remember' : 'prompt',
				id === 0
					? { text }
					: {
							id,
							text,
							generation: current?.generation,
							request_id: crypto.randomUUID(),
						}
			);
	};
	const navigation = (
		<aside className="core-view">
			<header>
				<strong>Husk</strong>
				<small>Core</small>
			</header>
			<button disabled={busy} onClick={() => void act('create')}>
				<Plus />
				新会话
			</button>
			<nav>
				{rows
					.filter((row) => !!row.archived === archive)
					.map((row) => (
						<button
							key={row.id}
							aria-pressed={!plugins && id === row.id}
							onClick={() => {
								setPlugins(false);
								setId(row.id);
							}}
						>
							<MessageSquare />
							<span>
								{row.pinned ? '置顶 · ' : ''}
								{row.title || '新会话'}
							</span>
							{row.running ? ' ···' : ''}
						</button>
					))}
			</nav>
			<button
				onClick={() => {
					setPlugins(false);
					setArchive(!archive);
					setId(null);
				}}
			>
				{archive ? '返回会话' : '已归档'}
			</button>
			{info && (
				<details>
					<summary>核心信息 · PID {info.pid}</summary>
					<p>
						{info.profile} · {info.transport} v{info.version}
					</p>
					<small>工作区</small>
					<p>{info.workspace}</p>
					<small>模型配置</small>
					<p>{info.config}</p>
					<small>记忆库</small>
					<p>{info.database}</p>
					<small>设备控制</small>
					<p>
						{deviceBinding
							? '使用 /browser 或 /computer 发起单回合任务，每次本机操作均需确认。'
							: '临时测试窗口不提供设备控制。'}
					</p>
				</details>
			)}
			<button aria-pressed={plugins} onClick={() => setPlugins(true)}>
				<Plug />
				插件与 MCP
			</button>
			<button
				aria-pressed={!plugins && id === 0}
				onClick={() => {
					setPlugins(false);
					setId(0);
				}}
			>
				<Database />
				记忆库
			</button>
		</aside>
	);
	return (
		<>
			{sidebar ? createPortal(navigation, sidebar) : navigation}
			{plugins ? (
				<CorePlugins rpc={rpc} />
			) : (
				<div className="flex min-h-0 min-w-0 flex-1">
					<main className="core-view">
						<header>
							<strong>
								{id === 0 ? '记忆库' : (selected?.title ?? '工作区会话')}
							</strong>
							<small>
								{editor
									? '编辑器正在使用 · 只读'
									: running
										? '执行中'
										: '独立核心'}
							</small>
						</header>
						{current && !editor && !running && (
							<>
								<button
									className="session-settings"
									aria-expanded={showOptions}
									onClick={() => setShowOptions((v) => !v)}
								>
									{showOptions ? '收起设置' : '模型与执行设置'}
								</button>
								{showOptions && (
									<>
										<section
											className="controls"
											key={current.generation + ':edit:' + id}
										>
											<form
												onSubmit={(event) => {
													event.preventDefault();
													void edit(
														'rename',
														String(
															new FormData(event.currentTarget).get('title')
														)
													);
												}}
											>
												<input
													aria-label="会话名称"
													name="title"
													maxLength={200}
													defaultValue={selected?.title}
												/>
												<button disabled={busy}>重命名</button>
											</form>
											{!selected?.archived && (
												<button
													disabled={busy}
													onClick={() =>
														void edit('pin', String(!selected?.pinned))
													}
												>
													{selected?.pinned ? '取消置顶' : '置顶'}
												</button>
											)}
											<button
												disabled={busy}
												onClick={() =>
													void edit('archive', String(!selected?.archived))
												}
											>
												{selected?.archived ? '恢复' : '归档'}
											</button>
											<details>
												<summary>删除会话</summary>
												<button
													disabled={busy}
													onClick={() => void edit('delete', '')}
												>
													确认永久删除
												</button>
											</details>
										</section>
										<Controls
											rpc={rpc}
											key={current.generation + ':' + id}
											id={current.session}
											generation={current.generation}
											onChange={() => setRefresh((n) => n + 1)}
										/>
									</>
								)}
							</>
						)}
						<div ref={history} className="history">
							{id === null && <p>新建会话，或在编辑器中完成一轮对话。</p>}
							{id === 0 && memory && (
								<>
									<h3>个人记忆</h3>
									{memory.notes.map((n) => (
										<form
											className="note"
											key={JSON.stringify([n.scope, n.key, n.value])}
											onSubmit={(event) => {
												event.preventDefault();
												void act('replace_note', {
													scope: n.scope,
													key: n.key,
													expected: n.value,
													text: String(
														new FormData(event.currentTarget).get('text')
													),
												});
											}}
										>
											<small>
												{n.scope === 'global' ? '全局' : '工作区'} · {n.key}
											</small>
											<textarea
												name="text"
												required
												maxLength={240}
												defaultValue={n.value}
												aria-label={n.key}
											/>
											<button disabled={busy}>保存</button>
										</form>
									))}
									<h3>工作区事实</h3>
									{memory.facts.map((n, i) => (
										<p key={i}>{n.text}</p>
									))}
								</>
							)}
							{!!before && (
								<button disabled={busy} onClick={() => void loadMore()}>
									加载更早的对话
								</button>
							)}
							{current &&
								[...(prefix?.history ?? []), ...current.history]
									.filter((m) => m.role !== 'system' && m.content)
									.map((m, i) => (
										<article key={i}>
											<small>
												{m.role === 'user'
													? '你'
													: m.role === 'assistant'
														? 'Husk'
														: '工具'}
											</small>
											<p>
												{m.role === 'user'
													? pluginUserText(m.content ?? '')
													: m.content}
											</p>
										</article>
									))}
							{!running &&
								!editor &&
								current?.recovery_unknown_tools != null && (
									<section role="alert">
										上次任务中断，已恢复到最后保存的进度。
										{current.recovery_unknown_tools > 0 && (
											<>
												有 {current.recovery_unknown_tools}{' '}
												项工具操作的执行结果待确认，请先核对实际状态，避免重复执行。
											</>
										)}
									</section>
								)}
							{current?.draft && (
								<article>
									<small>Husk</small>
									<p>{current.draft}</p>
								</article>
							)}
						</div>
						{current?.queue?.map((item, i) => (
							<button
								key={i}
								disabled={busy}
								onClick={() =>
									void session({
										op: 'queue',
										revision: current.queue_revision,
										expected: current.queue,
										items: current.queue?.filter((_, j) => j !== i),
									})
								}
							>
								移出队列 · {item}
							</button>
						))}
						{question && (
							<section>
								{question.question}
								{question.options.map((option) => (
									<button
										key={option.label}
										disabled={busy}
										onClick={() =>
											void session({
												op: 'answer',
												request_id: question.request_id,
												instance: current?.status?.instance,
												answer: option.label,
											})
										}
									>
										{option.label}
									</button>
								))}
							</section>
						)}
						{networkError && (
							<section role="alert">正在重连 · {networkError}</section>
						)}
						{error && (
							<button role="alert" onClick={() => setError('')}>
								{error}
							</button>
						)}
						{device.controls}
						{approval && current?.status && (
							<section>
								<strong>工具审批 · {approval.tool_name}</strong>
								<pre>{approval.diff}</pre>
								{[false, true].map((approved) => (
									<button
										key={String(approved)}
										disabled={busy}
										onClick={() =>
											void act('decide', {
												id,
												generation: current.generation,
												instance: current.status?.instance,
												request_id: approval.request_id,
												approved,
											})
										}
									>
										{approved ? '允许一次' : '拒绝'}
									</button>
								))}
							</section>
						)}
						{editor ? (
							<footer>在编辑器中关闭此会话后，可在这里继续。</footer>
						) : (
							id !== null &&
							(id === 0 || current) && (
								<footer>
									<textarea
										value={text}
										disabled={busy}
										rows={2}
										placeholder={
											id === 0
												? '添加记忆…'
												: question
													? '回答问题…'
													: running
														? '回车加入队列…'
														: '发送消息…'
										}
										onChange={(e) => writeDraft(id, e.target.value)}
										onKeyDown={(e) => {
											if (
												e.key === 'Enter' &&
												!e.shiftKey &&
												!e.nativeEvent.isComposing
											) {
												e.preventDefault();
												submit();
											}
										}}
									/>
									{running ? (
										<button
											aria-label="停止"
											disabled={busy || !current?.status}
											onClick={() =>
												void act('cancel', {
													id,
													generation: current?.generation,
													instance: current?.status?.instance,
												})
											}
										>
											<Square />
										</button>
									) : (
										<button
											aria-label="发送"
											disabled={!text.trim() || busy}
											onClick={submit}
										>
											<ArrowUp />
										</button>
									)}
								</footer>
							)
						)}
					</main>
					{device.turn?.browser && info && (
						<DeviceBrowser
							key={device.turn.key}
							root={info.workspace}
							page={device.turn.key}
						/>
					)}
				</div>
			)}
		</>
	);
}
