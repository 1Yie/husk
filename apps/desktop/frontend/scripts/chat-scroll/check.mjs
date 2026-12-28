// npm run test:scroll                 — Chromium
// npm run test:scroll -- --webkit     — WebKit (Tauri/macOS/Linux)
// First install the chosen browser: npx playwright install chromium webkit.
// Optional: CHAT_SCROLL_EXECUTABLE points at an existing Chromium executable.
// jsdom cannot detect native scroll anchoring or real mixed-row layout.
import assert from 'node:assert/strict';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { createServer } from 'vite';
import {
	checkOptions,
	launchBrowser,
} from '../terminal-reveal/browser-check.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');
const { mode, engine } = checkOptions(['code', 'table', 'code-mode']);
const codeMode = mode === 'code-mode';
const server = await createServer({
	configFile: false,
	root,
	cacheDir: 'node_modules/.vite-chat-scroll',
	logLevel: 'error',
	...(codeMode
		? {
				optimizeDeps: {
					entries: ['scripts/chat-scroll/code-mode-fixture.tsx'],
				},
			}
		: {}),
	plugins: [
		react(),
		{
			name: 'chat-scroll-fixture',
			configureServer(vite) {
				vite.middlewares.use(async (req, res, next) => {
					if (!req.url?.startsWith('/chat-scroll.html')) return next();
					res.setHeader('Content-Type', 'text/html');
					res.end(
						await vite.transformIndexHtml(
							req.url,
							`<html><head><meta name="viewport" content="width=device-width, initial-scale=1"></head><body><div id="root"></div><script type="module" src="/scripts/chat-scroll/${codeMode ? 'code-mode-fixture' : 'fixture'}.tsx"></script></body></html>`
						)
					);
				});
			},
		},
	],
	resolve: {
		alias: [
			{
				find: /^@tauri-apps\/api\/(core|event|window)$/,
				replacement: path.join(
					here,
					codeMode ? 'code-mode-tauri.ts' : 'tauri.ts'
				),
			},
			{ find: '@', replacement: path.join(root, 'src') },
		],
	},
	server: { host: '127.0.0.1', port: 0, hmr: false, watch: null },
});

let browser;
try {
	await server.listen();
	browser = await launchBrowser(engine, process.env.CHAT_SCROLL_EXECUTABLE);
	const page = await browser.newPage({
		viewport: { width: 1100, height: 720 },
	});
	const pageErrors = [];
	page.on('pageerror', (error) => {
		pageErrors.push(error.message);
		if (codeMode) console.error(error.stack);
	});
	const url = `${server.resolvedUrls.local[0]}chat-scroll.html`;
	if (codeMode) {
		const { checkCodeMode } = await import('./code-mode-check.mjs');
		await checkCodeMode(page, url, pageErrors);
	} else {
		if (mode !== 'code') await checkTable(page, url);
		if (mode !== 'table') await checkCode(page, url);
		assert.deepEqual(pageErrors, []);
		if (!mode) {
			await checkStreamFade(page, url);
			await checkDock(page, url);
			assert.deepEqual(pageErrors, []);
			await checkScroll(page, url, pageErrors);
		}
	}
} finally {
	await browser?.close();
	await server.close();
}

async function checkStreamFade(page, url) {
	await page.emulateMedia({ reducedMotion: 'no-preference' });
	await page.goto(url + '?stream');
	const first = page.locator('.husk-answer [data-sd-animate]').first();
	const result = await first.evaluate(async (word) => {
		const name = getComputedStyle(word).animationName;
		await Promise.all(
			word.getAnimations().map((animation) => animation.finished)
		);
		return { name, filter: getComputedStyle(word).filter };
	});
	assert.deepEqual(result, { name: 'sd-blurIn', filter: 'none' });
}

