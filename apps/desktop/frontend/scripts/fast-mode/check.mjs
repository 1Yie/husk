// FAST_MODE_EXECUTABLE=/usr/bin/google-chrome node scripts/fast-mode/check.mjs
// Real browser/CSS, isolated ModelPicker fixture (no native IPC or paid API calls).
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { createServer } from 'vite';
import {
	checkOptions,
	launchBrowser,
} from '../terminal-reveal/browser-check.mjs';

const { mode, engine } = checkOptions(['models', 'motion', 'settings']);
const runtimeErrors = [];
const root = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	'../..'
);
process.chdir(root);
const output = process.env.FAST_MODE_ARTIFACTS || '/tmp/husk-fast-mode';
await fs.mkdir(output, { recursive: true });
const server = await createServer({
	configFile: path.join(root, 'tool-catalog.ts'),
	root,
	cacheDir: 'node_modules/.vite-fast-mode',
	optimizeDeps: {
		entries: [
			'scripts/fast-mode/fixture.tsx',
			'scripts/fast-mode/settings-fixture.tsx',
		],
	},
	plugins: [
		react(),
		{
			name: 'fast-mode-fixture',
			configureServer(vite) {
				vite.middlewares.use('/fast-mode', async (_req, res) => {
					res.setHeader('Content-Type', 'text/html');
					res.end(
						await vite.transformIndexHtml(
							'/fast-mode',
							'<html><head><link rel="icon" href="data:,"><meta name="viewport" content="width=device-width,initial-scale=1"></head><body><div id="root"></div><script type="module" src="/scripts/fast-mode/fixture.tsx"></script></body></html>'
						)
					);
				});
				vite.middlewares.use('/fast-settings', async (_req, res) => {
					res.setHeader('Content-Type', 'text/html');
					res.end(
						await vite.transformIndexHtml(
							'/fast-settings',
							'<html><head><meta name="viewport" content="width=device-width,initial-scale=1"></head><body><div id="root"></div><script type="module" src="/scripts/fast-mode/settings-fixture.tsx"></script></body></html>'
						)
					);
				});
			},
		},
	],
	resolve: {
		alias: {
			'@': path.join(root, 'src'),
			'@tauri-apps/api/core': path.join(root, 'scripts/fast-mode/tauri.ts'),
			'@tauri-apps/api/event': path.join(root, 'scripts/fast-mode/tauri.ts'),
			'@tauri-apps/api/window': path.join(root, 'scripts/fast-mode/tauri.ts'),
		},
	},
	server: { host: '127.0.0.1', port: 0, watch: null },
});

function luminance(color) {
	const rgb = color.map((n) => {
		const v = n / 255;
		return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
	});
	return rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722;
}

async function navigate(page, url, clearErrors = () => {}) {
	page.on('pageerror', (error) => runtimeErrors.push(error.message));
	let changed = false;
	const onFailure = (request) => {
		if (request.failure()?.errorText.includes('ERR_NETWORK_CHANGED'))
			changed = true;
	};
	page.on('requestfailed', onFailure);
	try {
		await page.goto(url, { waitUntil: 'networkidle' });
		if (changed) {
			console.warn('Retrying local fixture after ERR_NETWORK_CHANGED');
			changed = false;
			clearErrors();
			await page.reload({ waitUntil: 'networkidle' });
		}
		assert.equal(
			changed,
			false,
			'fixture transport must recover from a local network change'
		);
	} finally {
		page.off('requestfailed', onFailure);
	}
}

