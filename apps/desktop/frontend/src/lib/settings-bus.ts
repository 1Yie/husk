/**
 * Settings bus — 设置 is an overlay the shell owns (App.tsx), so anything
 * inside the app can ask for it, on a specific page, without threading state
 * through the whole tree.
 */

/** The pages a local command can land on. */
export type SettingsTarget =
	| 'general'
	| 'shortcuts'
	| 'model'
	| 'orch'
	| 'skills'
	| 'memory'
	| 'terminal'
	| 'control'
	// Existing links can still target a section of the control page.
	| 'browser'
	| 'computer';

const EVENT = 'husk:open-settings';

/** Ask the shell to open 设置 on `page`. */
export function openSettings(page: SettingsTarget = 'general') {
	window.dispatchEvent(
		new CustomEvent<{ page: SettingsTarget }>(EVENT, { detail: { page } })
	);
}

/** Shell side: subscribe, get the requested page. */
export function onOpenSettings(
	handler: (page: SettingsTarget) => void
): () => void {
	const listener = (event: Event) => {
		const page = (event as CustomEvent<{ page?: SettingsTarget }>).detail?.page;
		handler(page ?? 'general');
	};
	window.addEventListener(EVENT, listener);
	return () => window.removeEventListener(EVENT, listener);
}

export type OnboardingStep = 0 | 1 | 2 | 3;

const ONBOARDING_EVENT = 'husk:open-onboarding';

/** Ask the shell to open the initial onboarding overlay on `step` (0 = welcome). */
export function openOnboarding(step: OnboardingStep = 0) {
	window.dispatchEvent(
		new CustomEvent<{ step: OnboardingStep }>(ONBOARDING_EVENT, {
			detail: { step },
		})
	);
}

/** Shell side: subscribe to manual onboarding re-entry requests. */
export function onOpenOnboarding(
	handler: (step: OnboardingStep) => void
): () => void {
	const listener = (event: Event) => {
		const step = (event as CustomEvent<{ step?: OnboardingStep }>).detail?.step;
		handler(step ?? 0);
	};
	window.addEventListener(ONBOARDING_EVENT, listener);
	return () => window.removeEventListener(ONBOARDING_EVENT, listener);
}
