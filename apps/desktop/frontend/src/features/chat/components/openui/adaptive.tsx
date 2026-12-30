import {
	useContext,
	useEffect,
	useMemo,
	useRef,
	useState,
	useSyncExternalStore,
} from 'react';
import { evaluateRoot } from '@openuidev/lang-core';
import {
	Renderer,
	useRendererQuery,
	type ActionEvent,
	type OpenUIError,
} from '@openuidev/react-lang';
import { ThemeProvider } from '@openuidev/react-components/theme';
import '@openuidev/react-ui/styles/index.css';
import './adaptive.css';
import { Button, buttonVariants } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';
import { RotateCcw } from '@keyline-icons/react';
import { huskTheme } from './theme';
import { webAddress, useWorkspaceNavigation } from '@/lib/workspace-navigation';
import { BlockIndex, StepHistory } from '../chat-stream/history-state';
import { mapInterfaces } from './protocol';
import {
	OpenUISession,
	sessionTools,
	projections,
	type QueryName,
	type UISession,
} from './session';
import { hydrate, persist, readable, resolveProgram } from './program';
import { library } from './library';

import { parser } from './recovery';
export function plainProgram(source: string) {
	try {
		if (source.length > 65536) return;
		const result = parser.parse(source);
		const root = evaluateRoot(result, {
			library,
			store: null,
			ctx: {
				getState: (name) => result.stateDeclarations[name],
				resolveRef: () => undefined,
			},
		});
		return readable(root) || undefined;
	} catch {
		return undefined;
	}
}
export function copyPrograms(text: string, session: UISession | null) {
	return mapInterfaces(text, (body, language) => {
		try {
			const program = resolveProgram(
				session,
				undefined,
				null,
				body,
				language === 'openui-patch'
			);
			return plainProgram(program.source);
		} catch {
			return undefined;
		}
	});
}
function subscribeTheme(update: () => void) {
	const observer = new MutationObserver(update);
	observer.observe(document.documentElement, {
		attributes: true,
		attributeFilter: ['class'],
	});
	return () => observer.disconnect();
}
interface Review {
	text: string;
	url?: string;
	resolve?: () => void;
	reject?: (reason: Error) => void;
}
function messageFor(event: ActionEvent) {
	const describe = (state: Record<string, unknown>): string =>
		Object.entries(state)
			.map(([key, field]) => {
				const name = key.replace(/^\$/, '');
				if (
					field &&
					typeof field === 'object' &&
					!Array.isArray(field) &&
					!('value' in field)
				)
					return describe(field as Record<string, unknown>);
				const value =
					field && typeof field === 'object' && 'value' in field
						? field.value
						: field;
				if (value == null) return '';
				return (
					name +
					'：' +
					(typeof value === 'object' ? JSON.stringify(value) : String(value))
				);
			})
			.filter(Boolean)
			.join('\n');
	const fields = event.formState ? describe(event.formState) : '';
	return [
		event.humanFriendlyMessage,
		typeof event.params.context === 'string' ? event.params.context : '',
		fields,
	]
		.filter(Boolean)
		.join('\n\n');
}
interface Props {
	code: string;
	patch: boolean;
	streaming: boolean;
	plain: boolean;
}
export default function Adaptive({ code, patch, streaming, plain }: Props) {
	const session = useContext(OpenUISession);
	const step = useContext(StepHistory)?.id;
	const block = useContext(BlockIndex);
	const program = useMemo(() => {
		try {
			if (streaming) return { source: code, key: null, inherited: undefined };
			return resolveProgram(session, step, block, code, patch);
		} catch (e) {
			return { error: String(e) };
		}
	}, [session, step, block, code, patch, streaming]);
	if (streaming && patch) return <div role="status">正在更新界面…</div>;
	if ('error' in program)
		return streaming ? (
			<div role="status">正在生成界面…</div>
		) : (
			<details>
				<summary>{program.error} · 查看原文</summary>
				<pre>{code}</pre>
			</details>
		);
	if (plain)
		return (
			<div className="hui-plain">{plainProgram(program.source) || code}</div>
		);
	return (
		<Interface
			key={program.key ?? (streaming ? 'live' : code)}
			source={program.source}
			storageKey={program.key}
			inherited={program.inherited}
			streaming={streaming}
		/>
	);
}
function Interface({
	source,
	storageKey,
	inherited,
	streaming,
}: {
	source: string;
	storageKey: string | null;
	inherited?: Record<string, unknown>;
	streaming: boolean;
}) {
	const session = useContext(OpenUISession);
	const navigation = useWorkspaceNavigation();
	const dark = useSyncExternalStore(
		subscribeTheme,
		() => document.documentElement.classList.contains('dark'),
		() => false
	);
	const [initial, setInitial] = useState(
		() => hydrate(storageKey, source) ?? inherited
	);
	const [edited, setEdited] = useState(
		Boolean(initial && Object.keys(initial).length)
	);
	const [revision, setRevision] = useState(0);
	const [errors, setErrors] = useState<OpenUIError[]>([]);
	const [issue, setIssue] = useState('');
	const { plan, queries } = useMemo(() => {
		const queries: QueryName[] = [];
		if (streaming || !(source.includes('Query') || source.includes('Mutation')))
			return { queries };
		const parsed = parser.parse(source);
		for (const { toolAST } of parsed.queryStatements) {
			if (toolAST?.k !== 'Str' || !Object.hasOwn(projections, toolAST.v))
				return { queries: [], plan: '查询只能读取当前会话公开的数据' };
			const name = toolAST.v as QueryName;
			if (!queries.includes(name)) queries.push(name);
		}
		if (
			parsed.mutationStatements.some(
				(m) =>
					m.toolAST?.k !== 'Str' ||
					!['ask_agent', 'request_tool'].includes(m.toolAST.v)
			)
		)
			return { queries: [], plan: '此写入操作需要通过当前会话发起' };
		return { queries };
	}, [source, streaming]);
	const [review, setReview] = useState<Review>();
	const [notice, setNotice] = useState('');
	const [sending, setSending] = useState(false);
	const pending = useRef<Review | undefined>(undefined);
	const busy = useRef(false);
	const timeout = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
	const draft = useRef<Record<string, unknown> | undefined>(undefined);
	useEffect(() => {
		const flush = () => {
			clearTimeout(timeout.current);
			if (draft.current) persist(storageKey, source, draft.current);
			draft.current = undefined;
		};
		if (!streaming) window.addEventListener('pagehide', flush);
		return () => {
			window.removeEventListener('pagehide', flush);
			flush();
			pending.current?.reject?.(Error('界面已关闭'));
			pending.current = undefined;
		};
	}, [storageKey, source, streaming]);
	function request(next: Review) {
		if (
			streaming ||
			pending.current ||
			!next.text.trim() ||
			next.text.length > 16000
		) {
			const error = Error('无法提交，请检查内容或先处理当前请求');
			next.reject?.(error);
			setNotice(error.message);
			return;
		}
		pending.current = next;
		setReview(next);
		setNotice('');
	}
	function link(raw: string) {
		const url = webAddress(raw);
		if (!url || !navigation) {
			setNotice('无法打开此链接');
			return;
		}
		request({ text: url, url });
	}
	function onAction(event: ActionEvent) {
		if (event.type === 'continue_conversation')
			request({ text: messageFor(event) });
		else if (event.type === 'open_url') link(String(event.params.url));
		else setNotice('此操作不可用');
	}
	async function approve() {
		if (!review || busy.current || !review.text.trim()) return;
		if (!review.url && review.text.trimStart().startsWith('/')) {
			setNotice('请在输入框中手动运行斜杠命令');
			return;
		}
		busy.current = true;
		setSending(true);
		try {
			if (review.url) navigation?.openWeb(review.url);
			else {
				if (!session) throw Error('请在原会话中发送');
				await session.send(review.text);
			}
			review.resolve?.();
			pending.current = undefined;
			setReview(undefined);
			setNotice(review.url ? '已打开链接' : '已发送至当前会话');
		} catch (e) {
			setNotice(String(e));
		} finally {
			busy.current = false;
			setSending(false);
		}
	}
	const tools = sessionTools(
		session,
		(text) =>
			new Promise<void>((resolve, reject) => request({ text, resolve, reject }))
	);
	return (
		<section
			className="hui-adaptive"
			aria-label="交互式回答"
			aria-busy={streaming}
			onClickCapture={(e) => {
				const a = (e.target as Element).closest('a');
				if (a) {
					e.preventDefault();
					e.stopPropagation();
					link(a.getAttribute('href') ?? '');
				}
			}}
		>
			<ThemeProvider
				lightTheme={huskTheme}
				mode={dark ? 'dark' : 'light'}
				cssSelector=".hui-adaptive"
			>
				<div className="hui-content" inert={streaming}>
					<Renderer
						key={revision}
						library={library}
						response={source}
						isStreaming={streaming}
						initialState={initial}
						onStateUpdate={(state) => {
							if (streaming || !storageKey) return;
							setEdited(true);
							draft.current = state;
							clearTimeout(timeout.current);
							timeout.current = setTimeout(() => {
								persist(storageKey, source, state);
								draft.current = undefined;
							}, 200);
						}}
						onAction={onAction}
						toolProvider={plan || streaming ? null : tools}
						publishObservability={false}
						onParseResult={(result) => {
							if (streaming || !result) return;
							setIssue(
								result.meta.incomplete
									? '生成中断，当前只显示已完成的内容'
									: result.meta.unresolved.length
										? '缺少定义：' + result.meta.unresolved.join('、')
										: !result.root && !result.rootExpression
											? '没有可显示的根组件'
											: ''
							);
						}}
						onError={(items) =>
							setErrors(items.filter((e) => e.severity !== 'warning'))
						}
					>
						<Renderer.Content />
						{queries.length > 0 && session && (
							<SessionRefresh session={session} queries={queries} />
						)}
						<Renderer.QueryLoading>
							<span role="status">正在读取数据…</span>
						</Renderer.QueryLoading>
						<Renderer.QueryError>
							<Renderer.Retry
								className={buttonVariants({ variant: 'outline', size: 'sm' })}
							>
								重新读取
							</Renderer.Retry>
						</Renderer.QueryError>
					</Renderer>
				</div>
			</ThemeProvider>
			{!streaming && (plan || issue || errors.length > 0) && (
				<details className="hui-errors">
					<summary>部分内容无法显示 · 查看详情</summary>
					{plan && <p>{plan}</p>}
					{issue && <p>{issue}</p>}
					{errors.map((e, i) => (
						<p key={i}>{e.message}</p>
					))}
					<pre>{source}</pre>
					{session && (
						<Button
							variant="outline"
							size="sm"
							type="button"
							onClick={() =>
								request({
									text:
										'请修复上一个 OpenUI 界面并返回完整界面。\n' +
										[plan, issue, ...errors.map((e) => e.message)]
											.filter(Boolean)
											.join('\n'),
								})
							}
						>
							请求修复
						</Button>
					)}
				</details>
			)}
			{review && (
				<div className="hui-review" role="group" aria-label="确认操作">
					<strong>
						{review.url ? '在工作区浏览器打开' : '将以下内容发送至当前会话'}
					</strong>
					{review.url ? (
						<p>{review.url}</p>
					) : (
						<Textarea
							aria-label="发送内容"
							rows={Math.min(9, Math.max(2, review.text.split('\n').length))}
							disabled={sending}
							maxLength={16000}
							value={review.text}
							onChange={(e) => setReview({ ...review, text: e.target.value })}
						/>
					)}
					<div className="hui-actions">
						<Button
							variant="ghost"
							size="sm"
							type="button"
							disabled={sending}
							onClick={() => {
								review.reject?.(Error('已取消'));
								pending.current = undefined;
								setReview(undefined);
								setNotice('');
							}}
						>
							取消
						</Button>
						<Button
							size="sm"
							type="button"
							disabled={sending || !review.text.trim()}
							onClick={() => void approve()}
						>
							{review.url ? '打开链接' : '发送'}
						</Button>
					</div>
				</div>
			)}
			{edited && !review && !streaming && (
				<Button
					variant="ghost"
					size="sm"
					type="button"
					className="text-text-muted mt-1"
					onClick={() => {
						clearTimeout(timeout.current);
						draft.current = undefined;
						if (storageKey)
							try {
								// An explicit reset must survive replay of earlier patch drafts.
								if (inherited) persist(storageKey, source, {});
								else localStorage.removeItem(storageKey);
							} catch {
								/* Storage unavailable. */
							}
						setInitial(undefined);
						setEdited(false);
						setNotice('');
						setErrors([]);
						setRevision((n) => n + 1);
					}}
				>
					<RotateCcw aria-hidden />
					重置输入
				</Button>
			)}
			{notice && (
				<div className="hui-notice" role="status">
					{notice}
				</div>
			)}
		</section>
	);
}

