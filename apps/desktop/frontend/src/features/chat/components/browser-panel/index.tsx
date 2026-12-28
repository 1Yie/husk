import {
	Fragment,
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import {
	ArrowLeft,
	ArrowRight,
	ArrowUpRight,
	ChevronDown,
	ChevronUp,
	Cookie,
	MoreHorizontal as Ellipsis,
	Globe,
	LoaderCircle,
	Lock as LockKeyhole,
	Unlock as LockKeyholeOpen,
	Minus,
	Pause,
	Plus,
	RotateCw,
	SlidersHorizontal as Settings2,
	SlidersHorizontal,
	Square,
	X,
} from '@keyline-icons/react';
import { Button, ButtonGroup } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
	Popover,
	PopoverContent,
	PopoverTrigger,
} from '@/components/ui/popover';
import { openUrl } from '@/lib/agent-ipc/sessions';
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
	browserSettings,
	control,
	onBrowserEvent,
	sameWorkspaceRoot,
	type Activity,
	type Target,
} from '@/lib/agent-ipc/browser';
import { openSettings } from '@/lib/settings-bus';
import { webAddress } from '@/lib/workspace-navigation';
import { useDockStore } from '../dock/state';
import { sessions } from '../dock/use-browser-dock';
import type { Tab, Pages } from '@/lib/agent-ipc/browser';
import { ScrollShadowsX } from '@/components/ui/scroll-edges';
import { cn } from '@/lib/utils';
import { NativePage } from './native-page';
import { Orb } from '../agent-orb';

const addressAction = `absolute top-1/2 size-6 -translate-y-1/2
	pointer-events-none opacity-0 group-hover/address:pointer-events-auto
	group-hover/address:opacity-100 group-focus-within/address:pointer-events-auto
	group-focus-within/address:opacity-100 data-[state=open]:opacity-100
	data-[state=open]:pointer-events-auto [@media(hover:none)]:pointer-events-auto
	[@media(hover:none)]:opacity-100`;

const initial = (): Pages => ({ tabs: [], active: '', version: 0 });
const blank: Tab = { key: '', url: '' };

function safeUrl(raw?: string): URL | undefined {
	if (!raw) return undefined;
	try {
		return new URL(raw);
	} catch {
		return undefined;
	}
}

