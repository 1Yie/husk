import { invoke } from './invoke';

export interface ComputerSettings {
	enabled: boolean;
	revision?: string;
	showCursor: boolean;
	smooth: boolean;
	clickFeedback: boolean;
}

export const computerSettings = (config?: ComputerSettings) =>
	invoke<ComputerSettings>('computer_settings', { config });
