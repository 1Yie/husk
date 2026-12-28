import { invoke } from '@tauri-apps/api/core';

export interface ComputerSettings {
	enabled: boolean;
	showCursor: boolean;
	smooth: boolean;
	clickFeedback: boolean;
}

export const computerSettings = (config?: ComputerSettings) =>
	invoke<ComputerSettings>('computer_settings', { config });
