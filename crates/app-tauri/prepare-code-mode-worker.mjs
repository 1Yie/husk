import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const app = dirname(fileURLToPath(import.meta.url));
const workspace = resolve(app, "../..");
const release = process.argv.includes("--release");
function run(command, args) {
	const result = spawnSync(command, args, {
		cwd: workspace,
		encoding: "utf8",
	});
	if (result.error || result.status !== 0) {
		process.stderr.write(result.stderr || String(result.error));
		process.exit(result.status || 1);
	}
	return result.stdout;
}

const target =
	process.env.TAURI_ENV_TARGET_TRIPLE ||
	run("rustc", ["-vV"]).match(/^host: (.+)$/m)?.[1];
if (!target || !/^[a-zA-Z0-9_.-]+$/.test(target)) {
	throw new Error("A single Rust target triple is required for the Code Mode worker");
}
const metadata = JSON.parse(run("cargo", ["metadata", "--no-deps", "--format-version", "1"]));
const args = [
	"build", "--locked", "-p", "husk-host", "--bin", "husk-code-mode-worker",
	...(process.env.TAURI_ENV_TARGET_TRIPLE ? ["--target", target] : []),
	...(release ? ["--release"] : []),
];
if (process.platform === "win32") {
	run("cargo", args);
} else {
	run("nice", ["-n", "10", "cargo", ...args]);
}
const extension = target.includes("windows") ? ".exe" : "";
const binary = `husk-code-mode-worker${extension}`;
const destination = join(app, "binaries", `husk-code-mode-worker-${target}${extension}`);
mkdirSync(dirname(destination), { recursive: true });
copyFileSync(
	join(metadata.target_directory, ...(process.env.TAURI_ENV_TARGET_TRIPLE ? [target] : []),
		release ? "release" : "debug", binary),
	destination,
);
process.stdout.write(`Prepared Code Mode worker: ${destination}\n`);
