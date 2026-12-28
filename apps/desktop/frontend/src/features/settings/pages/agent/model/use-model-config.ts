import { useEffect, useRef, useState } from 'react';
import { getAppConfig, saveAppConfig } from '@/lib/agent-ipc/sessions';
import { toast } from '@/lib/toast';

type Config = Record<string, any>;
type Snapshot = { config: Config; revision: string };
type Edit = (base: Config) => Config;

// Wait for writes from a previous mount before re-reading the document.
// Keep only the completion signal here, never a copy of the configuration.
let writes = Promise.resolve();

// Model editors, orchestration and the fallback order all replace the same
// revisioned document. Only the affected control should reflect a pending save.
export function useModelConfig(reload: () => void) {
	const [cfg, setCfg] = useState<Config | null>(null);
	const [cfgPath, setCfgPath] = useState('');
	const [loadError, setLoadError] = useState<string | null>(null);
	const [savingEditor, setSavingEditor] = useState(false);
	const [savingOrch, setSavingOrch] = useState(false);
	const [pendingChain, setPendingChain] = useState<string[]>();
	const saved = useRef<Snapshot | null>(null);

	useEffect(() => {
		let current = true;
		void writes
			.then(() => (current ? getAppConfig() : undefined))
			.then((ac) => {
				if (!current || !ac) return;
				saved.current = { config: ac.config, revision: ac.revision ?? '' };
				setCfg(ac.config);
				setCfgPath(ac.path ?? '');
				setLoadError(ac.load_error ?? null);
			})
			.catch(() => {});
		return () => {
			current = false;
		};
	}, []);

	async function persist(
		edit: Edit,
		source: 'editor' | 'orch' | 'chain' = 'editor'
	) {
		if (loadError) {
			toast.error('配置文件无法解析，已禁止保存', { description: loadError });
			return false;
		}
		const saving =
			source === 'editor'
				? setSavingEditor
				: source === 'orch'
					? setSavingOrch
					: undefined;
		saving?.(true);
		const result = writes.then(async () => {
			const base = saved.current;
			if (!base) return false;
			try {
				const next = edit(base.config);
				const { revision } = await saveAppConfig(next, base.revision);
				// A provider rename uses a one-shot hint to transfer its stored key.
				// No later queued write may send that hint again.
				const config = withoutRenameHint(next);
				saved.current = { config, revision };
				setCfg(config);
				reload();
				return true;
			} catch (e) {
				toast.error('保存失败', { description: String(e) });
				return false;
			}
		});
		writes = result.then(() => {});
		try {
			return await result;
		} finally {
			saving?.(false);
		}
	}

	const chain =
		pendingChain ??
		(Array.isArray(cfg?.fallback_chain)
			? cfg.fallback_chain
			: Array.isArray(cfg?.fallbackChain)
				? cfg.fallbackChain
				: []);
	function saveChain(next: string[]) {
		if (!cfg || loadError) return;
		setPendingChain(next);
		void persist((base) => {
			const key =
				base.fallback_chain !== undefined || base.fallbackChain === undefined
					? 'fallback_chain'
					: 'fallbackChain';
			return { ...base, [key]: next };
		}, 'chain').then(() => {
			// A late success or failure must not undo a more recent edit.
			setPendingChain((current) => (current === next ? undefined : current));
		});
	}

	return {
		cfg,
		cfgPath,
		loadError,
		persist,
		savingEditor,
		savingOrch,
		chain,
		saveChain,
	};
}

function withoutRenameHint(next: Config) {
	const providers = next.providers;
	for (const name of Object.keys(providers ?? {})) {
		if (providers[name].renamed_from) {
			const provider = { ...providers[name] };
			delete provider.renamed_from;
			return { ...next, providers: { ...providers, [name]: provider } };
		}
	}
	return next;
}
