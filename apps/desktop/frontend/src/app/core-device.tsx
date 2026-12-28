import { displayToolLabel } from '@/features/chat/components/tool-chips/display-label';
import { invoke } from '@/lib/agent-ipc/invoke';
import { listen } from '@tauri-apps/api/event';
import { lazy, Suspense, useEffect, useRef, useState } from 'react';

const BrowserPanel = lazy(
	() => import('@/features/chat/components/browser-panel')
);
type Turn = { key: number; browser: boolean };
type WindowTurn = Turn & { root: string; id: number };
type Call = { request: number; name: string; args: unknown };
function device<T>(action: Record<string, unknown>) {
	return invoke<T>('managed_device', { action });
}

export function useCoreDevice(
	enabled: boolean,
	id: number | null,
	binding:
		| { kind: 'window'; root: string }
		| { kind: 'diagnostic'; generation?: string },
	setError: (s: string) => void
) {
	const root = binding.kind === 'window' ? binding.root : undefined;
	const generation =
		binding.kind === 'diagnostic' ? binding.generation : undefined;
	const [turn, setTurn] = useState<Turn>();
	const [pending, setPending] = useState<Call>();
	const [working, setWorking] = useState(false);
	const epoch = useRef(0);
	useEffect(() => {
		setTurn(undefined);
		setPending(undefined);
		setWorking(false);
		return () => {
			epoch.current++;
		};
	}, [enabled, id, root, generation]);
	useEffect(() => {
		if (!root) return;
		let disposed = false;
		const begin = (next: WindowTurn) => {
			if (disposed || !next || next.key >= 0) return;
			if (!enabled || next.root !== root || next.id !== id) {
				void device({ op: 'stop', key: next.key }).catch(() => {});
				return;
			}
			// A device receipt only starts the transport. useBrowserDock handles
			// opening a real page in the matching conversation.
			setWorking(false);
			setPending(undefined);
			setTurn(next);
		};
		// Explicit commands carry the lease on their receipt. Auto gets a
		// private event only after the model calls an authorized device tool.
		const receipt = (event: Event) =>
			begin((event as CustomEvent<WindowTurn>).detail);
		window.addEventListener('husk:native-device', receipt);
		const stop = listen<WindowTurn>('core://native-device', ({ payload }) =>
			begin(payload)
		).catch(() => undefined);
		return () => {
			disposed = true;
			window.removeEventListener('husk:native-device', receipt);
			void stop.then((off) => off?.());
		};
	}, [root, id, enabled]);
	useEffect(() => {
		if (!turn || !enabled) return;
		let closed = false;
		let timer: number;
		const key = turn.key;
		async function poll() {
			try {
				const reply = await device<{ pending?: Call; ended?: boolean }>({
					op: 'poll',
					key,
				});
				if (closed) return;
				if (reply.ended) {
					setTurn(undefined);
					return;
				}
				// The chat window uses the existing composer for session approvals.
				if (generation) setPending(reply.pending);
				timer = window.setTimeout(poll, 300);
			} catch (e) {
				if (!closed) {
					setTurn(undefined);
					setError(String(e));
				}
			}
		}
		void poll();
		return () => {
			closed = true;
			window.clearTimeout(timer);
			void device({ op: 'stop', key }).catch(() => {});
		};
	}, [turn, enabled, id, root, generation, setError]);
	async function start(text: string) {
		if (!enabled || !id || !generation) throw Error('当前窗口不支持设备任务');
		const token = epoch.current;
		const next = await device<Turn>({
			request_id: crypto.randomUUID(),
			op: 'start',
			text,
			id,
			generation,
		});
		if (token !== epoch.current) {
			await device({ op: 'stop', key: next.key });
			return;
		}
		setPending(undefined);
		setTurn(next);
	}
	async function decide(approved: boolean) {
		if (!generation || !turn || !pending || working || !enabled) return;
		const token = epoch.current;
		setWorking(true);
		try {
			await device({
				op: 'decide',
				key: turn.key,
				request: pending.request,
				approved,
			});
		} catch (e) {
			if (token === epoch.current) setError(String(e));
		} finally {
			if (token === epoch.current) {
				setWorking(false);
				setPending(undefined);
			}
		}
	}
	const diagnosticTurn = binding.kind === 'diagnostic' && turn;
	return {
		start,
		turn,
		controls: diagnosticTurn && (
			<section
				role="region"
				aria-label="本机设备任务"
				className="border-border bg-muted/40 shrink-0 border-b px-4 py-2
					text-xs"
			>
				<div className="flex items-center justify-between gap-3">
					<strong>{diagnosticTurn.browser ? '内置浏览器' : '电脑控制'}</strong>
					<button
						type="button"
						className="rounded border border-red-500/30 px-2 py-1 text-red-600"
						onClick={() => setTurn(undefined)}
					>
						停止操作
					</button>
				</div>
				{working ? (
					<p>正在执行…</p>
				) : (
					pending && (
						<div>
							<strong>确认操作 · {displayToolLabel(pending.name)}</strong>
							<pre
								className="bg-background my-2 max-h-32 overflow-auto rounded p-2
									whitespace-pre-wrap select-text"
							>
								{JSON.stringify(pending.args, null, 2)}
							</pre>
							<button
								type="button"
								className="border-border mr-2 rounded border px-2 py-1"
								onClick={() => void decide(false)}
							>
								拒绝操作
							</button>
							<button
								type="button"
								className="bg-foreground text-background rounded px-2 py-1"
								onClick={() => void decide(true)}
							>
								在本机执行一次
							</button>
						</div>
					)
				)}
			</section>
		),
	};
}

export function DeviceBrowser({
	root,
	page,
	covered,
}: {
	root: string;
	page: number;
	covered?: boolean;
}) {
	return (
		<div
			className="min-h-0 w-1/2 shrink-0 overflow-hidden border-l
				border-neutral-500/20"
		>
			<Suspense fallback={<p>正在加载浏览器…</p>}>
				<BrowserPanel
					root={root}
					id={page}
					managed
					workspaceCovered={covered}
				/>
			</Suspense>
		</div>
	);
}