async function checkDock(page, url) {
	await page.goto(url + '?dock');
	const list = page.locator('[data-output-list]');
	await list.locator('button[aria-expanded=false]').first().waitFor();
	await list.evaluate((el) => {
		for (const button of el.querySelectorAll('button[aria-expanded=false]'))
			button.click();
	});
	// Every detail must have a real fallback before the browser can skip it.
	await page.waitForFunction(
		() => {
			const bodies = document.querySelectorAll(
				'[data-output-list] [style*="content-visibility"]'
			);
			return (
				bodies.length === 32 &&
				[...bodies].every((body) =>
					/^auto [1-9]/.test(body.style.containIntrinsicHeight)
				)
			);
		},
		undefined,
		{ timeout: 5000 }
	);
	await page.waitForTimeout(350);
	const height = await list.evaluate((el) => {
		el.scrollTop = el.scrollHeight / 2;
		return el.scrollHeight;
	});
	assert.ok(height > 10000);
	const row = list.locator('[data-history-rows] > div').nth(16);
	const y = () => row.evaluate((el) => el.getBoundingClientRect().top);
	const before = await y();
	for (let i = 0; i < 2; i++) {
		await page.getByRole('button', { name: 'Toggle' }).click();
		await page.waitForTimeout(400);
		assert.ok(
			Math.abs((await y()) - before) <= 1,
			'dock moved the reading position'
		);
		assert.equal(await list.evaluate((el) => el.scrollHeight), height);
	}
	await list.evaluate((el) => (el.scrollTop = el.scrollHeight));
	await list.getByText('step-31', { exact: true }).last().waitFor();
	console.log({
		engine,
		dock: 'expanded tool heights and reading position preserved',
	});
}

async function checkCode(page, url) {
	await page.goto(url + '?code');
	await page.getByRole('button', { name: /sample.ts/ }).click();
	await page.locator('[data-code-line-number]').first().waitFor();
	await page.mouse.move(0, 0);
	await page.evaluate(() => document.fonts.ready);
	// Streamdown generates numbers with ::before. Compare the painted gutter
	// across both rows, including the one much shorter than the scrollport.
	for (const view of [
		page.locator('[data-streamdown="code-block-body"]'),
		page.locator('.overflow-x-auto:has([data-code-line-number])'),
	]) {
		const token = view.locator('.token.keyword').first();
		await token.waitFor();
		const start = await token.boundingBox();
		const box = await view.boundingBox();
		// Avoid the tool output's 20px scroll shadow.
		const x =
			box.x +
			((await view.locator('[data-code-line-number]').count()) ? 20 : 0);
		const clip = { x, y: start.y, width: Math.floor(start.x - x), height: 38 };
		const gutter = async () => {
			// WebKit may paint sticky line numbers a frame after scrollLeft changes.
			await view.evaluate(
				() =>
					new Promise((resolve) =>
						requestAnimationFrame(() => requestAnimationFrame(resolve))
					)
			);
			return page.screenshot({ clip, animations: 'disabled', caret: 'hide' });
		};
		const initial = await gutter();
		await view.evaluate((el) => (el.scrollLeft = el.scrollWidth));
		assert.ok((await token.boundingBox()).x < start.x - box.width);
		assert.ok(
			initial.equals(await gutter()),
			'line numbers stay fixed at the rightmost scroll position'
		);
		await view.evaluate((el) => (el.scrollLeft = 0));
		assert.ok(
			await token.evaluate((el) => {
				const rect = el.getBoundingClientRect();
				return el.contains(
					document.elementFromPoint(rect.left + 1, rect.top + 5)
				);
			}),
			'the gutter must not cover the first character'
		);
	}
	console.log('Code scrolling passed', engine);
}

async function checkTable(page, url) {
	await page.emulateMedia({ reducedMotion: 'reduce' });
	await page.goto(url + '?table');
	const tables = page.locator('.answer-table table');
	await tables.nth(1).waitFor({ timeout: 10000 });
	const check = async (table, fraction, expected) => {
		const state = await table.evaluate(async (el, fraction) => {
			const view = el.parentElement;
			const frame = view.parentElement;
			view.scrollTop = (view.scrollHeight - view.clientHeight) * fraction;
			view.scrollLeft = (view.scrollWidth - view.clientWidth) * fraction;
			await new Promise((resolve) =>
				requestAnimationFrame(() => requestAnimationFrame(resolve))
			);
			const header = el.tHead;
			const delta =
				header.getBoundingClientRect().top - view.getBoundingClientRect().top;
			return {
				delta,
				shadowOffset:
					parseFloat(getComputedStyle(frame, '::before').top) -
					header.offsetHeight,
				shadows: [
					getComputedStyle(frame, '::before').opacity,
					getComputedStyle(frame, '::after').opacity,
					...Array.from(
						frame.querySelectorAll('[data-x-shadow]'),
						(node) => getComputedStyle(node).opacity
					),
				].join(''),
			};
		}, fraction);
		assert.ok(Math.abs(state.delta) <= 1, 'header remains at viewport top');
		assert.equal(state.shadowOffset, 0, 'top shadow starts below header');
		assert.equal(
			state.shadows,
			expected,
			'top, bottom, left and right shadows'
		);
	};
	await check(tables.nth(1), 0, '0000');
	await check(tables.first(), 0, '0101');
	await check(tables.first(), 0.5, '1111');
	await check(tables.first(), 1, '1010');
	await page.emulateMedia({ reducedMotion: 'no-preference' });
	console.log('Table scrolling passed', engine);
}

