// node scripts/session-open/check.mjs [--webkit]
import assert from 'node:assert/strict';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { createServer } from 'vite';
import {
	checkCursor,
	checkPointerMove,
	checkOptions,
	launchBrowser,
} from '../terminal-reveal/browser-check.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');
const { engine } = checkOptions([]);
const server = await createServer({
	configFile: path.join(root, 'tool-catalog.ts'),
	root,
	cacheDir: 'node_modules/.vite-session-open',
	logLevel: 'error',
	plugins: [react()],
	resolve: {
		alias: [
			{
				find: /^@tauri-apps\/api\/(app|core|event|window)$/,
				replacement: path.join(here, 'tauri.ts'),
			},
			{ find: '@', replacement: path.join(root, 'src') },
		],
	},
	server: { host: '127.0.0.1', port: 0, hmr: false, watch: null },
});
let browser;
try {
	await server.listen();
	browser = await launchBrowser(engine);
	const page = await browser.newPage({
		viewport: { width: 1280, height: 800 },
	});
	const errors = [];
	page.on('pageerror', (e) => {
		console.error(e);
		errors.push(e.message);
	});
	page.on('console', (msg) => {
		if (msg.type() === 'error') errors.push(msg.text());
	});
	await page.goto(server.resolvedUrls.local[0]);
	const stream = page.locator('[data-terminal-scroll]');
	const greeting = stream.locator('[data-empty-ascii-logo]');
	const open = (id) =>
		page
			.locator('[role=button]')
			.getByText(`Conversation ${id}`, { exact: true })
			.first()
			.click();
	const checkHistory = async (id) => {
		await stream
			.getByText(`Saved reply ${id}`, { exact: true })
			.or(greeting)
			.waitFor();
		assert.equal(
			await greeting.count(),
			0,
			`Conversation ${id} opened on the empty greeting`
		);
		assert.ok(
			await stream.getByText(`Saved prompt ${id}`, { exact: true }).isVisible()
		);
		assert.ok(
			await stream.getByText(`Saved reply ${id}`, { exact: true }).isVisible()
		);
	};
	try {
		await checkHistory(1);
		page.setDefaultTimeout(5000);
		const sidebar = page.locator('#session-navigation');
		const action = (name) => sidebar.getByRole('button', { name, exact: true });
		const create = action('新建会话');
		await create.hover();
		await page.waitForFunction(() => {
			const tip = document.querySelector('[role="tooltip"]');
			return (
				tip?.textContent.includes('新建会话') &&
				getComputedStyle(tip).opacity === '1'
			);
		});
		await checkCursor(create);
		// Use raw coordinates so a retry cannot hide a tooltip blocking the click.
		const { x, y } = await checkCursor(action('创建项目'));
		await page.mouse.click(x, y);
		const dialog = page.getByRole('dialog', { name: '创建项目' });
		await dialog.waitFor();
		await page.keyboard.press('Escape');
		await dialog.waitFor({ state: 'detached' });
		await checkPointerMove(action('设置'));
		await checkPointerMove(action('通知'));
		// The settings overlay keeps the workspace alive. A grip underneath it
		// must stop receiving events even before the user releases the mouse.
		const grip = page.getByRole('separator', { name: '调整会话侧栏宽度' });
		const width = await grip.getAttribute('aria-valuenow');
		const start = await checkCursor(grip, 'col-resize');
		await page.mouse.move(start.x, start.y);
		await page.mouse.down();
		await page.mouse.move(start.x + 30, start.y);
		assert.equal(await grip.getAttribute('data-resizing'), '');
		await page.evaluate(() =>
			window.dispatchEvent(new CustomEvent('husk:open-settings'))
		);
		const back = page.getByRole('button', { name: '返回工作区', exact: true });
		await back.waitFor();
		await checkPointerMove(back);
		await page.mouse.up();
		await back.click();
		await back.waitFor({ state: 'detached' });
		assert.equal(await grip.getAttribute('aria-valuenow'), width);
		await checkPointerMove(
			sidebar.getByText('Conversation 2', { exact: true }).first()
		);
		// WebKit leaves editable text at the native auto cursor.
		await checkCursor(page.locator('textarea[data-composer]').first(), [
			'text',
			'auto',
		]);
		await checkCursor(
			page.getByRole('button', { name: '无法发送 (请输入内容)' }).first(),
			'not-allowed'
		);
		await open(2);
		await checkHistory(2);
		await open(3);
		await checkHistory(3);
		// Let the real event pump create a provisional view before returning
		// the saved transcript. The alert must survive the completed fold.
		await open(4);
		const publication = page
			.getByRole('alert')
			.filter({ hasText: 'recovery.ts' });
		await publication.waitFor();
		await page.evaluate(() => window.sessionFixture.release());
		await checkHistory(4);
		assert.ok(await publication.isVisible());
		assert.deepEqual(
			await page.evaluate(() => [...window.sessionFixture.advanced]),
			[2, 3, 4]
		);

		await open(5);
		await page.waitForFunction(() => window.sessionFixture.waiting === 5);
		await open(6);
		await page.evaluate(() => window.sessionFixture.release());
		await checkHistory(6);
		assert.equal(await stream.getByText('Saved reply 5').count(), 0);
		assert.equal(await publication.count(), 0);

		await open(7);
		await greeting.waitFor();
		assert.equal(await stream.locator('[id^="chat-turn-"]').count(), 0);

		await open(8);
		await greeting.waitFor({ state: 'detached' });
		await checkHistory(8);
		assert.deepEqual(
			await page.evaluate(() => window.sessionFixture.recovery),
			['open', 'workspace_info', 'recover_view']
		);
		assert.deepEqual(
			await page.evaluate(() => window.sessionFixture.opens),
			[1, 2, 3, 4, 5, 6, 7, 8]
		);
		await page
			.getByRole('button', { name: '新建会话', exact: true })
			.first()
			.click();
		const choosePermission = async (name) => {
			await page
				.getByRole('button', { name: /^(权限模式|模式与权限)/ })
				.first()
				.click();
			await page.getByRole('menuitem', { name, exact: true }).click();
		};
		await choosePermission('只读');
		const input = page.locator('textarea[data-composer]').first();
		const attachment = page.getByRole('button', { name: '移除 note.png' });
		await input.fill('draft proof');
		await input.evaluate((el) => {
			const clipboardData = new DataTransfer();
			clipboardData.items.add(
				new File(['image'], 'note.png', { type: 'image/png' })
			);
			const event = new Event('paste', { bubbles: true, cancelable: true });
			Object.defineProperty(event, 'clipboardData', { value: clipboardData });
			el.dispatchEvent(event);
		});
		await attachment.waitFor();
		const trace = ['new'];
		for (const fault of ['reject', 'stale', 'lost', 'delayed', 'ok']) {
			if (fault === 'delayed') await choosePermission('默认');
			await page.evaluate((f) => {
				window.sessionFixture.fault = f;
			}, fault);
			await input.press('Enter');
			trace.push(fault === 'delayed' ? 'default' : 'readOnly');
			if (['ok', 'stale', 'delayed'].includes(fault)) trace.push('confirm');
			if (fault === 'ok') trace.push('prompt');
			await page.waitForFunction(
				(n) => window.sessionFixture.trace.length >= n,
				trace.length
			);
			if (fault === 'delayed') {
				await choosePermission('只读');
				await page.evaluate(() => window.sessionFixture.release());
			}
			if (fault !== 'ok') {
				await page.waitForFunction(
					() =>
						window.sessionFixture.prompts.length > 0 ||
						document.querySelector('textarea[data-composer]').value ===
							'draft proof'
				);
				assert.deepEqual(
					await page.evaluate(() => window.sessionFixture.prompts),
					[],
					`Unexpected first prompt after ${fault}`
				);
				await attachment.waitFor();
			}
			assert.deepEqual(
				await page.evaluate(() => window.sessionFixture.trace),
				trace
			);
		}
		const sent = await page.evaluate(() => window.sessionFixture.prompts);
		assert.equal(sent.length, 1);
		assert.match(sent[0], /draft proof/);
		assert.equal(sent[0].split('/repo/note.png').length, 2);
		assert.equal(await input.inputValue(), '');
		await attachment.waitFor({ state: 'detached' });
		assert.deepEqual(errors, []);
		console.log(
			`${engine} passed: first click during newer events, rapid switching, empty session, lost open reply, first-send settings and attachment retry`
		);
	} catch (error) {
		console.error(await page.locator('body').innerText());
		throw error;
	}
} finally {
	await browser?.close();
	await server.close();
}
