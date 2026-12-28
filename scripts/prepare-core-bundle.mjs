// Tauri's pre-dev and pre-build hooks run before it takes Cargo's build lock.
// A raw cargo check does not require pre-existing generated sidecars.
import { execFileSync } from 'node:child_process';
import {
	copyFileSync,
	mkdirSync,
	mkdtempSync,
	renameSync,
	rmSync,
} from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const output = (command, args) =>
	execFileSync(command, args, { cwd: root, encoding: 'utf8' }).trim();
const metadata = JSON.parse(
	output('cargo', ['metadata', '--locked', '--no-deps', '--format-version=1'])
);
const host = output('rustc', ['--print', 'host-tuple']);
const target = process.env.TAURI_ENV_TARGET_TRIPLE || host;
if (!/^[a-zA-Z0-9_.-]+$/.test(target) || !target.includes('-'))
	throw new Error('Invalid Tauri target triple');
const dev = process.argv.includes('--dev');
const debug = dev || ['1', 'true'].includes(process.env.TAURI_ENV_DEBUG);
const sidecars = ['husk-core', 'husk-acp', 'husk-code-mode-worker'];
if (target.includes('-linux-')) {
	sidecars.push('agent-sandbox-launcher');
}
// Dev without --target runs out of target/debug. Release CI passes --target
// even when building natively. The bundle reads the staged triple below.
const explicit = target !== host || process.env.HUSK_BUNDLE_TARGET === target;
console.log(
	'Preparing Husk Core, ACP and Worker',
	target,
	debug ? 'debug' : 'release'
);
function build(packages) {
	const options = ['build', '--locked', ...packages];
	if (explicit) options.push('--target', target);
	if (!debug) options.push('--release');
	if (process.platform === 'win32')
		execFileSync('cargo', options, { cwd: root, stdio: 'inherit' });
	else
		execFileSync('nice', ['-n', '10', 'cargo', ...options], {
			cwd: root,
			stdio: 'inherit',
		});
}
build(['-p', 'husk-core', '-p', 'husk-acp', '-p', 'husk-worker', '--bins']);
// Select only the launcher from the same locked Git package as the host.
if (target.includes('-linux-'))
	build(['-p', 'agent-sandbox', '--bin', 'agent-sandbox-launcher']);
const bin = join(
	metadata.target_directory,
	explicit ? target : '',
	debug ? 'debug' : 'release'
);
const dest = join(root, 'apps/desktop/binaries');
mkdirSync(dest, { recursive: true });
const stage = mkdtempSync(join(dest, '.core-'));
const suffix = target.includes('windows') ? '.exe' : '';
try {
	for (const name of sidecars) {
		const filename = name + '-' + target + suffix;
		copyFileSync(join(bin, name + suffix), join(stage, filename));
		renameSync(join(stage, filename), join(dest, filename));
	}
} finally {
	rmSync(stage, { recursive: true, force: true });
}
