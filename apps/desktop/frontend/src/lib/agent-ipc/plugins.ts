import { invoke } from './invoke';
import type { PluginItem } from './sessions';

export interface PluginInventory {
	plugins: PluginItem[];
	grantTarget: string;
	workspaceAvailable: boolean;
}
export function listPlugins() {
	return invoke<PluginInventory>('agent_session', { op: 'plugin_list' });
}

export function installPlugin(
	manifest: Record<string, unknown>,
	repoLocal: boolean,
	grantTarget: string,
	previous?: PluginItem
) {
	return invoke<{ success: boolean }>('agent_session', {
		op: 'plugin_install',
		payload: {
			id: manifest.id,
			manifest,
			repoLocal,
			grantTarget,
			...(previous && {
				source: previous.dir,
				revision: previous.revision,
				epoch: previous.epoch,
			}),
		},
	});
}

export type PluginMention = {
	id: string;
	name: string;
	tools: boolean;
	commands: string[];
	descriptions?: Record<string, string>;
};
export function pluginMentions() {
	return invoke<PluginMention[]>('agent_session', { op: 'plugin_mentions' });
}

export function uninstallPlugin({
	id,
	dir: source,
	revision,
	epoch,
	grantTarget,
}: PluginItem) {
	return invoke<{ success: boolean }>('agent_session', {
		op: 'plugin_uninstall',
		payload: { id, source, revision, epoch, grantTarget },
	});
}

export function readPluginCatalog(url: string) {
	return invoke<unknown[]>('agent_session', {
		op: 'plugin_catalog',
		payload: { url },
	});
}

export function savePluginSettings(
	p: PluginItem,
	settings: Record<string, string>
) {
	return invoke<{ success: boolean }>('agent_session', {
		op: 'plugin_settings',
		payload: {
			id: p.id,
			source: p.dir,
			revision: p.revision,
			epoch: p.epoch,
			grantTarget: p.grantTarget,
			repoLocal: p.repoLocal,
			settings,
		},
	});
}
