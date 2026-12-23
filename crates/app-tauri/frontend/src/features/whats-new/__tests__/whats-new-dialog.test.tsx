import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import { getVersion } from '@tauri-apps/api/app';
import { useDockStore } from '@/features/chat/components/dock/state';
import { onComposerPrefill } from '@/lib/selection-bus';
import { WhatsNewDialog } from '../whats-new-dialog';
import { WHATS_NEW_STORAGE_KEY, resolveWhatsNewRelease } from '../storage';
import { RELEASES } from '../releases';

import { openSettings } from '@/lib/settings-bus';

vi.mock('@/lib/settings-bus', async (importOriginal) => {
	const actual = await importOriginal<typeof import('@/lib/settings-bus')>();
	return { ...actual, openSettings: vi.fn() };
});

vi.mock('@tauri-apps/api/app', () => ({
	getVersion: vi.fn(),
}));

const mockedGetVersion = vi.mocked(getVersion);

describe('WhatsNewDialog', () => {
	beforeEach(() => {
		localStorage.clear();
		mockedGetVersion.mockReset();
	});

	test('resolveWhatsNewRelease tracks seen versions and skips empty releases', () => {
		expect(resolveWhatsNewRelease('0.5.1', '0.5.0')).toEqual({
			release: RELEASES[0],
			shouldRecordSilently: false,
		});
		expect(resolveWhatsNewRelease('0.5.1', '0.5.1')).toEqual({
			release: null,
			shouldRecordSilently: false,
		});
		expect(resolveWhatsNewRelease('9.9.9', '0.5.1')).toEqual({
			release: null,
			shouldRecordSilently: true,
		});
	});

	test('shows once on an upgraded version with highlights and persists dismissal', async () => {
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.0');
		mockedGetVersion.mockResolvedValue('0.5.1');

		const { rerender } = render(<WhatsNewDialog enabled={false} />);
		expect(screen.queryByRole('dialog')).toBeNull();

		rerender(<WhatsNewDialog enabled />);
		expect(await screen.findByRole('dialog')).toBeInTheDocument();
		expect(screen.getByText('新功能')).toBeInTheDocument();
		expect(screen.getByText('立即体验')).toBeInTheDocument();

		fireEvent.click(screen.getByRole('button', { name: '稍后' }));
		await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
		expect(localStorage.getItem(WHATS_NEW_STORAGE_KEY)).toBe('0.5.1');
	});

	test('does not reopen when the current version was already seen', async () => {
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.1');
		mockedGetVersion.mockResolvedValue('0.5.1');

		render(<WhatsNewDialog enabled />);
		await waitFor(() => expect(mockedGetVersion).toHaveBeenCalledTimes(1));
		expect(screen.queryByRole('dialog')).toBeNull();
	});

	test('silently records versions without release highlights', async () => {
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.1');
		mockedGetVersion.mockResolvedValue('9.9.9');

		render(<WhatsNewDialog enabled />);
		await waitFor(() =>
			expect(localStorage.getItem(WHATS_NEW_STORAGE_KEY)).toBe('9.9.9')
		);
		expect(screen.queryByRole('dialog')).toBeNull();
	});

	test('renders cleanly when optional features are omitted', async () => {
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.0');
		mockedGetVersion.mockResolvedValue('0.5.1');
		render(<WhatsNewDialog enabled />);
		expect(await screen.findByRole('dialog')).toBeInTheDocument();
		expect(screen.queryByRole('list')).toBeNull();
	});

	test('renders optional features when provided', async () => {
		const slide = RELEASES[0].slides![0];
		const saved = slide.features;
		slide.features = [{ icon: 'computer', text: '示例亮点' }];
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.0');
		mockedGetVersion.mockResolvedValue('0.5.1');
		try {
			render(<WhatsNewDialog enabled />);
			expect(await screen.findByRole('dialog')).toBeInTheDocument();
			expect(screen.getByText('示例亮点')).toBeInTheDocument();
		} finally {
			slide.features = saved;
		}
	});

	test('switches between computer control and built-in browser slides', async () => {
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.0');
		mockedGetVersion.mockResolvedValue('0.5.1');
		render(<WhatsNewDialog enabled />);
		expect(await screen.findByRole('dialog')).toBeInTheDocument();
		expect(screen.getByText(/直接操控桌面应用/)).toBeInTheDocument();

		fireEvent.click(screen.getByRole('button', { name: '下一项' }));
		expect(
			await screen.findByRole('heading', { name: /内置智能浏览器/ })
		).toBeInTheDocument();
		expect(screen.getByText(/串联浏览、提取与操作步骤/)).toBeInTheDocument();

		fireEvent.click(screen.getByRole('button', { name: '查看第 1 项' }));
		expect(
			await screen.findByRole('heading', { name: /直接操控桌面应用/ })
		).toBeInTheDocument();
	});

	test('primary actions launch a new session with /computer prefill or open the browser dock', async () => {
		const onNewSession = vi.fn();
		const prefilled: string[] = [];
		const off = onComposerPrefill((text) => prefilled.push(text));
		useDockStore.setState({ open: false, tab: 'tools' });
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.0');
		mockedGetVersion.mockResolvedValue('0.5.1');

		const { unmount } = render(
			<WhatsNewDialog enabled onNewSession={onNewSession} />
		);
		expect(await screen.findByRole('dialog')).toBeInTheDocument();
		fireEvent.click(screen.getByRole('button', { name: '立即体验' }));
		await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
		expect(onNewSession).toHaveBeenCalledTimes(1);
		expect(prefilled).toEqual(['/computer ']);
		unmount();

		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.0');
		render(<WhatsNewDialog enabled onNewSession={onNewSession} />);
		expect(await screen.findByRole('dialog')).toBeInTheDocument();
		fireEvent.click(screen.getByRole('button', { name: '下一项' }));
		expect(
			await screen.findByRole('heading', { name: /内置智能浏览器/ })
		).toBeInTheDocument();
		fireEvent.click(screen.getByRole('button', { name: '立即体验' }));
		await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
		expect(onNewSession).toHaveBeenCalledTimes(2);
		expect(prefilled).toEqual(['/computer ', '/browser ']);
		expect(useDockStore.getState().open).toBe(true);
		expect(useDockStore.getState().tab).toBe('browser');
		off();
	});

	test('orchestrator slide jumps to orch settings', async () => {
		vi.mocked(openSettings).mockClear();
		localStorage.setItem(WHATS_NEW_STORAGE_KEY, '0.5.0');
		mockedGetVersion.mockResolvedValue('0.5.1');
		render(<WhatsNewDialog enabled />);
		expect(await screen.findByRole('dialog')).toBeInTheDocument();
		fireEvent.click(screen.getByRole('button', { name: '查看第 3 项' }));
		expect(
			await screen.findByRole('heading', { name: /智能编排器/ })
		).toBeInTheDocument();
		fireEvent.click(screen.getByRole('button', { name: '前往设置' }));
		await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
		expect(openSettings).toHaveBeenCalledWith('orch');
	});
});