async function checkSplitTurn(page, url, kind) {
	await page.goto(`${url}?paging=${kind}`);
	await page.waitForSelector('[data-step-mounted]');
	await page.waitForTimeout(600);
	// Reveal locally trimmed turns before triggering the pending page load.
	const top = kind === 'mixed' ? 220 : kind === 'long' ? 395 : 95;
	const loading = page.getByRole('status', { name: '正在加载更早的消息' });
	for (let i = 0; i < 6 && !(await loading.isVisible()); i++) {
		await page.locator('.stream-scroll').evaluate((root, top) => {
			root.dispatchEvent(
				new WheelEvent('wheel', { deltaY: -200, bubbles: true })
			);
			root.scrollTop = top;
		}, top);
		await page.waitForTimeout(350);
	}
	await loading.waitFor({ timeout: 4000 });
	assert.equal(await loading.innerText(), '');
	assert.ok(await loading.locator('svg').isVisible());
	await page.waitForTimeout(1300);
	// Identify the same prose by its contents, independently of the anchor
	// implementation. Both its turn and its step id can change in the merge.
	const text = kind === 'mixed' ? '第 25 步检查完成。' : 'Answer 21.';
	const row = page.locator('[data-step-mounted]').filter({ hasText: text });
	const position = () =>
		row.evaluate((el) => {
			const { top, bottom } = el.getBoundingClientRect();
			return { id: el.id, top, bottom };
		});
	const before = await position();
	assert.ok(before.bottom > 0 && before.top < 720, 'anchor starts in view');
	if (kind === 'long') assert.ok(before.top < -200, 'reading mid-answer');
	await page.evaluate(() => window.dispatchEvent(new Event('release-page')));
	await page.waitForSelector('#chat-turn-t0', { state: 'attached' });
	await page.waitForTimeout(600);
	const after = await position();
	assert.notEqual(before.id, after.id, 'page must rebuild the partial turn');
	return after.top - before.top;
}

