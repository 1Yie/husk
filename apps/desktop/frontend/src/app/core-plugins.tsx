import { useEffect, useState } from 'react';

type Item = {
	id: string;
	source: string;
	revision: string;
	supported: boolean;
	enabled: boolean;
	connected?: boolean;
	changed?: boolean;
	tools?: number;
	command?: string;
};
type List = { generation: string; epoch: number; items: Item[] };
type Rpc = <T>(op: string, args?: Record<string, unknown>) => Promise<T>;

export function CorePlugins({ rpc }: { rpc: Rpc }) {
	const [list, setList] = useState<List>();
	const [review, setReview] = useState('');
	const [error, setError] = useState('');
	const [busy, setBusy] = useState(false);
	const [refresh, setRefresh] = useState(0);
	useEffect(() => {
		if (busy) return;
		let closed = false;
		let timer: number;
		async function read() {
			try {
				const next = await rpc<List>('connectors');
				if (!closed) setList(next);
			} catch (e) {
				if (!closed) {
					setError(String(e));
					setList(undefined);
				}
			} finally {
				if (!closed) timer = window.setTimeout(read, 4000);
			}
		}
		void read();
		return () => {
			closed = true;
			window.clearTimeout(timer);
		};
	}, [busy, refresh, rpc]);
	async function change(item: Item, action: string) {
		if (!list || busy) return;
		setBusy(true);
		setReview('');
		setError('');
		try {
			await rpc('change_connector', {
				source: item.source,
				revision: item.revision,
				generation: list.generation,
				epoch: list.epoch,
				action,
			});
		} catch (e) {
			setError(String(e));
		} finally {
			setList(undefined);
			setBusy(false);
			setRefresh((n) => n + 1);
		}
	}
	return (
		<main className="core-view">
			<header>
				<strong>插件与 MCP</strong>
				<button
					disabled={busy}
					onClick={() => {
						setError('');
						setReview('');
						setRefresh((n) => n + 1);
					}}
				>
					刷新
				</button>
			</header>
			<section className="history">
				<p>仅对当前工作区的桌面会话生效。核心重启后需要重新启用。</p>
				{error && <p role="alert">{error}</p>}
				{busy && <p role="status">正在更新连接…</p>}
				{!list && !busy && !error && <p>正在读取清单…</p>}
				{list?.items.length === 0 && (
					<article>
						<strong>未发现插件</strong>
						<p>
							在核心配置目录或工作区的托管目录下添加{' '}
							<code>mcp/插件名/manifest.json</code> 后刷新。
						</p>
					</article>
				)}
				{list?.items.map((item) => {
					const key = JSON.stringify([
						list.generation,
						list.epoch,
						item.source,
						item.revision,
					]);
					return (
						<article key={key}>
							<strong>{item.id}</strong> ·{' '}
							{item.enabled
								? item.connected
									? '已连接 · ' + item.tools + ' 个工具'
									: '连接已断开'
								: '未启用'}
							<p>
								<code>{item.source}/manifest.json</code>
							</p>
							{item.changed ? (
								<p>原清单已更改或移除。请先停用旧连接。</p>
							) : !item.supported ? (
								<p>
									仅支持使用绝对路径的本地 stdio
									MCP，不支持环境变量、额外挂载、网络或钩子。
								</p>
							) : review === key ? (
								<div>
									<p>
										请先核对清单中的命令和参数。确认后将在临时沙箱中启动进程，工具可接收模型发送的参数。
									</p>
									{item.command && <pre>{item.command}</pre>}
									<button
										disabled={busy}
										onClick={() =>
											void change(item, item.enabled ? 'reconnect' : 'enable')
										}
									>
										确认启动
									</button>
									<button onClick={() => setReview('')}>取消</button>
								</div>
							) : (
								<button disabled={busy} onClick={() => setReview(key)}>
									{item.enabled ? '重新连接' : '启用'}
								</button>
							)}
							{item.enabled && (
								<button
									disabled={busy}
									onClick={() => void change(item, 'disable')}
								>
									停用
								</button>
							)}
						</article>
					);
				})}
			</section>
		</main>
	);
}
