import { useEffect, useRef, useState } from 'react';
import { CursorSparkles } from '@keyline-icons/react';
import { KvList, KvListContent } from '@/components/ui/kv-list';
import { SkeletonControl } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import { SettingRow, SettingsSection } from '@/features/settings/components';
import { browserSettings, type BrowserConfig } from '@/lib/agent-ipc/browser';
import {
	computerSettings,
	type ComputerSettings,
} from '@/lib/agent-ipc/computer';
import {
	watchDeviceSettings,
	type Snapshot,
} from '@/lib/agent-ipc/device-settings';
import { toast } from '@/lib/toast';
import { BrowserSection } from './browser';
import { CursorSettings, type CursorOptions } from './cursor-settings';

type Write<T> = (config: T) => Promise<Snapshot<T>>;

function useDevice<T>(
	kind: 'browser' | 'computer',
	read: () => Promise<Snapshot<T>>,
	write: Write<T>
) {
	const [snapshot, setSnapshot] = useState<Snapshot<T>>();
	const [error, setError] = useState('');
	const confirmed = useRef<Snapshot<T> | undefined>(undefined);
	const queue = useRef<{ patch: Partial<T>; persist: Write<T> }[]>([]);

	// Show each click immediately, even while the other device is catching up.
	// Saving never changes whether a switch is available.
	function display() {
		const base = confirmed.current;
		if (!base) return setSnapshot(undefined);
		const config = queue.current.reduce(
			(value, edit) => ({ ...value, ...edit.patch }),
			base.config
		);
		setSnapshot({ ...base, config });
	}

	useEffect(
		() =>
			watchDeviceSettings(
				kind,
				read,
				(next) => {
					confirmed.current = next;
					setError('');
					display();
				},
				(message) => {
					confirmed.current = undefined;
					setSnapshot(undefined);
					setError(message);
				}
			),
		[kind, read]
	);

	// IPC writes replace a whole config and require its current revision.
	// Rebase each queued field on the last response or a newer native event.
	async function flush() {
		const edits = queue.current;
		while (edits.length) {
			const base = confirmed.current;
			if (!base) {
				edits.length = 0;
				return;
			}
			const { patch, persist } = edits[0];
			try {
				const next = await persist({ ...base.config, ...patch });
				if (base === confirmed.current) confirmed.current = next;
			} catch (e) {
				toast.error(
					kind === 'browser' ? '保存浏览器设置失败' : '保存电脑控制设置失败',
					{ description: String(e) }
				);
			}
			edits.shift();
			display();
		}
	}
	function save(patch: Partial<T>, persist = write) {
		queue.current.push({ patch, persist });
		display();
		if (queue.current.length === 1) void flush();
	}
	return { ...snapshot, error, save };
}

const readBrowser = () => browserSettings('get');
const writeBrowser = (config: BrowserConfig) => browserSettings('save', config);
const readComputer = async () => ({ config: await computerSettings() });
const writeComputer = async (config: ComputerSettings) => ({
	config: await computerSettings(config),
});

// Browser settings retain the original opt-out wire format.
const browserFields = {
	showCursor: 'disableCursor',
	smooth: 'disableSmooth',
	clickFeedback: 'disableClickFeedback',
} as const;

export function ControlPane() {
	const browser = useDevice('browser', readBrowser, writeBrowser);
	const computer = useDevice('computer', readComputer, writeComputer);
	const web = browser.config;
	const desktop = computer.config;
	const webCursor = web && {
		showCursor: !web.disableCursor,
		smooth: !web.disableSmooth,
		clickFeedback: !web.disableClickFeedback,
	};

	function changeCursor(key: keyof CursorOptions, value: boolean) {
		if (!webCursor || !desktop) return;
		// Only synchronize the edited preference. Opening the page and changing
		// permissions must preserve independent preferences from earlier versions.
		if (webCursor[key] !== value)
			browser.save({ [browserFields[key]]: !value });
		if (desktop[key] !== value) computer.save({ [key]: value });
	}

	return (
		<div className="flex flex-col gap-6">
			<div id="control-browser">
				{browser.error ? (
					<p role="alert">{browser.error}</p>
				) : (
					<BrowserSection
						config={web}
						legacy={browser.legacy}
						apply={browser.save}
						clearLegacy={() =>
							browser.save({}, (config) =>
								browserSettings('clearLegacy', config)
							)
						}
					/>
				)}
			</div>
			<div id="control-computer">
				<SettingsSection title="电脑控制">
					{computer.error ? (
						<p role="alert">{computer.error}</p>
					) : (
						<KvList>
							<KvListContent>
								<SettingRow
									title="启用电脑控制"
									description="允许智能体按会话权限截屏、读取控件和操作应用"
									icon={<CursorSparkles className="size-4" />}
								>
									{desktop ? (
										<Switch
											aria-label="启用电脑控制"
											checked={desktop.enabled}
											onCheckedChange={(enabled) => computer.save({ enabled })}
										/>
									) : (
										<SkeletonControl kind="switch" />
									)}
								</SettingRow>
							</KvListContent>
						</KvList>
					)}
				</SettingsSection>
			</div>
			<CursorSettings
				browser={webCursor}
				computer={desktop}
				unavailable={!!(browser.error || computer.error)}
				disabled={
					!web ||
					!desktop ||
					!(desktop.enabled || (web.enabled && !web.blockAgent))
				}
				onChange={changeCursor}
			/>
		</div>
	);
}
