// FAST_MODE_EXECUTABLE=/usr/bin/google-chrome node scripts/fast-mode/check.mjs
// Real browser/CSS, isolated ModelPicker fixture (no native IPC or paid API calls).
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { createServer } from 'vite';
import { chromium } from 'playwright';

const root = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	'../..'
);
process.chdir(root);
const output = process.env.FAST_MODE_ARTIFACTS || '/tmp/husk-fast-mode';
await fs.mkdir(output, { recursive: true });
const server = await createServer({
	configFile: false,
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
	browser = await chromium.launch({
		executablePath: process.env.FAST_MODE_EXECUTABLE,
		headless: true,
		args: [
			'--no-sandbox',
			'--no-proxy-server',
			'--disable-background-networking',
		],
	});
	if (process.argv.includes('--motion')) {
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
				await Promise.all(node.getAnimations().map((a) => a.finished));
				return node.offsetWidth;
			});
		const rootWidth = await menuWidth();
		await menu.evaluate((node) =>
			node.addEventListener('transitionend', (e) => {
				if (e.target === node && e.propertyName === 'width')
					node.dataset.resized = 'true';
			})
		);
		await page.getByRole('menuitem', { name: '模型' }).click();
		const manualWidth = await menuWidth();
		assert.ok(manualWidth > rootWidth);
		assert.equal(await menu.getAttribute('data-resized'), 'true');
		await page.getByRole('menuitem', { name: /^模型 / }).press('Enter');
		const list = menu.getByRole('group');
		assert.equal(await menuWidth(), manualWidth);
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
		const fill = page.locator('[data-fast-fill]');
		const offset = () =>
			fill.evaluate(
				(node) => new DOMMatrix(getComputedStyle(node).transform).m41
			);
		const originalGradient = await fill
			.locator('..')
			.evaluate((node) => getComputedStyle(node).backgroundImage);
		const tier = await page.getByRole('slider').getAttribute('aria-valuenow');
		await fast.click();
		const start = await offset();
		await page.waitForTimeout(180);
		const middle = await offset();
		assert.ok(
			start > middle && middle > 0,
			`purple front advances right to left: ${start} -> ${middle}`
		);
		assert.ok(
			await page.locator('[data-fast-front]').isVisible(),
			'front sparkles follow the transition edge'
		);
		assert.equal(
			await page.locator('[data-fast-points]').count(),
			0,
			'background points wait for the actual reveal end'
		);
		assert.equal(
			await page.locator('[data-fast-ambient]').count(),
			0,
			'meteors cannot start during the reveal'
		);
		assert.equal(
			await fill
				.locator('..')
				.evaluate((node) => getComputedStyle(node).backgroundImage),
			originalGradient,
			'the original blue gradient is unchanged'
		);
		await page
			.getByRole('menu')
			.screenshot({ path: path.join(output, 'transition-mid.png') });
		await page.waitForFunction(() => {
			const node = document.querySelector('[data-fast-fill]');
			return (
				node &&
				new DOMMatrix(getComputedStyle(node).transform).m41 < 0.5 &&
				!document.querySelector('[data-fast-front]') &&
				document.querySelector('[data-fast-points]')
			);
		});
		assert.equal(
			await page.getByRole('slider').getAttribute('aria-valuenow'),
			tier
		);
		const slider = page.getByRole('slider');
		const thumb = page.locator('[data-effort-thumb]');
		const sliderBox = await slider.boundingBox();
		const thumbX = () =>
			thumb.evaluate((node) => Number.parseFloat(getComputedStyle(node).left));
		const beforeClickX = await thumbX();
		const samples = await page.evaluate(
			async ({ x, y }) => {
				const el = document.querySelector('[role="slider"]');
				const thumbEl = document.querySelector('[data-effort-thumb]');
				const read = () => Number.parseFloat(getComputedStyle(thumbEl).left);
				const trace = [read()];
				el.dispatchEvent(
					new PointerEvent('pointerdown', {
						bubbles: true,
						button: 0,
						clientX: x,
						clientY: y,
						pointerId: 1,
					})
				);
				el.dispatchEvent(
					new PointerEvent('pointerup', {
						bubbles: true,
						button: 0,
						clientX: x,
						clientY: y,
						pointerId: 1,
					})
				);
				for (let i = 0; i < 25; i++) {
					await new Promise(requestAnimationFrame);
					trace.push(read());
				}
				return trace;
			},
			{ x: sliderBox.x + 16, y: sliderBox.y + sliderBox.height / 2 }
		);
		const afterClickX = samples.at(-1);
		assert.ok(
			afterClickX < beforeClickX - 100,
			`clicking Low moves thumb across the rail: ${beforeClickX} -> ${afterClickX}`
		);
		assert.ok(
			samples.some((x) => x < beforeClickX - 5 && x > afterClickX + 5),
			`direct click glides across intermediate frames instead of teleporting: ${JSON.stringify(samples.slice(0, 10))}`
		);
		const point = page.locator('[data-fast-points] > span').first();
		const pointBefore = await point.boundingBox();
		await slider.press('End');
		await page.waitForTimeout(250);
		const pointAfter = await point.boundingBox();
		assert.equal(
			pointAfter.width,
			pointBefore.width,
			'points keep a constant pixel size'
		);
		assert.equal(
			pointAfter.x,
			pointBefore.x,
			'points stay fixed to the track, not the changing fill width'
		);
		assert.equal(
			await point.evaluate((node) => getComputedStyle(node).transform),
			'none',
			'background points do not scale'
		);
		await page
			.locator('[data-fast-ambient]')
			.first()
			.waitFor({ state: 'attached' });
		await page
			.getByRole('menu')
			.screenshot({ path: path.join(output, 'transition-complete.png') });
		await fast.click();
		await page.emulateMedia({ reducedMotion: 'reduce' });
		await fast.click();
		assert.equal(
			await page.locator('[data-fast-front]').count(),
			0,
			'reduced motion skips front particles'
		);
		assert.equal(
			await page.locator('[data-fast-points]').count(),
			0,
			'reduced motion skips background effects'
		);
		assert.equal(
			await page.locator('[data-fast-ambient]').count(),
			0,
			'reduced motion skips meteors'
		);
		assert.equal(
			await fill.evaluate((node) => getComputedStyle(node).transitionDuration),
			'0s'
		);
		assert.ok(
			(await offset()) < 0.5,
			'reduced motion changes the palette immediately'
		);
		console.log(
			`Fast motion passed: right-to-left purple overlay, unchanged blue gradient, temporary sparkles, unchanged tier, reduced-motion fallback. Screenshots: ${output}`
		);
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
		await ultraPage
			.getByRole('menuitem', { name: '模型', exact: true })
			.click();
		await ultraPage.getByRole('menuitem', { name: /^思考/ }).click();
		const parentMenu = ultraPage.getByRole('menu', { name: /^当前模型:/ });
		await parentMenu.evaluate(async (node) => {
			await new Promise(requestAnimationFrame);
			await Promise.all(node.getAnimations().map((a) => a.finished));
		});
		await ultraPage
			.getByRole('menuitem', { name: '加速模式，当前默认' })
			.click();
		const speedMenu = ultraPage.getByRole('menu', { name: /^加速模式/ });
		await speedMenu.waitFor({ state: 'visible' });
		await speedMenu.evaluate(async (node) => {
			await new Promise(requestAnimationFrame);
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
		const fastLayer = ultraPage.locator('[data-fast-fill]');
		const ultraLayer = ultraPage.locator('[data-ultra-fill]');
		const offsetOf = (locator) =>
			locator.evaluate(
				(node) => new DOMMatrix(getComputedStyle(node).transform).m41
			);
		const fastBg = await fastLayer.evaluate(
			(node) => getComputedStyle(node).backgroundImage
		);
		const ultraBg = await ultraLayer.evaluate(
			(node) => getComputedStyle(node).backgroundImage
		);
		assert.notEqual(
			ultraBg,
			fastBg,
			'Ultra Fast uses a deeper purple gradient distinct from Fast'
		);

		await speedMenu
			.getByRole('menuitemradio', { name: 'Fast', exact: true })
			.click();
		await ultraPage.waitForFunction(() => {
			const node = document.querySelector('[data-fast-fill]');
			return (
				node &&
				new DOMMatrix(getComputedStyle(node).transform).m41 < 0.5 &&
				!document.querySelector('[data-fast-front]') &&
				document.querySelector('[data-fast-points]')
			);
		});
		await ultraPage.screenshot({
			path: path.join(output, 'fast-right-complete.png'),
		});

		await speedMenu.getByRole('menuitemradio', { name: 'Ultra Fast' }).click();
		const ultraStart = await offsetOf(ultraLayer);
		await ultraPage.waitForTimeout(180);
		const ultraMid = await offsetOf(ultraLayer);
		assert.ok(
			ultraStart > ultraMid && ultraMid > 0,
			`Fast -> Ultra Fast sweeps deeper purple across the visible slider: ${ultraStart} -> ${ultraMid}`
		);
		assert.ok(
			await ultraPage
				.locator('[data-ultra-fill] [data-fast-front]')
				.isVisible(),
			'front sparkles ride the deeper Ultra Fast sweep'
		);
		await ultraPage.screenshot({
			path: path.join(output, 'fast-to-ultra-mid.png'),
		});
		await ultraPage.waitForFunction(() => {
			const node = document.querySelector('[data-ultra-fill]');
			return (
				node &&
				new DOMMatrix(getComputedStyle(node).transform).m41 < 0.5 &&
				!document.querySelector('[data-fast-front]') &&
				document.querySelector('[data-fast-points]')
			);
		});
		await ultraPage.screenshot({
			path: path.join(output, 'ultra-right-complete.png'),
		});

		await speedMenu
			.getByRole('menuitemradio', { name: 'Fast', exact: true })
			.click();
		await ultraPage.waitForTimeout(180);
		const retreatMid = await offsetOf(ultraLayer);
		assert.ok(
			retreatMid > 0,
			`Ultra Fast -> Fast sweeps the deeper layer smoothly back out: ${retreatMid}`
		);
		await ultraPage.close();
	} else if (process.argv.includes('--settings')) {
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
				const otherSelect = dialog
					.getByText('推理/思考支持', { exact: true })
					.locator('..')
					.getByRole('button');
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
				assert.ok(
					await ultra.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)
				);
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
				assert.equal(await choices.first().innerText(), '编排器');
				assert.equal(await choices.last().innerText(), '模型');
				const automatic = menu.getByRole('menuitem', { name: '编排器' });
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
				await menu.waitFor({ state: 'hidden' });
				await trigger.click();
				await settled();
				assert.equal(await automatic.getAttribute('aria-current'), 'true');
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-automatic.png`),
				});
				await menu.getByRole('menuitem', { name: '模型' }).press('Enter');
				await settled();
				const selectedModel = menu.getByRole('menuitem', { name: /^模型 / });
				assert.equal(await choices.count(), 2);
				assert.match(await choices.last().innerText(), /^思考/);
				assert.ok(
					await selectedModel.evaluate(
						(node) => node === document.activeElement
					)
				);
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-summary.png`),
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
					rootWidth < list.width && list.width <= 256,
					`Picker width ${rootWidth}, model list ${list.width}`
				);
				await menu.screenshot({
					path: path.join(output, `${theme}-${width}-models.png`),
				});
				await menu.getByRole('menuitem', { name: /model-a/ }).click();
				await page
					.getByRole('button', { name: /当前模型: .*test\/model-a/ })
					.waitFor();
				await menu.waitFor({ state: 'hidden' });
				await trigger.click();
				await settled();
				assert.equal(
					await page.getByRole('switch', { name: 'Fast 模式' }).count(),
					0
				);
				await choices.last().click();
				await settled();
				const modelHeader = await page
					.getByRole('button', { name: '返回', exact: true })
					.locator('..')
					.boundingBox();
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
				assert.ok(
					headerBox.width > modelHeader.width,
					'The effort slider has room to expand'
				);
				assert.equal(
					(await menu.boundingBox()).width - headerBox.width,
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
			await page.getByRole('menuitem', { name: '模型', exact: true }).click();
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
		await page.getByRole('menuitem', { name: '模型' }).click();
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
} finally {
	await browser?.close();
	await server.close();
}