// Keep the renderer mounted on refresh. Compare only the public projection,
// at most four times per second even when the token stream is busy.
function SessionRefresh({
	session,
	queries,
}: {
	session: UISession;
	queries: QueryName[];
}) {
	const { refresh, isLoading } = useRendererQuery();
	const [paused, setPaused] = useState(false);
	const snapshot = () => {
		const view = session.view();
		return view
			? JSON.stringify(queries.map((name) => projections[name](view)))
			: '';
	};
	const [initial] = useState(snapshot);
	const previous = useRef(initial);
	useEffect(() => {
		if (paused || !refresh || !session.subscribe || isLoading) return;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const schedule = () => {
			if (timer != null) return;
			timer = setTimeout(() => {
				timer = undefined;
				const next = snapshot();
				if (next === previous.current) return;
				previous.current = next;
				refresh();
			}, 250);
		};
		const unsubscribe = session.subscribe(schedule);
		schedule();
		return () => {
			clearTimeout(timer);
			unsubscribe();
		};
	}, [session, queries, isLoading, refresh, paused]);
	if (!refresh) return null;
	return (
		<div className="hui-actions text-text-muted mt-1">
			{session.subscribe && (
				<Button
					variant="ghost"
					size="sm"
					type="button"
					onClick={() => setPaused((v) => !v)}
				>
					{paused ? '恢复自动更新' : '暂停自动更新'}
				</Button>
			)}
			<Button
				variant="ghost"
				size="sm"
				type="button"
				disabled={isLoading}
				onClick={() => {
					previous.current = snapshot();
					refresh();
				}}
			>
				刷新数据
			</Button>
		</div>
	);
}
