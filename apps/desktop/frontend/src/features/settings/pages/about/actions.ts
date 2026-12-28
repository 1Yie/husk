import { openUrl } from '@/lib/agent-ipc/sessions';
import { toast } from '@/lib/toast';
import { useUpdateStore } from '@/features/update/stores/update-store';

export const REPO_URL = 'https://github.com/1Yie/husk';
export const HELP_LINKS = {
	docs: 'https://husk.ingstar.im/docs',
	feedback: `${REPO_URL}/issues`,
};

export function visit(url: string) {
	void openUrl(url).catch((e) =>
		toast.error('打开链接失败', { description: String(e) })
	);
}

// Both the About pane and the macOS menu use the same update dialog. A
// manual check never starts a download or an installation on its own.
export async function checkForUpdates(setStatus?: (text: string) => void) {
	const store = useUpdateStore.getState();
	if (store.checking) return;
	try {
		const r = await store.check();
		if (!r) return;
		if (r.is_newer && r.latest) {
			setStatus?.(`新版本 v${r.latest} 可用`);
		} else if (r.latest) {
			setStatus?.('已是最新版本');
			toast.info(`已是最新版本 v${r.current}`);
		} else {
			setStatus?.('尚无正式发布版');
			toast.info('尚无正式发布版');
		}
	} catch (e) {
		setStatus?.('检查更新失败');
		toast.error('检查更新失败', { description: String(e) });
	}
}