// Native wheel input, not scrollTop simulation. A correct final position can
// hide both brief reversals and repeated writes that interrupt momentum.
async function checkWheelScroll(page) {
	await page.evaluate(() => {
		const root = document.querySelector('.stream-scroll');
		const prop = Object.getOwnPropertyDescriptor(
			Element.prototype,
			'scrollTop'
		);
		let writes = 0;
		let wheels = 0;
		let lastWheel = 0;
		let maxWheelGap = 0;
		const recordWheel = (event) => {
			if (!event.isTrusted) return;
			const now = performance.now();
			if (wheels++) maxWheelGap = Math.max(maxWheelGap, now - lastWheel);
			lastWheel = now;
		};
		root.addEventListener('wheel', recordWheel, { passive: true });
		Object.defineProperty(root, 'scrollTop', {
			configurable: true,
			get: () => prop.get.call(root),
			set(value) {
				writes++;
				prop.set.call(root, value);
			},
		});
		// Sample after layout and the app's ResizeObserver corrections. A raw
		// animation frame can see pre-layout positions that never get painted.
		const tick = document.createElement('div');
		tick.style.cssText = 'position:fixed;pointer-events:none';
		document.body.append(tick);
		let previous = new Map();
		let distance = 0;
		let worstReverse = 0;
		const observer = new ResizeObserver(() => {
			const next = new Map();
			let movement;
			for (const row of root.querySelectorAll('[data-step-mounted]')) {
				const { top, bottom } = row.getBoundingClientRect();
				if (bottom <= 0 || top >= innerHeight) continue;
				next.set(row, top);
				if (previous.has(row)) movement ??= top - previous.get(row);
			}
			previous = next;
			distance += movement ?? 0;
			worstReverse = Math.min(worstReverse, movement ?? 0);
		});
		observer.observe(tick);
		let frame;
		const sample = () => {
			tick.style.width = tick.style.width === '1px' ? '2px' : '1px';
			frame = requestAnimationFrame(sample);
		};
		sample();
		window.stopWheelProbe = () => {
			cancelAnimationFrame(frame);
			observer.disconnect();
			tick.remove();
			delete root.scrollTop;
			root.removeEventListener('wheel', recordWheel);
			return {
				wheels,
				maxWheelGap,
				writes,
				worstReverse,
				distance,
				margin: root.firstElementChild.style.marginTop,
			};
		};
	});
	const steps = 36;
	const pixels = 144;
	if (engine === 'chromium') {
		// Chromium waits for wheel delivery on each Playwright round trip.
		// A busy runner can then split one gesture into several idle commits.
		// Let the browser pace the same travel as one native mouse gesture.
		const box = await page.locator('.stream-scroll').boundingBox();
		assert.ok(box);
		const session = await page.context().newCDPSession(page);
		try {
			await session.send('Input.synthesizeScrollGesture', {
				x: box.x + box.width / 2,
				y: box.y + box.height / 2,
				yDistance: steps * pixels,
				speed: 4600,
				gestureSourceType: 'mouse',
				preventFling: true,
			});
		} finally {
			await session.detach();
		}
	} else {
		for (let i = 0; i < steps; i++) {
			await page.mouse.wheel(0, -pixels);
			await page.waitForTimeout(16);
		}
	}
	await page.waitForTimeout(400);
	const probe = await page.evaluate(() => window.stopWheelProbe());
	console.log({ engine, probe });
	assert.ok(probe.wheels > 1, 'multiple native wheel events reach the stream');
	assert.ok(probe.distance > 3000, 'wheel must traverse unmeasured answers');
	assert.ok(probe.worstReverse >= -1, 'upward wheel must not twitch back');
	assert.ok(
		probe.writes <= 2,
		'avoid repeated scrollTop writes during a gesture'
	);
	assert.equal(
		probe.margin,
		'',
		'idle column must return to normal coordinates'
	);
}