function isLocalAuthority(raw: string): boolean {
	const authority = raw.split(/[/?#]/, 1)[0].toLowerCase();
	const host = authority.startsWith('[')
		? authority.slice(0, authority.indexOf(']') + 1)
		: authority.replace(/:\d+$/, '');
	return (
		host === 'localhost' ||
		host === '127.0.0.1' ||
		host === '0.0.0.0' ||
		host === '[::1]' ||
		host.endsWith('.localhost') ||
		host.endsWith('.local') ||
		/^10\.\d+\.\d+\.\d+$/.test(host) ||
		/^192\.168\.\d+\.\d+$/.test(host) ||
		/^172\.(1[6-9]|2\d|3[01])\.\d+\.\d+$/.test(host)
	);
}

function displayAddress(raw: string): string {
	const parsed = safeUrl(raw);
	if (!parsed) return raw;
	const path =
		parsed.pathname && parsed.pathname !== '/' ? parsed.pathname : '';
	return `${parsed.host}${path}`;
}

function useImeGuard() {
	const composing = useRef(false);
	const commitKeyDuringComposition = useRef(false);
	const justEnded = useRef(false);
	const endTimer = useRef<number | undefined>(undefined);

	useEffect(
		() => () => {
			if (endTimer.current !== undefined) window.clearTimeout(endTimer.current);
		},
		[]
	);

	return useMemo(
		() => ({
			isComposing: () => composing.current,
			onCompositionStart: () => {
				composing.current = true;
				commitKeyDuringComposition.current = false;
				justEnded.current = false;
				if (endTimer.current !== undefined) {
					window.clearTimeout(endTimer.current);
					endTimer.current = undefined;
				}
			},
			onCompositionUpdate: () => {
				composing.current = true;
				commitKeyDuringComposition.current = false;
			},
			onCompositionEnd: () => {
				composing.current = false;
				if (!commitKeyDuringComposition.current) {
					// macOS WKWebView and third-party Chinese IMEs can fire
					// `compositionend` before the trailing Enter/Escape `keydown`
					// that confirmed or cancelled composition — sometimes with
					// `isComposing === false` and `keyCode === 13` instead of 229.
					justEnded.current = true;
					if (endTimer.current !== undefined)
						window.clearTimeout(endTimer.current);
					endTimer.current = window.setTimeout(() => {
						justEnded.current = false;
						endTimer.current = undefined;
					}, 50);
				}
				commitKeyDuringComposition.current = false;
			},
			shouldIgnoreKeyDown: (e: ReactKeyboardEvent<HTMLInputElement>) => {
				const native = e.nativeEvent;
				if (
					composing.current ||
					native.isComposing ||
					native.keyCode === 229 ||
					e.key === 'Process'
				) {
					if (e.key === 'Enter' || e.key === 'Escape') {
						commitKeyDuringComposition.current = true;
					}
					justEnded.current = false;
					return true;
				}
				if (justEnded.current) {
					justEnded.current = false;
					if (endTimer.current !== undefined) {
						window.clearTimeout(endTimer.current);
						endTimer.current = undefined;
					}
					return true;
				}
				return false;
			},
		}),
		[]
	);
}

export default function BrowserPanel({
	root,
	id,
	open = true,
	workspaceCovered = false,
	managed = false,
}: Target & { open?: boolean; workspaceCovered?: boolean; managed?: boolean }) {
	const target = useMemo(() => ({ root, id }), [root, id]);
	const key = JSON.stringify([root, id]);

	const [pages, setPages] = useState<Pages>(initial);
	const project = useCallback((next: Pages) => {
		if (!next?.tabs) return;
		setPages((old) => (old.version > next.version ? old : next));
	}, []);
	const request = useDockStore((s) =>
		s.webRequest?.root === root && s.webRequest.id === id
			? s.webRequest
			: undefined
	);
	const [enabled, setEnabled] = useState<boolean>();
	const [activity, setActivity] = useState<Activity>();
	const [error, report] = useState('');
	const [draft, setDraft] = useState<string>();
	const draftRef = useRef<string | undefined>(undefined);
	const updateDraft = useCallback((next: string | undefined) => {
		draftRef.current = next;
		setDraft(next);
	}, []);
	const [editing, setEditing] = useState(false);
	const [siteOpen, setSiteOpen] = useState(false);
	const [find, setFind] = useState(false);
	const [query, setQuery] = useState('');
	const [miss, setMiss] = useState(false);
	const search = useRef<HTMLInputElement>(null);
	const more = useRef<HTMLButtonElement>(null);
	const menuFocus = useRef<'trigger' | 'search' | undefined>(undefined);
	const selected = useRef<HTMLButtonElement>(null);
	const tabList = useRef<HTMLDivElement>(null);
	const input = useRef<HTMLInputElement>(null);
	const selectFrame = useRef<number | undefined>(undefined);
	const cancelPendingSelect = useCallback(() => {
		if (selectFrame.current !== undefined) {
			cancelAnimationFrame(selectFrame.current);
			selectFrame.current = undefined;
		}
	}, []);
	useEffect(() => cancelPendingSelect, [cancelPendingSelect]);
	const addressIme = useImeGuard();
	const findIme = useImeGuard();
	const valid = !!root && (managed ? id < 0 : id > 0);

	const tabs = pages.tabs;
	const active = tabs.find((t) => t.key === pages.active) ?? blank;
	const ready = !!active.url && !!enabled && valid;
	const site = ready ? safeUrl(active.url) : undefined;
	const zoom = active.zoom ?? 100;
	const fail = useCallback(
		(message: string) => {
			report(message);
			setPages((p) => ({
				...p,
				tabs: p.tabs.map((t) =>
					t.key === active.key && t.loading ? { ...t, loading: false } : t
				),
			}));
		},
		[active.key]
	);
	useLayoutEffect(() => {
		if (enabled && valid && pages.tabs.some((t) => !!t.url)) sessions.add(key);
		else sessions.delete(key);
	}, [key, pages, enabled, valid]);
	const command = useCallback(
		(action: string, args: unknown = {}) =>
			control(target, action, args).catch((e) => fail(String(e))),
		[target, fail]
	);

	const tabAction = useCallback(
		(action: string, opts: { tab?: string; url?: string } = {}) =>
			control<Pages>(target, 'pageTabs', { action, ...opts })
				.then(project)
				.catch((e) => report(String(e))),
		[target, project]
	);
	useEffect(() => {
		let current = true;
		void browserSettings('get')
			.then(({ config }) => {
				if (current) {
					setEnabled(config.enabled);
				}
			})
			.catch((e) => {
				if (current) report(String(e));
			});
		const dispose = onBrowserEvent((e) => {
			if (e.settings) {
				current = false;
				setEnabled(!!e.enabled);
				if (!e.enabled) {
					setPages(initial());
					setActivity(undefined);
				}
				return;
			}
			if (!sameWorkspaceRoot(e.root, root) || e.id !== id) return;
			switch (e.status) {
				case 'pageIntent':
					if (managed && id < 0 && !workspaceCovered && open)
						void control(target, 'pageAccept', { request: e.request }).catch(
							(e) => report(String(e))
						);
					break;
				case 'pages':
					if (e.pages) {
						project(e.pages);
						if (
							!e.pages.tabs.length &&
							useDockStore.getState().tab === 'browser'
						)
							useDockStore.getState().setTab('tools');
					}
					break;
				case 'pagePaused':
				case 'pagePrivate':
				case 'pageActive':
					setActivity(e);
					break;
				case 'pageIdle':
					setActivity(undefined);
					break;
				case 'closed':
					setActivity(undefined);
					setPages(initial());
					break;
			}
		});
		return () => {
			current = false;
			dispose();
		};
	}, [root, id, project, managed, workspaceCovered, open, target]);
	useEffect(() => {
		if (!enabled || !valid) return;
		let current = true;

		void control<Pages>(target, 'pageState')
			.then((state) => {
				if (!current) return;
				project(state);
				if (state?.activity) {
					setActivity({
						root,
						id,
						status: state.activity.status,
						task: state.activity.task,
					});
				}
			})
			.catch((e) => {
				if (current) report(String(e));
			});
		return () => {
			current = false;
		};
	}, [enabled, valid, target, project]);
	useEffect(() => {
		if (
			!request ||
			useDockStore.getState().webRequest !== request ||
			enabled === undefined
		)
			return;
		if (!enabled) {
			updateDraft(request.url);
			return;
		}
		useDockStore.setState({ webRequest: undefined });
		updateDraft(undefined);
		input.current?.blur();
		report('');

		void tabAction('link', { url: request.url });
	}, [request, enabled, tabAction, updateDraft]);
	const prevTabKey = useRef(active.key);
	useLayoutEffect(() => {
		const tabChanged = prevTabKey.current !== active.key;
		prevTabKey.current = active.key;
		const focused = document.activeElement === input.current;
		if (tabChanged) {
			selected.current?.scrollIntoView?.({
				block: 'nearest',
				inline: 'nearest',
			});
			updateDraft(undefined);
			if (open && !active.url && !workspaceCovered) input.current?.focus();
			else if (active.url) input.current?.blur();
			return;
		}
		if (open && !active.url && !workspaceCovered) {
			if (!focused) input.current?.focus();
			return;
		}
		if (active.url && !focused) {
			updateDraft(undefined);
		}
	}, [active.key, active.url, open, workspaceCovered, updateDraft]);
	useLayoutEffect(() => {
		setSiteOpen(false);
	}, [active.key, active.url, workspaceCovered, open]);
	useEffect(() => {
		const node = tabList.current;
		if (!node) return;
		const onWheel = (event: WheelEvent) => {
			if (node.scrollWidth <= node.clientWidth) return;
			const raw =
				Math.abs(event.deltaX) > Math.abs(event.deltaY)
					? event.deltaX
					: event.deltaY;
			const scale =
				event.deltaMode === 1
					? 16
					: event.deltaMode === 2
						? node.clientWidth
						: 1;
			const delta = raw * scale;
			if (!delta) return;
			event.preventDefault();
			node.scrollLeft += delta;
		};
		node.addEventListener('wheel', onWheel, { passive: false });
		return () => node.removeEventListener('wheel', onWheel);
	}, []);
	useLayoutEffect(() => {
		setFind(false);
		setMiss(false);
		setQuery('');
		report('');
	}, [active.key]);
	useEffect(() => {
		if (!open || !enabled || !valid || workspaceCovered) return;
		const onKey = (e: KeyboardEvent) => {
			if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
			const targetEl = e.target instanceof Element ? e.target : null;
			const inOtherEditable =
				targetEl &&
				targetEl !== input.current &&
				targetEl !== search.current &&
				Boolean(
					targetEl.closest(
						"input, textarea, [contenteditable=true], [contenteditable='']"
					)
				);
			if (inOtherEditable) return;
			const k = e.key.toLowerCase();
			if (k === 'l') {
				e.preventDefault();
				input.current?.focus();
				input.current?.select();
			} else if (k === 'f' && ready) {
				e.preventDefault();
				setFind(true);
				requestAnimationFrame(() => {
					search.current?.focus();
					search.current?.select();
				});
			} else if (k === 'r' && ready) {
				e.preventDefault();
				report('');
				void command(active.loading ? 'pageStopLoad' : 'pageRefresh', {
					tab: active.key,
				});
			}
		};
		window.addEventListener('keydown', onKey);
		return () => window.removeEventListener('keydown', onKey);
	}, [
		open,
		enabled,
		valid,
		workspaceCovered,
		ready,
		active.key,
		active.loading,
		command,
	]);
	function close(tab: Tab) {
		void tabAction('close', { tab: tab.key });
		if (pages.tabs.length <= 1) {
			sessions.delete(key);
			useDockStore.getState().setTab('tools');
		}
	}
	function go(override?: string) {
		const raw = (override ?? draftRef.current ?? active.url).trim();
		if (!raw) return;
		const scheme = isLocalAuthority(raw) ? 'http://' : 'https://';
		const url = webAddress(raw.includes('://') ? raw : `${scheme}${raw}`);
		if (
			!url ||
			(!/^https?:\/\//i.test(raw) && /^[a-z][\w+.-]*:(?!\d)/i.test(raw))
		)
			return report('请输入不含凭据的 HTTP 或 HTTPS 网址');
		report('');
		updateDraft(undefined);
		input.current?.blur();

		if (active.url) void command('pageNavigate', { tab: active.key, url });
		else void tabAction('open', { url });
	}
	async function scale(percent: number) {
		try {
			await control(target, 'pageZoom', { tab: active.key, percent });
		} catch (e) {
			report(String(e));
		}
	}
	async function lookup(backwards: boolean) {
		if (!query) return;
		try {
			const found = await control<boolean>(target, 'pageFind', {
				tab: active.key,
				query,
				backwards,
			});
			if (search.current?.value === query) setMiss(!found);
		} catch (e) {
			report(String(e));
		}
	}
	function dismissFind() {
		setFind(false);
		setMiss(false);
		more.current?.focus();
	}
	async function openExternal() {
		try {
			const url = await control<string>(target, 'pageAddress', {
				tab: active.key,
			});
			if (!webAddress(url)) throw new Error('当前页面没有可打开的网页地址');
			await openUrl(url);
		} catch (e) {
			report(String(e));
		}
	}
	return (
		<div className="flex min-h-0 flex-1 flex-col">
			<div
				className="border-hairline @container flex h-10 shrink-0 items-center
					gap-1 border-b px-2"
			>
				<div
					className="relative flex h-full min-w-0 items-center overflow-hidden"
				>
					<div
						ref={tabList}
						className="no-scrollbar flex h-full min-w-0 scroll-px-4 items-center
							gap-1 overflow-x-auto overscroll-x-contain"
						role="tablist"
						aria-label="网页标签"
					>
						{tabs.map((tab, index) => {
							const on = tab.key === active.key;
							const title =
								tab.title ||
								(tab.url
									? (safeUrl(tab.url)?.hostname ?? tab.url)
									: '新标签页');
							return (
								<div
									key={tab.key}
									className={`group/tab flex
									max-w-[clamp(0px,calc(100cqi_-_1.75rem),12rem)] shrink-0
									items-center rounded-lg pr-0.5
									${on ? 'bg-hover text-text-primary' : 'text-text-secondary'}`}
								>
									<Button
										role="tab"
										ref={on ? selected : undefined}
										aria-selected={on}
										tabIndex={on ? 0 : -1}
										variant="ghost"
										size="sm"
										className="h-7 min-w-0 gap-1.5 pr-1 pl-2"
										aria-busy={!!tab.loading}
										title={title}
										onClick={() => {
											if (!on) void tabAction('select', { tab: tab.key });
										}}
										onKeyDown={(e) => {
											if (tabs.length < 2) return;
											let next = -1;
											if (e.key === 'ArrowRight')
												next = (index + 1) % tabs.length;
											else if (e.key === 'ArrowLeft')
												next = (index - 1 + tabs.length) % tabs.length;
											else if (e.key === 'Home') next = 0;
											else if (e.key === 'End') next = tabs.length - 1;
											if (next >= 0) {
												e.preventDefault();
												void tabAction('select', { tab: tabs[next].key });
												const tablist =
													e.currentTarget.closest('[role="tablist"]');
												const buttons =
													tablist?.querySelectorAll<HTMLButtonElement>(
														'button[role="tab"]'
													);
												buttons?.[next]?.focus();
											}
										}}
									>
										{tab.loading ? (
											<LoaderCircle
												aria-hidden
												className="text-accent size-3.5
													motion-safe:animate-spin"
											/>
										) : (
											<Globe aria-hidden className="size-3.5" />
										)}
										<span className="truncate">{title}</span>
									</Button>
									<Button
										variant="ghost"
										size="icon-sm"
										className={cn(
											'text-text-secondary size-6 shrink-0',
											!on &&
												`opacity-0 group-focus-within/tab:opacity-100
												group-hover/tab:opacity-100
												[@media(hover:none)]:opacity-100`
										)}
										aria-label={`关闭 ${title}`}
										onClick={() => close(tab)}
									>
										<X className="size-3" />
									</Button>
								</div>
							);
						})}
					</div>
					<ScrollShadowsX scrollRef={tabList} />
				</div>
				<Button
					variant="ghost"
					size="icon-sm"
					className="text-text-secondary size-6 shrink-0"
					aria-label="新建标签页"
					title="新建标签页"

					disabled={!enabled || !valid}
					onClick={() => void tabAction('new')}
				>
					<Plus className="size-3.5" />
				</Button>
			</div>
			<div
				className="border-hairline flex shrink-0 items-center gap-1.5 border-b
					px-2 py-2"
			>
				<ButtonGroup aria-label="网页导航">
					{(
						[
							[
								'后退',
								'pageBack',
								ArrowLeft,
								!ready || active.canGoBack === false,
							],
							[
								'前进',
								'pageForward',
								ArrowRight,
								!ready || active.canGoForward === false,
							],
							active.loading
								? (['停止加载', 'pageStopLoad', X, !ready] as const)
								: (['刷新', 'pageRefresh', RotateCw, !ready] as const),
						] as const
					).map(([name, action, Icon, disabled]) => (
						<Fragment key={action}>
							{(action === 'pageRefresh' || action === 'pageStopLoad') && (
								<span className="bg-hairline mx-0.5 h-4 w-px" aria-hidden />
							)}
							<Button
								variant="ghost"
								size="icon-sm"
								aria-label={name}
								title={name}
								disabled={disabled}
								onClick={() => {
									report('');

									void command(action, { tab: active.key });
								}}
							>
								<Icon className="size-3.5" />
							</Button>
						</Fragment>
					))}
				</ButtonGroup>
				<div className="group/address relative min-w-0 flex-1">
					{site && (
						<Popover open={siteOpen} onOpenChange={setSiteOpen}>
							<PopoverTrigger asChild>
								<Button
									variant="ghost"
									size="icon-sm"
									className={cn(addressAction, 'left-1')}
									aria-label="站点信息"
									title="站点信息"
								>
									<SlidersHorizontal className="size-3.5" />
								</Button>
							</PopoverTrigger>
							<PopoverContent
								aria-label="站点信息"
								className="max-w-[calc(100vw-1rem)] p-3"
							>
								<div className="flex items-center justify-between gap-2">
									<strong className="min-w-0 text-sm break-all">
										{site.host}
									</strong>
									<Button
										size="icon-sm"
										variant="ghost"
										className="shrink-0"
										aria-label="关闭站点信息"
										onClick={() => setSiteOpen(false)}
									>
										<X className="size-3.5" />
									</Button>
								</div>
								<div
									className="mt-2 grid grid-cols-[auto_1fr] items-start gap-x-2
										gap-y-3 text-sm"
								>
									{site.protocol === 'https:' ? (
										<LockKeyhole className="mt-0.5 size-4" aria-hidden />
									) : (
										<LockKeyholeOpen className="mt-0.5 size-4" aria-hidden />
									)}
									<span>
										{site.protocol === 'https:'
											? 'HTTPS 连接'
											: 'HTTP 连接未加密'}
									</span>
									<Cookie className="mt-0.5 size-4" aria-hidden />
									<div>
										Cookie 和网站数据
										<p className="text-text-secondary mt-0.5 text-xs">
											使用临时存储
										</p>
									</div>
									<Settings2 className="mt-0.5 size-4" aria-hidden />
									<div>
										网站权限
										<p className="text-text-secondary mt-0.5 text-xs">
											已阻止下载、摄像头和麦克风请求
										</p>
									</div>
								</div>
							</PopoverContent>
						</Popover>
					)}
					<Input
						ref={input}
						className={cn(
							`h-8 min-w-0 px-2 text-center text-xs text-ellipsis
							focus:text-left`,
							site &&
								`group-focus-within/address:px-7 group-hover/address:px-7
								[@media(hover:none)]:px-7`,
							siteOpen && 'px-7'
						)}
						aria-label="网址"
						placeholder="输入网址"
						value={
							draft ??
							(editing || !active.url ? active.url : displayAddress(active.url))
						}
						onFocus={() => {
							setEditing(true);
							cancelPendingSelect();
							if (active.url && draftRef.current === undefined) {
								selectFrame.current = requestAnimationFrame(() => {
									selectFrame.current = undefined;
									if (
										document.activeElement === input.current &&
										draftRef.current === undefined &&
										!addressIme.isComposing()
									) {
										input.current?.select();
									}
								});
							}
						}}
						onBlur={() => {
							cancelPendingSelect();
							setEditing(false);
						}}
						onCompositionStart={() => {
							cancelPendingSelect();
							addressIme.onCompositionStart();
						}}
						onCompositionUpdate={addressIme.onCompositionUpdate}
						onCompositionEnd={(e) => {
							addressIme.onCompositionEnd();
							const next = e.currentTarget.value;
							if (draftRef.current !== undefined || next !== active.url) {
								updateDraft(next);
							}
						}}
						onChange={(e) => {
							cancelPendingSelect();
							updateDraft(e.target.value);
						}}
						readOnly={!valid || enabled === false}
						onKeyDown={(e) => {
							if (addressIme.shouldIgnoreKeyDown(e)) return;
							if (e.key === 'Enter') go();
							if (e.key === 'Escape') {
								updateDraft(undefined);
								input.current?.blur();
							}
						}}
					/>
					{site && (
						<Button
							className={cn(addressAction, 'right-1')}
							variant="ghost"
							size="icon-sm"
							aria-label="在系统浏览器中打开"
							title="在系统浏览器中打开"
							onClick={() => void openExternal()}
						>
							<ArrowUpRight className="size-3.5" />
						</Button>
					)}
				</div>
				<DropdownMenu>
					<DropdownMenuTrigger asChild>
						<Button
							ref={more}
							variant="ghost"
							size="icon-field"
							className="shrink-0"
							aria-label="更多网页操作"
						>
							<Ellipsis />
						</Button>
					</DropdownMenuTrigger>
					<DropdownMenuContent
						align="end"
						className="w-56 max-w-[calc(100vw-1rem)]"
						onEscapeKeyDown={() => {
							menuFocus.current = 'trigger';
						}}
						onCloseAutoFocus={() => {
							if (menuFocus.current === 'search') {
								search.current?.focus();
								search.current?.select();
							} else if (menuFocus.current === 'trigger') more.current?.focus();
							menuFocus.current = undefined;
						}}
					>
						<DropdownMenuItem
							disabled={!ready}
							onSelect={() => {
								menuFocus.current = 'search';
								setFind(true);
							}}
						>
							在页面中查找
						</DropdownMenuItem>
						<DropdownMenuItem
							disabled={!ready}
							onSelect={() => void command('pagePrint', { tab: active.key })}
						>
							打印
						</DropdownMenuItem>
						<DropdownMenuSeparator />
						<div
							role="group"
							aria-label="缩放"
							className="flex items-center gap-1 px-2 py-1 text-sm"
						>
							<span className="mr-auto">缩放</span>
							{(
								[
									['缩小', Minus, zoom - 10],
									['放大', Plus, zoom + 10],
									['重置缩放', RotateCw, 100],
								] as const
							).map(([label, Icon, next]) => (
								<Fragment key={label}>
									{label === '放大' && (
										<span
											aria-live="polite"
											className="min-w-9 text-center text-xs tabular-nums"
										>
											{zoom}%
										</span>
									)}
									<DropdownMenuItem
										density="compact"
										aria-label={label}
										title={label}
										className="size-7 justify-center"
										disabled={
											!ready || next < 50 || next > 200 || next === zoom
										}
										onSelect={(e) => {
											e.preventDefault();
											void scale(next);
										}}
									>
										<Icon className="size-3.5" aria-hidden />
									</DropdownMenuItem>
								</Fragment>
							))}
						</div>
						<DropdownMenuSeparator />
						<DropdownMenuItem
							onSelect={() => {
								openSettings('browser');
							}}
						>
							浏览器设置
						</DropdownMenuItem>
					</DropdownMenuContent>
				</DropdownMenu>
			</div>
			{find && ready && (
				<div
					role="search"
					className="border-hairline flex shrink-0 items-center gap-1 border-b
						px-2 py-1.5"
				>
					<Input
						ref={search}
						className="h-7 min-w-0 text-xs"
						aria-label="在页面中查找"
						placeholder="在页面中查找"
						maxLength={1024}
						value={query}
						onCompositionStart={findIme.onCompositionStart}
						onCompositionUpdate={findIme.onCompositionUpdate}
						onCompositionEnd={(e) => {
							findIme.onCompositionEnd();
							setQuery(e.currentTarget.value);
						}}
						onChange={(e) => {
							setQuery(e.target.value);
							setMiss(false);
						}}
						onKeyDown={(e) => {
							if (findIme.shouldIgnoreKeyDown(e)) return;
							if (e.key === 'Enter') void lookup(e.shiftKey);
							if (e.key === 'Escape') dismissFind();
						}}
					/>
					{miss && (
						<span
							role="status"
							className="text-text-secondary shrink-0 text-xs"
						>
							未找到
						</span>
					)}
					<Button
						variant="ghost"
						size="icon-sm"
						aria-label="上一个匹配项"
						disabled={!query}
						onClick={() => void lookup(true)}
					>
						<ChevronUp />
					</Button>
					<Button
						variant="ghost"
						size="icon-sm"
						aria-label="下一个匹配项"
						disabled={!query}
						onClick={() => void lookup(false)}
					>
						<ChevronDown />
					</Button>
					<Button
						variant="ghost"
						size="icon-sm"
						aria-label="关闭查找"
						onClick={dismissFind}
					>
						<X />
					</Button>
				</div>
			)}
			{error && (
				<div
					role="alert"
					className="text-text-secondary p-2 text-xs break-words"
				>
					{error}
				</div>
			)}
			{activity && (
				<div
					className="border-hairline flex flex-wrap items-center gap-2 border-b
						p-2 text-xs"
				>
					<div
						role="status"
						className="flex min-w-0 grow basis-36 items-center gap-2"
					>
						<span
							aria-hidden="true"
							className="text-text-secondary flex shrink-0"
						>
							{activity.status === 'pagePrivate' ? (
								<LockKeyhole size={18} />
							) : activity.status === 'pagePaused' ? (
								<Pause size={18} />
							) : (
								<Orb variant="B4" size={18} />
							)}
						</span>
						<span className="min-w-0 break-words">
							{activity.status === 'pagePrivate'
								? '请完成敏感输入，离开输入框后自动继续'
								: activity.status === 'pagePaused'
									? '已暂停，等待你完成操作'
									: '智能体正在操作'}
						</span>
					</div>
					<Button
						size="sm"
						variant="ghost"
						className="ml-auto shrink-0"
						onClick={() => void command('pageStop', { task: activity.task })}
					>
						<Square aria-hidden="true" className="size-3 fill-current" />
						停止
					</Button>
				</div>
			)}
			{!valid ? (
				<p className="m-auto text-xs">请先打开一个会话</p>
			) : enabled === false ? (
				<div className="m-auto flex flex-col items-center gap-2 text-xs">
					浏览器已关闭
					<Button size="sm" onClick={() => openSettings('browser')}>
						打开浏览器设置
					</Button>
				</div>
			) : active.url && enabled && !workspaceCovered ? (
				<NativePage
					key={active.key}
					open={open}
					target={target}
					tab={active.key}
					url={active.url}
					loading={active.loading}
					zoom={zoom}
					report={fail}
				/>
			) : enabled && !active.url ? (
				<div
					className="m-auto flex flex-col items-center gap-2 px-6 text-center"
				>
					<span
						className="text-text-muted flex size-9 items-center justify-center
							rounded-xl bg-[var(--husk-n100)]"
					>
						<Globe className="size-4" aria-hidden="true" />
					</span>
					<p className="text-text-secondary text-xs">
						在上方输入网址以在侧栏打开
					</p>
				</div>
			) : null}
		</div>
	);
}
