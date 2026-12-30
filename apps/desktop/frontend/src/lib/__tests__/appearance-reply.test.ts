import { expect, test, vi } from 'vitest';
import type { AppearanceConfig } from '@/lib/agent-ipc';

test('system theme changes preserve updated reply preferences', async () => {
	const media = Object.assign(new EventTarget(), { matches: false });
	vi.stubGlobal('matchMedia', () => media);
	try {
		const { initAppearance, applyAppearance } = await import('../appearance');
		const cfg = {
			theme_mode: 'system',
			ui_font: '',
			code_font: '',
			reply_display: 'auto',
			contrast: 45,
		} as AppearanceConfig;
		const stop = initAppearance(cfg);
		applyAppearance({ ...cfg, reply_display: 'markdown' });
		media.matches = true;
		media.dispatchEvent(new Event('change'));
		expect(document.documentElement.dataset.replyDisplay).toBe('markdown');
		expect(document.documentElement.classList.contains('dark')).toBe(true);
		stop();
	} finally {
		vi.unstubAllGlobals();
	}
});