let browser;
try {
	await server.listen();
	browser = await launchBrowser(engine, process.env.FAST_MODE_EXECUTABLE);
	if (mode === 'models') {
		for (const theme of ['light', 'dark']) {
			const page = await browser.newPage({
				viewport: { width: 360, height: 500 },
				deviceScaleFactor: 2,
				reducedMotion: 'no-preference',
			});
			page.setDefaultTimeout(4500);
			await navigate(
				page,
				`${server.resolvedUrls.local[0]}fast-mode?providers&theme=${theme}`
			);
			await page.getByRole('button', { name: /^当前模型:/ }).click();
			await page.getByRole('menuitem', { name: /^模型/ }).click();
			const menu = page.getByRole('menu');
			const search = menu.getByRole('textbox', { name: '搜索模型' });
			await search.click();
			await page.waitForTimeout(360);
			const checkRing = async () => {
				assert.equal((await menu.boundingBox()).width, 320);
				assert.equal(
					(
						await menu
							.getByRole('button', { name: '返回' })
							.locator('..')
							.boundingBox()
					).height,
					28
				);
				const room = await search.evaluate((el) => {
					const r = el.getBoundingClientRect();
					let room = Infinity;
					for (
						let parent = el.parentElement;
						parent;
						parent = parent.parentElement
					) {
						if (getComputedStyle(parent).overflow === 'visible') continue;
						const b = parent.getBoundingClientRect();
						room = Math.min(
							room,
							r.top - b.top,
							b.bottom - r.bottom,
							r.left - b.left,
							b.right - r.right
						);
					}
					return room;
				});
				assert.ok(room >= 4, 'search focus ring needs clearance: ' + room);
				console.log(theme, 'focus clearance', room);
			};
			await checkRing();
			await menu.screenshot({
				path: path.join(output, theme + '-models-focus.png'),
			});
			assert.equal(await menu.locator('[aria-current=true]').count(), 1);
			await search.fill('command V4.1');
			await page.waitForTimeout(300);
			await checkRing();
			assert.equal(await menu.getByRole('menuitem').count(), 1);
			await menu.screenshot({
				path: path.join(output, theme + '-models-filtered.png'),
			});
			await search.fill('no-such-model');
			await menu.getByText('没有匹配的模型').waitFor();
			await menu
				.getByRole('status')
				.getByRole('button', { name: '清除搜索' })
				.click();
			assert.equal(await search.inputValue(), '');
			await search.fill('gpt-6-luna');
			await search.press('ArrowDown');
			assert.ok(
				await menu
					.getByRole('menuitem', { name: /GPT 6 Luna/ })
					.evaluate((el) => document.activeElement === el)
			);
			await page.keyboard.press('Enter');
			await page.getByRole('menuitem', { name: /^思考/ }).waitFor();
			await page
				.getByRole('button', { name: /当前模型: .*OpenAI\/gpt-6-luna/ })
				.waitFor({ timeout: 5000 });
			await page.close();
		}
	} else if (mode === 'motion') {
		const page = await browser.newPage({
			viewport: { width: 720, height: 500 },
			reducedMotion: 'no-preference',
		});
		page.on('pageerror', (error) => console.error(error.message));
		page.on('requestfailed', (request) =>
			console.error(request.url(), request.failure())
		);
		page.on('console', (message) => {
			if (message.type() === 'error') console.error(message.text());
		});
		await navigate(page, `${server.resolvedUrls.local[0]}fast-mode?many=1`);
		await page.getByRole('button', { name: /^当前模型:/ }).click();
		const menu = page.getByRole('menu');
		const menuWidth = () =>
			menu.evaluate(async (node) => {
				await new Promise(requestAnimationFrame);
				await Promise.all(
					node
						.getAnimations({ subtree: true })
						.filter((a) => a.effect.getTiming().iterations !== Infinity)
						.map((a) => a.finished.catch(() => {}))
				);
				await new Promise(requestAnimationFrame);
				return node.offsetWidth;
			});
		const manualWidth = await menuWidth();
		await page.getByRole('menuitem', { name: /^模型/ }).click();
		const list = menu.getByRole('group');
		assert.equal(manualWidth, 240);
		assert.equal(await menuWidth(), 320);
		await list.getByRole('menuitem').first().press('End');
		await page.waitForFunction(
			() =>
				document.querySelector('[role="menu"] [role="group"]')?.scrollTop > 0
		);
		assert.ok(
			await list
				.getByRole('menuitem')
				.last()
				.evaluate((node) => node === document.activeElement)
		);
		await page.getByRole('button', { name: '返回', exact: true }).click();
		await page.getByRole('menuitem', { name: /^思考/ }).click();
		assert.ok((await menuWidth()) > manualWidth);
		const fast = page.getByRole('switch', { name: 'Fast 模式' });
		const slider = page.getByRole('slider');
		const wave = slider.locator('[data-effort-wave]');
		const thumb = slider.locator('[data-effort-thumb]');
		const initialTier = await slider.getAttribute('aria-valuenow');
		const capture = async (name) => {
			await menu.screenshot({ path: path.join(output, name + '.png') });
		};
		await capture('effort-max');
		const frames = new Set();
		for (let i = 0; i < 12; i++) {
			frames.add(await wave.textContent());
			await page.waitForTimeout(100);
		}
		assert.ok(frames.size > 1);
		// Start sampling before a real pointer press. Synthetic pointer IDs
		// cannot acquire pointer capture in a browser.
		await thumb.evaluate((el) => {
			const read = () => el.getBoundingClientRect().x;
			window.__effortSamples = [read()];
			el.closest('[role="slider"]').addEventListener(
				'pointerdown',
				() => {
					const sample = () => {
						window.__effortSamples.push(read());
						if (window.__effortSamples.length < 25)
							requestAnimationFrame(sample);
					};
					requestAnimationFrame(sample);
				},
				{ once: true }
			);
		});
		await slider.click({
			position: { x: 12, y: (await slider.boundingBox()).height / 2 },
		});
		await page.waitForFunction(() => window.__effortSamples.length === 25);
		const samples = await page.evaluate(() => window.__effortSamples);
		assert.ok(samples[0] - samples.at(-1) > 150);
		assert.ok(
			samples.some((x) => x < samples[0] - 5 && x > samples.at(-1) + 5)
		);
		assert.equal(await slider.getAttribute('aria-valuenow'), '0');
		await capture('effort-low');
		await slider.press('ArrowRight');
		await page.waitForTimeout(320);
		assert.equal((await menu.boundingBox()).width, 288);
		assert.equal(await slider.locator('[data-stop=true]').count(), 4);
		await page.waitForTimeout(300);
		await capture('effort-medium');
		// Move in both directions without releasing. Only the trailing side grows.
		const bounds = await slider.boundingBox();
		const at = async (ratio) =>
			page.mouse.move(
				bounds.x + bounds.width * ratio,
				bounds.y + bounds.height / 2
			);
		await at(0.36);
		await page.mouse.down();
		for (const [ratio, right] of [
			[0.84, false],
			[0.24, true],
			[0.7, false],
		]) {
			await at(ratio);
			await page.waitForFunction(
				(right) => {
					const tails = document.querySelectorAll('[data-effort-wave] > span');
					return (
						tails[Number(right)].dataset.moving === 'true' &&
						parseFloat(tails[Number(right)].style.width) > 0 &&
						parseFloat(tails[Number(!right)].style.width) === 0
					);
				},
				right,
				{ timeout: 1800 }
			);
		}
		await page.mouse.up();
		assert.equal(await slider.getAttribute('aria-valuenow'), '2');
		await page.waitForTimeout(650);
		await capture('effort-high');
		const background = () =>
			slider.evaluate((el) => {
				const style = getComputedStyle(el);
				return [
					style.backgroundColor,
					style.backgroundImage,
					style.boxShadow,
					style.borderWidth,
				];
			});
		const normal = await background();
		assert.deepEqual(normal, ['rgba(0, 0, 0, 0)', 'none', 'none', '0px']);
		const trailColor = () =>
			wave
				.locator('span')
				.first()
				.evaluate((el) => getComputedStyle(el).color);
		const beforeFast = await trailColor();
		await fast.click();
		const meteor = slider.locator('[data-speed-sweep] > span').first();
		await meteor.waitFor({ state: 'attached' });
		const xBefore = (await meteor.boundingBox()).x;
		await page.waitForTimeout(170);
		const xAfter = (await meteor.boundingBox()).x;
		assert.ok(xBefore - xAfter > 30, 'meteor heads travel right to left');
		await page.screenshot({
			path: path.join(output, 'effort-sweep.png'),
			clip: await menu.boundingBox(),
		});
		await meteor.waitFor({ state: 'detached', timeout: 1800 });
		assert.deepEqual(await background(), normal);
		assert.notEqual(await trailColor(), beforeFast);
		assert.equal(await slider.getAttribute('aria-valuenow'), '2');
		await capture('effort-high-fast');
		await slider.press('End');
		await page.waitForTimeout(650);
		assert.equal(await slider.getAttribute('aria-valuenow'), initialTier);
		await capture('effort-fast');
		await page.emulateMedia({ reducedMotion: 'reduce' });
		await slider.press('Home');
		const still = await wave.textContent();
		assert.equal(await thumb.evaluate((el) => el.style.left), '0%');
		await page.waitForTimeout(350);
		assert.equal(await wave.textContent(), still);
		// Compare the painted scale with and without the glyphs. A wider
		// clipping box alone must not count as a longer trail.
		const spans = [];
		for (let tier = 0; tier < 4; tier++) {
			if (tier) await slider.press('ArrowRight');
			const shown = await slider.screenshot();
			const bare = await slider.screenshot({
				style: '[data-effort-wave] { visibility:hidden !important }',
			});
			spans.push(
				await page.evaluate(
					async ([a, b]) => {
						const pixels = async (src) => {
							const img = new Image();
							img.src = 'data:image/png;base64,' + src;
							await img.decode();
							const canvas = document.createElement('canvas');
							canvas.width = img.width;
							canvas.height = img.height;
							const ctx = canvas.getContext('2d');
							ctx.drawImage(img, 0, 0);
							return ctx.getImageData(0, 0, img.width, img.height);
						};
						const { data, width } = await pixels(a);
						const other = (await pixels(b)).data;
						let left = width,
							right = -1;
						for (let i = 0; i < data.length; i += 4) {
							if (
								Math.max(
									...[0, 1, 2].map((c) => Math.abs(data[i + c] - other[i + c]))
								) < 36
							)
								continue;
							const x = (i / 4) % width;
							left = Math.min(left, x);
							right = Math.max(right, x);
						}
						return Math.max(0, right - left + 1);
					},
					[shown.toString('base64'), bare.toString('base64')]
				)
			);
		}
		console.log('Visible trail widths (px):', spans);
		for (let i = 1; i < spans.length; i++)
			assert.ok(
				spans[i] - spans[i - 1] >= 28,
				'each level visibly extends the trail'
			);
		await page.evaluate(() => document.documentElement.classList.add('dark'));
		await slider.press('End');
		await capture('effort-dark');
		await slider.press('ArrowLeft');
		await capture('effort-dark-high-fast');
		await fast.click();
		assert.equal(await slider.locator('[data-speed-sweep]').count(), 0);
		await capture('effort-dark-high');
		await page.keyboard.press('Escape');
		await menu.waitFor({ state: 'hidden' });
		const trigger = page.getByRole('button', { name: /^当前模型:/ });
		await trigger.screenshot({
			path: path.join(output, 'trigger-high-dark.png'),
		});
		await page.evaluate(() =>
			document.documentElement.classList.remove('dark')
		);
		await trigger.click();
		await page.getByRole('menuitem', { name: /^思考/ }).click();
		await slider.press('End');
		await page.keyboard.press('Escape');
		await menu.waitFor({ state: 'hidden' });
		await trigger.screenshot({ path: path.join(output, 'trigger-xhigh.png') });
		await page.close();

		const ultraPage = await browser.newPage({
			viewport: { width: 960, height: 500 },
			reducedMotion: 'no-preference',
		});
		await navigate(
			ultraPage,
			`${server.resolvedUrls.local[0]}fast-mode?ultra&room`
		);
		await ultraPage.getByRole('button', { name: /^当前模型:/ }).click();
		await ultraPage.getByRole('menuitem', { name: /^思考/ }).click();
		const parentMenu = ultraPage.getByRole('menu', { name: /^当前模型:/ });
		await parentMenu.evaluate(async (node) => {
			await new Promise(requestAnimationFrame);
			await Promise.all(
				node
					.getAnimations({ subtree: true })
					.filter((a) => a.effect.getTiming().iterations !== Infinity)
					.map((a) => a.finished.catch(() => {}))
			);
			await new Promise(requestAnimationFrame);
		});
		await ultraPage
			.getByRole('menuitem', { name: '加速模式，当前默认' })
			.click();
		const speedMenu = ultraPage.getByRole('menu', { name: /^加速模式/ });
		await speedMenu.waitFor({ state: 'visible' });
		// Wait for Radix placement to enable the entry animation before measuring.
		await speedMenu.click({ trial: true });
		await speedMenu.evaluate(async (node) => {
			await Promise.all(node.getAnimations().map((a) => a.finished));
		});
		const parentBox = await parentMenu.boundingBox();
		const speedBox = await speedMenu.boundingBox();
		assert.ok(
			speedBox.x >= parentBox.x + parentBox.width - 1,
			`wide window places secondary popup beside thinking card: parent=${JSON.stringify(parentBox)} speed=${JSON.stringify(speedBox)}`
		);
		assert.ok(
			Math.abs(speedBox.y - parentBox.y) <= 1,
			`side-by-side secondary popup aligns top edge with thinking card: parent=${parentBox.y} speed=${speedBox.y}`
		);
		const ink = ultraPage.locator('[data-effort-wave] > span').last();
		const colors = [];
		for (const name of ['Fast', 'Ultra Fast', 'Fast']) {
			await speedMenu.getByRole('menuitemradio', { name, exact: true }).click();
			await ultraPage.waitForTimeout(320);
			colors.push(await ink.evaluate((node) => getComputedStyle(node).color));
			assert.equal(
				await ultraPage.getByRole('slider').getAttribute('aria-valuenow'),
				initialTier
			);
		}
		assert.notEqual(colors[0], colors[1]);
		assert.equal(colors[0], colors[2]);
		console.log(
			'ASCII wave, tier glide, reduced motion and speed palettes passed.'
		);
		await ultraPage.close();
	} else if (mode === 'settings') {
		for (const theme of ['light', 'dark']) {
			for (const width of [720, 360]) {
				const page = await browser.newPage({
					viewport: { width, height: 860 },
					reducedMotion: 'reduce',
				});
				const errors = [];
				page.on('pageerror', (error) => {
					errors.push(error.message);
					console.error(error.message);
				});
				await navigate(
					page,
					`${server.resolvedUrls.local[0]}fast-settings?theme=${theme}${width === 360 ? '&font=1' : ''}`,
					() => {
						errors.length = 0;
					}
				);
				await page.getByRole('button', { name: /GPT 6.1 Sol/ }).click();
				const dialog = page.getByRole('dialog');
				const assertScrollEdges = async () => {
					const bounds = await dialog.evaluate((node) => {
						const frame = node.querySelector(':scope > [data-scroll-shadow]');
						const viewport = frame.firstElementChild;
						return {
							inset: node.clientWidth - frame.offsetWidth,
							gutter: frame.clientWidth - viewport.offsetWidth,
							overflow: viewport.scrollWidth - viewport.clientWidth,
						};
					});
					assert.deepEqual(bounds, { inset: 0, gutter: 0, overflow: 0 });
				};
				await assertScrollEdges();
				const fast = dialog.locator('section[aria-label="Fast 模式配置"]');
				await fast.screenshot({
					path: path.join(output, `settings-${theme}-${width}.png`),
				});
				const geometry = await fast.evaluate((node) => ({
					height: node.getBoundingClientRect().height,
					scrollWidth: node.scrollWidth,
					width: node.clientWidth,
					font: getComputedStyle(
						node.querySelector('button[aria-label="Fast 模式"]')
					).fontSize,
				}));
				assert.ok(
					geometry.height < 200,
					`Fast should be a compact form, not a nested settings card: ${JSON.stringify(geometry)}`
				);
				assert.ok(
					geometry.scrollWidth <= geometry.width + 1,
					'Fast form has no horizontal overflow'
				);
				assert.equal(
					geometry.font,
					'12px',
					"selector uses the form's 12px UI typography"
				);
				assert.equal(
					await dialog
						.getByRole('textbox', { name: 'Fast 参数 JSON', exact: true })
						.isVisible(),
					false,
					'optional protocol fields start collapsed'
				);
				const select = dialog.getByRole('button', {
					name: 'Fast 模式',
					exact: true,
				});
				const otherSelect = dialog.getByRole('button', {
					name: '推理/思考支持',
					exact: true,
				});
				const fastBox = await select.boundingBox();
				const otherBox = await otherSelect.boundingBox();
				assert.equal(
					fastBox.width,
					otherBox.width,
					"Fast dropdown matches the other column's width"
				);
				assert.equal(
					fastBox.x,
					otherBox.x,
					'Fast dropdown aligns with the same right column'
				);
				assert.equal(
					await dialog.getByRole('switch').count(),
					0,
					'settings use a single dropdown, not a switch'
				);
				const disclosureStyle = (node) => {
					const css = getComputedStyle(node);
					return {
						font: css.fontSize,
						weight: css.fontWeight,
						spacing: css.letterSpacing,
						line: css.lineHeight,
					};
				};
				const ultra = dialog.locator(
					'section[aria-label="Ultra Fast 模式配置"]'
				);
				const disclosure = ultra.getByRole('button', {
					name: '高级参数',
					exact: true,
				});
				assert.equal(await disclosure.count(), 1);
				const modelDisclosure = await fast
					.getByRole('button', { name: '高级参数' })
					.evaluate(disclosureStyle);
				await page.screenshot({
					path: path.join(output, `settings-${theme}-${width}-form.png`),
				});
				await select.click();
				await page
					.getByRole('menuitemradio', { name: 'model', exact: true })
					.click();
				// Radix keeps the exiting menu above the dialog until it unmounts.
				await page.locator('[role="menu"]').waitFor({ state: 'detached' });
				await dialog
					.getByRole('textbox', { name: 'Fast 模型 ID', exact: true })
					.fill('vendor-highspeed');
				await fast
					.getByRole('button', { name: '高级参数', exact: true })
					.click();
				assert.equal(await disclosure.getAttribute('aria-expanded'), 'false');
				assert.ok(
					await dialog
						.getByRole('textbox', { name: 'Fast 参数 JSON', exact: true })
						.isVisible()
				);
				await dialog
					.getByRole('textbox', { name: 'Fast 参数 JSON', exact: true })
					.fill('{"latency":"low"}');
				await page.screenshot({
					path: path.join(output, `settings-${theme}-${width}-advanced.png`),
				});
				await disclosure.click();
				await ultra
					.getByRole('textbox', { name: 'Ultra Fast 参数 JSON' })
					.waitFor();
				for (const form of [fast, ultra]) {
					assert.ok(
						await form.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
						`${await form.getAttribute('aria-label')} has no horizontal overflow`
					);
				}
				await assertScrollEdges();
				await ultra.screenshot({
					path: path.join(output, `settings-${theme}-${width}-ultra.png`),
					animations: 'disabled',
				});
				await page.keyboard.press('Escape');
				await dialog.waitFor({ state: 'hidden' });
				await page
					.getByRole('button', { name: '编辑提供商', exact: true })
					.click();
				await assertScrollEdges();
				const providerDisclosure = await page
					.getByRole('button', { name: '兼容性与请求头' })
					.evaluate(disclosureStyle);
				assert.deepEqual(
					modelDisclosure,
					providerDisclosure,
					'advanced fields reuse the provider editor typography'
				);
				assert.deepEqual(errors, []);
				await page.close();
			}
		}
		console.log(
			`Fast settings layout passed: compact 12px form, collapsed advanced fields, light/dark, 360/720px, model selection. Screenshots: ${output}`
		);
	} else {
		for (const theme of ['light', 'dark']) {
			for (const width of [720, 360]) {
				const page = await browser.newPage({
					viewport: { width, height: 500 },
					reducedMotion: 'reduce',
				});
				const errors = [];
				page.on('pageerror', (error) => {
					errors.push(error.message);
					console.error(error.message);
				});
				page.on('console', (message) => {
					if (message.type() === 'error') console.error(message.text());
				});
				await navigate(
					page,
					`${server.resolvedUrls.local[0]}fast-mode?theme=${theme}${width === 360 ? '&long=1&font=1' : ''}`,
					() => {
						errors.length = 0;
					}
				);
				const trigger = page.getByRole('button', { name: /^当前模型:/ });
				const menu = page.getByRole('menu');
				const settled = async () => {
					await menu.waitFor({ state: 'visible' });
					await menu.evaluate(async (node) => {
						await new Promise(requestAnimationFrame);
						await Promise.all(
							node.getAnimations().map((animation) => animation.finished)
						);
					});
				};
				assert.equal(
					await page.getByRole('button', { name: /^思考强度/ }).count(),
					0
				);
				await page.screenshot({
					path: path.join(output, `${theme}-${width}-manual.png`),
				});
				await trigger.click({ timeout: 5000 });
				await settled();
				const choices = menu.getByRole('menuitem');
				assert.equal(await choices.count(), 2);
				assert.match(await choices.first().innerText(), /^模型/);
				assert.match(await choices.last().innerText(), /^思考/);
				const automatic = menu.getByRole('switch', { name: '编排器' });
				assert.equal(await automatic.getAttribute('aria-checked'), 'false');
				assert.ok(
					await automatic.locator('svg[aria-hidden="true"]').isVisible()
				);
				const rootWidth = (await menu.boundingBox()).width;
				await automatic.hover();
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-picker.png`),
				});
				await automatic.press('Enter');
				await page.getByRole('button', { name: '当前模型: 编排器' }).waitFor();
				assert.equal(await trigger.innerText(), '编排器');
				await settled();
				assert.equal(await automatic.getAttribute('aria-checked'), 'true');
				assert.equal(await choices.count(), 0);
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-automatic.png`),
				});
				await automatic.press('Enter');
				await settled();
				assert.equal(await automatic.getAttribute('aria-checked'), 'false');
				await automatic.press('ArrowDown');
				const selectedModel = menu.getByRole('menuitem', { name: /^模型 / });
				assert.equal(await choices.count(), 2);
				assert.match(await choices.last().innerText(), /^思考/);
				// Radix schedules roving focus after keydown.
				await selectedModel
					.and(page.locator(':focus'))
					.waitFor({ timeout: 5000 });
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-summary-off.png`),
				});
				await page.keyboard.press('Enter');
				await settled();
				const list = await menu.boundingBox();
				assert.ok(
					await menu
						.getByRole('group')
						.evaluate(
							(node) =>
								node.scrollHeight <= node.clientHeight + 1 &&
								node.clientHeight < 140
						)
				);
				assert.ok(
					rootWidth < list.width &&
						list.width <= 320 &&
						list.x >= 0 &&
						list.x + list.width <= width + 1,
					`Picker width ${rootWidth}, model list ${list.width}`
				);
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-models.png`),
				});
				const modelHeader = await menu
					.getByRole('button', { name: '返回', exact: true })
					.locator('..')
					.boundingBox();
				await menu.getByRole('menuitem', { name: /model-a/ }).click();
				await page
					.getByRole('button', { name: /当前模型: .*test\/model-a/ })
					.waitFor();
				await settled();
				assert.equal(
					await page.getByRole('switch', { name: 'Fast 模式' }).count(),
					0
				);
				try {
					await page
						.getByRole('menuitem', { name: /^思考/ })
						.click({ timeout: 5000 });
				} catch (error) {
					await page.screenshot({
						path: path.join(output, `${theme}-${width}-failure.png`),
					});
					console.error({
						theme,
						width,
						errors,
						body: await page.locator('body').innerText(),
					});
					throw error;
				}
				await settled();
				const thinkingHeader = page
					.getByRole('button', { name: '返回', exact: true })
					.locator('..');
				const headerBox = await thinkingHeader.boundingBox();
				assert.equal(
					headerBox.height,
					modelHeader.height,
					'Model and thinking title rows have identical height'
				);
				const thinkingWidth = (await menu.boundingBox()).width;
				assert.ok(
					rootWidth < thinkingWidth && thinkingWidth < list.width,
					'The effort slider expands beyond the summary and stays narrower than the model list'
				);
				assert.equal(
					thinkingWidth - headerBox.width,
					list.width - modelHeader.width,
					'Nested title has no additional horizontal inset'
				);
				const fast = page.getByRole('switch', { name: 'Fast 模式' });
				assert.equal(
					await fast.getAttribute('title'),
					null,
					'no native title tooltip'
				);
				assert.ok(
					await fast.locator('svg[aria-hidden="true"]').isVisible(),
					'Fast has a visible lightning icon'
				);
				assert.equal(
					await fast.locator('button').count(),
					0,
					'Fast is an icon toggle, not a nested switch'
				);
				await fast.hover();
				const slider = page.getByRole('slider', { name: '思考等级' });
				const tier = await slider.getAttribute('aria-valuenow');
				const offColor = await fast
					.locator('svg')
					.evaluate((node) => getComputedStyle(node).color);
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-off.png`),
				});
				await page.getByRole('tooltip').waitFor({ state: 'visible' });
				assert.equal(
					await page.getByRole('tooltip').innerText(),
					'更快速的吐字模式，可能会产生额外费用'
				);
				await fast.click();
				assert.equal(await fast.getAttribute('aria-checked'), 'true');
				assert.equal(
					await slider.getAttribute('aria-valuenow'),
					tier,
					'Fast must not change thinking'
				);
				const onColor = await fast
					.locator('svg')
					.evaluate((node) => getComputedStyle(node).color);
				assert.notEqual(
					onColor,
					offColor,
					'the lightning turns purple when Fast is enabled'
				);
				await fast.focus();
				const box = await menu.boundingBox();
				const toggleBox = await fast.boundingBox();
				assert.ok(
					box.x >= 0 && box.x + box.width <= width + 1,
					'menu fits the viewport'
				);
				assert.ok(
					toggleBox.x >= box.x &&
						toggleBox.x + toggleBox.width <= box.x + box.width,
					'Fast is not clipped'
				);
				assert.ok(
					toggleBox.y < box.y + 55,
					'Fast stays in the top-right header'
				);
				const colors = await fast.evaluate(async (node) => {
					await Promise.all(
						node.getAnimations().map((animation) => animation.finished)
					);
					const ctx = document
						.createElement('canvas')
						.getContext('2d', { willReadFrequently: true });
					const paint = (color) => {
						ctx.fillStyle = color;
						ctx.fillRect(0, 0, 1, 1);
						return [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3);
					};
					// Let Chrome composite translucent CSS colors in their declared color spaces.
					const layers = [];
					for (let el = node; el; el = el.parentElement)
						layers.unshift(getComputedStyle(el).backgroundColor);
					paint('white');
					const background = layers.map(paint).at(-1);
					return {
						background,
						text: paint(getComputedStyle(node).color),
						icon: paint(getComputedStyle(node.querySelector('svg')).color),
					};
				});
				for (const ink of [colors.text, colors.icon]) {
					const values = [luminance(ink), luminance(colors.background)].sort(
						(a, b) => b - a
					);
					assert.ok(
						(values[0] + 0.05) / (values[1] + 0.05) >= 4.5,
						`Fast contrast must reach 4.5:1: ${JSON.stringify({ theme, width, colors })}`
					);
				}
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}.png`),
				});
				await page.getByRole('button', { name: '返回', exact: true }).click();
				assert.equal(
					await page.getByRole('img', { name: 'Fast 已开启' }).count(),
					2,
					'both the composer tier and thinking summary show a lightning indicator'
				);
				assert.equal(
					await page.getByRole('switch', { name: 'Fast 模式' }).count(),
					0,
					'model selection only shows Fast status'
				);
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-summary.png`),
				});
				await page.getByRole('menuitem', { name: /^思考/ }).click();
				await fast.focus();
				await page.keyboard.press('Enter');
				assert.equal(
					await fast.getAttribute('aria-checked'),
					'false',
					'keyboard toggles Fast'
				);
				assert.ok(await menu.isVisible(), 'toggling keeps the menu open');
				await page.keyboard.press('Escape');
				await menu.waitFor({ state: 'hidden' });
				await trigger.click();
				await page.getByRole('textbox', { name: '其他输入' }).click();
				await menu.waitFor({ state: 'hidden' });
				assert.equal(
					await page
						.getByRole('textbox')
						.evaluate((node) => node === document.activeElement),
					true
				);
				assert.deepEqual(errors, []);
				await page.close();
			}
		}
		for (const theme of ['light', 'dark']) {
			const onlyUltra = theme === 'dark';
			const viewportWidth = onlyUltra ? 360 : 720;
			const page = await browser.newPage({
				viewport: { width: viewportWidth, height: 500 },
				reducedMotion: onlyUltra ? 'reduce' : 'no-preference',
			});
			const query = onlyUltra ? 'ultra-only&long&font&noReasoning' : 'ultra';
			await navigate(
				page,
				`${server.resolvedUrls.local[0]}fast-mode?theme=${theme}&pending&${query}`
			);
			const trigger = page.getByRole('button', { name: /^当前模型:/ });
			const parentMenu = page.getByRole('menu', { name: /^当前模型:/ });
			const speedMenu = page.getByRole('menu', { name: /^加速模式/ });
			await trigger.click();
			await page.getByRole('menuitem', { name: /^思考/ }).click();
			await parentMenu.evaluate(async (node) => {
				await new Promise(requestAnimationFrame);
				await Promise.all(node.getAnimations().map((a) => a.finished));
			});
			await page
				.getByRole('menuitem', { name: '加速模式，当前默认' })
				.press('Enter');
			await speedMenu.waitFor({ state: 'visible' });
			assert.ok(
				await parentMenu.isVisible(),
				'opening speed keeps the thinking popup open'
			);
			if (!onlyUltra) {
				assert.ok(
					await page.getByRole('slider', { name: '思考等级' }).isVisible(),
					'thinking slider stays visible while selecting speed'
				);
			}
			const parentBox = await parentMenu.boundingBox();
			const speedBox = await speedMenu.boundingBox();
			assert.ok(
				speedBox.x >= 0 && speedBox.x + speedBox.width <= viewportWidth + 1,
				'secondary speed popup fits inside viewport'
			);
			assert.ok(
				speedBox.y + speedBox.height <= parentBox.y + 1 ||
					speedBox.x >= parentBox.x + parentBox.width - 1,
				`secondary speed popup never overlaps thinking popup: parent=${JSON.stringify(parentBox)} speed=${JSON.stringify(speedBox)}`
			);
			const radio = (name) =>
				speedMenu.getByRole('menuitemradio', { name, exact: true });
			await radio('默认').waitFor();
			assert.equal(await radio('Fast').count(), onlyUltra ? 0 : 1);
			const focused = (label) =>
				page
					.locator(`[role="menuitemradio"][aria-label="${label}"]:focus`)
					.waitFor();
			await focused('默认');
			if (!onlyUltra) {
				await page.keyboard.press('ArrowDown');
				await focused('Fast');
			}
			await page.keyboard.press('ArrowDown');
			await focused('Ultra Fast');
			await page.keyboard.press('Enter');
			await speedMenu.locator('[aria-busy="true"]').waitFor();
			assert.ok(
				await speedMenu
					.getByRole('menuitemradio')
					.evaluateAll((items) =>
						items.every(
							(item) =>
								getComputedStyle(item).opacity === '1' &&
								item.getAttribute('aria-disabled') === 'true'
						)
					),
				'waiting for the session leaves all options at full opacity'
			);
			assert.equal(await radio('默认').getAttribute('aria-checked'), 'true');
			const acknowledge = async (start, end) => {
				await speedMenu.locator('[aria-busy="true"]').waitFor();
				const widths = await trigger.evaluate(async (node, target) => {
					const indicator = node.querySelector('[role="img"]');
					const samples = [indicator.getBoundingClientRect().width];
					window.dispatchEvent(new Event('acknowledge'));
					for (let i = 0; i < 40; i++) {
						await new Promise(requestAnimationFrame);
						samples.push(indicator.getBoundingClientRect().width);
						if (samples.at(-1) === target) break;
					}
					return samples;
				}, end);
				assert.equal(widths[0], start);
				assert.equal(widths.at(-1), end);
				assert.equal(
					widths.some((w) => w !== start && w !== end),
					!onlyUltra
				);
			};
			await page.keyboard.press('Enter');
			await acknowledge(0, 20);
			assert.equal(
				await radio('Ultra Fast').getAttribute('aria-checked'),
				'true'
			);
			await page.mouse.move(0, 0);
			await page.screenshot({
				path: path.join(output, `ultra-${theme}.png`),
				animations: 'disabled',
			});
			assert.ok(
				await speedMenu.evaluate(
					(el) => el.scrollWidth <= el.clientWidth + 1 && el.clientWidth <= 180
				)
			);
			assert.doesNotMatch(await speedMenu.innerText(), /额外费用/);
			await radio('默认').click();
			await acknowledge(20, 0);
			await radio('Ultra Fast').click();
			await acknowledge(0, 20);
			await page.keyboard.press('Escape');
			await speedMenu.waitFor({ state: 'hidden' });
			assert.ok(
				await parentMenu.isVisible(),
				'Escape closes only the secondary speed popup first'
			);
			await parentMenu
				.getByRole('menuitem', { name: '加速模式，当前Ultra Fast' })
				.waitFor();
			await parentMenu.screenshot({
				path: path.join(output, `ultra-active-${theme}.png`),
				animations: 'disabled',
			});
			await page.keyboard.press('Escape');
			await parentMenu.waitFor({ state: 'hidden' });
			assert.match(
				await trigger.getAttribute('aria-label'),
				/Ultra Fast 已开启/
			);
			assert.equal(
				await trigger.getByRole('img', { name: 'Ultra Fast 已开启' }).count(),
				1
			);
			await page.close();
		}
		const page = await browser.newPage();
		await navigate(
			page,
			`${server.resolvedUrls.local[0]}fast-mode?noReasoning=1`
		);
		await page.getByRole('button', { name: /^当前模型:/ }).click();
		assert.equal(
			await page.getByRole('switch', { name: 'Fast 模式' }).count(),
			0
		);
		await page.getByRole('menuitem', { name: /^思考/ }).click();
		await page.getByRole('switch', { name: 'Fast 模式' }).click();
		assert.equal(
			await page.getByRole('switch').getAttribute('aria-checked'),
			'true'
		);
		console.log(
			`Fast and Ultra Fast menu browser checks passed: light/dark, 360/720px, long names, user font, keyboard, outside focus, no-reasoning model. Screenshots: ${output}`
		);
	}
	assert.deepEqual(runtimeErrors, [], 'Fast mode browser runtime errors');
} finally {
	await browser?.close();
	await server.close();
}
