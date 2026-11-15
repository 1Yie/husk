/** Visible tool name. The row keeps the id for matching; the chip shows this. */
const NAMED: Record<string, string> = {
	wait_child: '等待子代理',
};

export function displayToolLabel(label: string): string {
	const named = NAMED[label];
	if (named) return named;
	if (!/^[a-z0-9_]+$/.test(label)) return label;
	return label
		.split('_')
		.filter(Boolean)
		.map((part) => part.charAt(0).toUpperCase() + part.slice(1))
		.join(' ');
}