async function checkScroll(page, url, pageErrors) {
	for (const kind of ['long', 'answer', 'mixed']) {
		const drift = await checkSplitTurn(page, url, kind);
		console.log({ engine, kind, drift });
		assert.ok(Math.abs(drift) <= 1, `split turn (${kind}) must stay anchored`);
	}
	await page.goto(`${url}?paging`);
	await page.waitForSelector('[data-step-mounted]');
	await page.waitForTimeout(1200);
	const movement = await page.evaluate(async () => {
		const root = document.querySelector('.stream-scroll');
		const wait = (ms) => new Promise((r) => setTimeout(r, ms));
		const up = (px) => {
			root.dispatchEvent(
				new WheelEvent('wheel', { deltaY: -px, bubbles: true })
			);
			root.scrollTop -= px;
		};
		up(20);
		await wait(80);
		const beforeGrowth = root.scrollTop;
		const tail = root.firstElementChild.lastElementChild;
		tail.style.height = '12px';
		await wait(100);
		const growth = root.scrollTop - beforeGrowth;
		root.scrollTop = 550;
		await wait(1400);
		const target = document.getElementById('chat-turn-t6');
		const y = () => target.getBoundingClientRect().top;
		up(200);
		const initial = y();
		await wait(150);
		const loading = y() - initial;
		up(100);
		await wait(100);
		const beforePage = y();
		window.dispatchEvent(new Event('release-page'));
		await wait(600);
		return {
			growth,
			loading,
			prepend: y() - beforePage,
			loaded: !!document.getElementById('chat-turn-t0'),
		};
	});
	console.log({ engine, movement });
	assert.ok(movement.loaded);
	for (const key of ['growth', 'loading', 'prepend'])
		assert.ok(Math.abs(movement[key]) <= 1, key);
	await page.goto(`${url}?turns`);
	await page.waitForSelector('[data-step-mounted]');
	await page.waitForTimeout(1500);
	const firstTurn = () =>
		page
			.locator('[id^="chat-turn-t"]:not([id*="-step-"])')
			.first()
			.getAttribute('id');
	const initialTurn = await firstTurn();
	await page.locator('.stream-scroll').hover();
	await checkWheelScroll(page);
	await page.mouse.wheel(0, -100000);
	await page.waitForTimeout(700);
	const revealedTurn = await firstTurn();
	const earlierReachable = initialTurn !== revealedTurn;
	await page.waitForSelector('[data-turn-placeholder]', {
		state: 'attached',
		timeout: 4000,
	});
	const windowStats = await page.evaluate(async () => {
		const root = document.querySelector('.stream-scroll');
		const wait = (ms) => new Promise((r) => setTimeout(r, ms));
		const target = [...root.querySelectorAll('[data-turn-placeholder]')].at(-1);
		const id = target.id;
		const mounted = root.querySelectorAll('[id$="-user"]').length;
		target.scrollIntoView({ block: 'start' });
		await wait(400);
		const restored = !!document.getElementById(id + '-user');
		root.dispatchEvent(
			new WheelEvent('wheel', { deltaY: -200, bubbles: true })
		);
		root.scrollTop = 1500;
		await wait(300);
		document.querySelector('[aria-label="回到底部"]').click();
		await wait(40);
		root.dispatchEvent(new WheelEvent('wheel', { deltaY: -20, bubbles: true }));
		root.scrollTop = 1500;
		await wait(700);
		return {
			mounted,
			restored,
			following: root.dataset.terminalPinned,
			remaining: root.scrollHeight - root.scrollTop - root.clientHeight,
		};
	});
	console.log({ engine, windowStats });
	assert.ok(windowStats.mounted < 30 && windowStats.restored);
	assert.equal(windowStats.following, 'false');
	assert.ok(windowStats.remaining > 500);
	await page.goto(url);
	await page.waitForSelector('[data-step-mounted]');
	await page.waitForTimeout(1500);
	await page.evaluate(() => {
		const root = document.querySelector('.stream-scroll');
		root.dispatchEvent(new WheelEvent('wheel', { deltaY: -1, bubbles: true }));
		root.scrollTop = root.scrollHeight * 0.65;
	});
	await page.waitForTimeout(1500);
	const expanded = [];
	for (const label of ['思考过程', '已思考并调用']) {
		const id = await page.evaluate((label) => {
			return [...document.querySelectorAll('[data-step-mounted]')].find(
				(el) => {
					const rect = el.getBoundingClientRect();
					const button = el.querySelector('button[aria-expanded]');
					return (
						rect.top > 0 &&
						rect.bottom < innerHeight &&
						button?.getAttribute('aria-expanded') === 'false' &&
						button.innerText.includes(label)
					);
				}
			)?.id;
		}, label);
		assert.ok(id, `a visible ${label} row is available`);
		const row = page.locator(`[id="${id}"] button[aria-expanded]`);
		await row.click();
		await page.waitForTimeout(350);
		const geometry = () =>
			page.evaluate((id) => {
				const root = document.querySelector('.stream-scroll');
				const el = document.getElementById(id);
				return {
					top: root.scrollTop,
					height: el.getBoundingClientRect().height,
					nextTop: el.nextElementSibling.getBoundingClientRect().top,
					open: el
						.querySelector('button[aria-expanded]')
						?.getAttribute('aria-expanded'),
				};
			}, id);
		const before = await geometry();
		await page.evaluate(() => {
			const root = document.querySelector('.stream-scroll');
			root.dispatchEvent(
				new WheelEvent('wheel', { deltaY: 30000, bubbles: true })
			);
			root.scrollTop = root.scrollHeight;
		});
		await page.waitForTimeout(1600);
		assert.equal(
			await page.locator(`[id="${id}"][data-step-placeholder]`).count(),
			1,
			'expanded row must actually leave the virtual window'
		);
		await page.evaluate((top) => {
			const root = document.querySelector('.stream-scroll');
			root.dispatchEvent(new WheelEvent('wheel', { deltaY: 1, bubbles: true }));
			root.scrollTop = top;
		}, before.top);
		await page.waitForTimeout(450);
		const after = await geometry();
		expanded.push({ id, before, after });
	}
	console.log(
		JSON.stringify({ engine, initialTurn, revealedTurn, expanded }, null, 2)
	);
	assert.ok(
		earlierReachable,
		'the first real wheel to the top must reveal older loaded turns'
	);
	for (const { before, after } of expanded) {
		assert.equal(
			after.open,
			'true',
			'expanded details must survive virtual unmount'
		);
		assert.ok(
			Math.abs(after.height - before.height) <= 1,
			'expanded height must survive'
		);
		assert.ok(
			Math.abs(after.nextTop - before.nextTop) <= 1,
			'the neighboring row must remain anchored'
		);
	}
	await page.getByTestId('switch-session').click();
	await page.waitForTimeout(1500);
	await page.evaluate((top) => {
		const root = document.querySelector('.stream-scroll');
		root.dispatchEvent(new WheelEvent('wheel', { deltaY: -1, bubbles: true }));
		root.scrollTop = top;
	}, expanded[0].before.top);
	await page.waitForTimeout(450);
	for (const { id } of expanded) {
		assert.equal(
			await page
				.locator(`[id="${id}"] button[aria-expanded]`)
				.getAttribute('aria-expanded'),
			'false',
			'a new session must start collapsed'
		);
	}
	await page.goto(`${server.resolvedUrls.local[0]}chat-scroll.html`);
	await page.waitForSelector('[data-step-mounted]');
	await page.waitForTimeout(1500);
	const result = await page.evaluate(async () => {
		const root = document.querySelector('.stream-scroll');
		const frame = () =>
			new Promise((resolve) => requestAnimationFrame(resolve));
		const count = () => ({
			mounted: document.querySelectorAll('[data-step-mounted]').length,
			placeholders: document.querySelectorAll('[data-step-placeholder]').length,
		});
		const baseline = count();
		const drift = [];
		const frameTimes = [];
		let maxMounted = 0;
		const probe = () => {
			const top = root.getBoundingClientRect().top + 200;
			return [...document.querySelectorAll("[id*='-step-']")].find((el) => {
				const rect = el.getBoundingClientRect();
				return rect.top <= top && rect.bottom > top;
			});
		};
		const wheel = (delta) =>
			root.dispatchEvent(
				new WheelEvent('wheel', { deltaY: delta, bubbles: true })
			);
		wheel(-10);
		root.scrollTop = root.scrollHeight * 0.65;
		await new Promise((resolve) => setTimeout(resolve, 1500));
		// For the SAME anchor node, a 4px scroll must move it by exactly 4px.
		// Any additional displacement is the twitch, even if scrollTop itself
		// legitimately changed to compensate an offscreen height correction.
		for (const delta of [-4, 4]) {
			for (let i = 0; i < 300; i++) {
				const target = probe();
				const before = target?.getBoundingClientRect().top;
				const started = performance.now();
				wheel(delta);
				root.scrollTop += delta;
				await frame();
				await frame();
				const after = target?.getBoundingClientRect().top;
				frameTimes.push(performance.now() - started);
				const extra =
					before != null && after != null ? after - before + delta : 0;
				if (Math.abs(extra) > 1) drift.push({ i, delta, extra, id: target.id });
				maxMounted = Math.max(maxMounted, count().mounted);
			}
		}
		return {
			baseline,
			maxMounted,
			final: count(),
			drift,
			overflowAnchor: getComputedStyle(root).overflowAnchor,
			framesOver70ms: frameTimes.filter((time) => time > 70).length,
		};
	});
	console.log(JSON.stringify({ engine, ...result, pageErrors }, null, 2));
	assert.equal(pageErrors.length, 0, 'browser must have no runtime errors');
	assert.equal(
		result.overflowAnchor,
		'none',
		'manual and native anchors must not compete'
	);
	assert.ok(
		result.baseline.placeholders > 250,
		"fixture must exceed a single long turn's viewport"
	);
	assert.ok(
		result.maxMounted < 100,
		'scrolling must retain real virtualization'
	);
	assert.equal(result.drift.length, 0, 'mixed-row scrolling must not twitch');
}
