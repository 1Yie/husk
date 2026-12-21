import {
	toast as notch,
	type NotchToastAction,
	type NotchToastOptions,
} from 'notch-toast';
import { create } from 'zustand';

type Options = Omit<NotchToastOptions, 'dismissible'> & {
	description?: string;
	cancel?: NotchToastAction;
};

type Details = Pick<Options, 'action' | 'cancel'> & {
	heading: string;
	body: string;
};

export const useToastDetails = create<{ current: Details | null }>(() => ({
	current: null,
}));

function summary(text: string) {
	const firstLine = text.split('\n', 1)[0].trim();
	return Array.from(firstLine).length > 36
		? Array.from(firstLine).slice(0, 34).join('') + '…'
		: firstLine;
}

// Notch has one action slot. Keep reports, long errors and secondary
// actions accessible without turning the title bar into a scroll pane.
function show(kind: 'success' | 'error' | 'warning' | 'info') {
	return (title: string, options: Options = {}) => {
		const { description, action, cancel, duration, ...rest } = options;
		const text = description ? `${title} · ${description}` : title;
		const detailed =
			!!cancel || text.includes('\n') || Array.from(text).length > 36;
		const heading = detailed ? summary(title) : text;
		const button = detailed
			? {
					label: '查看',
					onClick: () =>
						useToastDetails.setState({
							current: {
								heading,
								body: [heading === title ? '' : title, description]
									.filter(Boolean)
									.join('\n\n'),
								action,
								cancel,
							},
						}),
				}
			: action;
		const id = notch[kind](heading, {
			...rest,
			dismissible: true,
			duration: duration ?? (detailed ? 8000 : 4000),
			action: button && {
				label: button.label,
				onClick: () => {
					notch.dismiss(id);
					button.onClick();
				},
			},
		});
		return id;
	};
}

export const toast = {
	info: show('info'),
	success: show('success'),
	error: show('error'),
	warning: show('warning'),
	dismiss: notch.dismiss,
};
