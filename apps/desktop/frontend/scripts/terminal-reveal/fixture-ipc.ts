// Product code often recovers from rejected IPC. Also report the error to
// Playwright and WebKitGTK so that catching the rejection cannot hide a gap.
export function unexpectedIpc(command: string, op?: unknown): never {
	const operation = typeof op === 'string' ? ` / ${op}` : '';
	const error = new Error(`Unhandled fixture IPC: ${command}${operation}`);
	window.reportError(error);
	throw error;
}
