import type { DraftSessionSettings } from '@/features/chat/components/composer-bar';
import {
	setAgentMode,
	setModel,
	setPermissionMode,
	setThinkingLevel,
	type SessionTarget,
} from '@/lib/agent-ipc/commands';
import {
	confirmedModelInfo,
	setFastMode,
	setOrch,
} from '@/lib/agent-ipc/sessions';

/** The first prompt may only use settings confirmed by its own live actor.
 * A rejected command, a lost reply, or a stale selection leaves the draft intact. */
export async function applyDraftSettings(
	target: SessionTarget,
	draft: DraftSessionSettings,
	current: () => boolean
) {
	const { root, id } = target;
	if (!current()) return false;
	const { permissionMode, agentMode, orch } = draft;
	// The picker retains these choices so toggling Orch off can restore them.
	// While Orch is active they belong to a different, inactive deployment.
	const { provider, model, thinkingLevel, fastMode } =
		orch === 'on' ? {} : draft;
	const manual = !!model && !!provider;
	if (
		!manual &&
		!permissionMode &&
		!agentMode &&
		!thinkingLevel &&
		!fastMode &&
		!orch
	)
		return current();
	if (permissionMode) await setPermissionMode(target, permissionMode);
	if (current() && agentMode) await setAgentMode(target, agentMode);
	if (current() && manual) await setModel(target, provider, model);
	if (current() && thinkingLevel) await setThinkingLevel(target, thinkingLevel);
	if (!current()) return false;

	// SetModel is queued. Fast is normalized against the live deployment,
	// so it cannot be applied while the old model is still active.
	const verify = async () => {
		const info = await confirmedModelInfo(root, id);
		if (
			(manual &&
				(info.active_provider !== provider || info.active_model !== model)) ||
			(permissionMode && info.active_permission_mode !== permissionMode) ||
			(agentMode && info.active_agent_mode !== agentMode) ||
			(thinkingLevel && (info.active_thinking_level ?? 'off') !== thinkingLevel)
		)
			throw new Error('会话设置尚未生效');
		return info;
	};
	if (manual && fastMode) await verify();
	if (current() && fastMode) {
		const applied = await setFastMode(fastMode, id, root);
		if (applied.fast_mode !== fastMode) throw new Error('速度设置尚未生效');
	}
	if (current() && orch) {
		const applied = await setOrch(orch, id, root);
		if (applied.mode !== orch) throw new Error('编排器设置尚未生效');
	}
	if (!current()) return false;
	const info = await verify();
	if (
		(fastMode && info.active_fast_mode !== fastMode) ||
		(orch && info.active_orch !== orch)
	)
		throw new Error('会话设置尚未生效');
	return current();
}
