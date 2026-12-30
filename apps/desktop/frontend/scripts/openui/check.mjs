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
const { engine } = checkOptions([]);
const server = await createServer({
	configFile: path.join(root, 'openui.config.ts'),
	root,
	cacheDir: 'node_modules/.vite-openui',
	logLevel: 'error',
	plugins: [
		react(),
		{
			name: 'openui-fixture',
			configureServer(vite) {
				vite.middlewares.use(async (req, res, next) => {
					if (!req.url?.startsWith('/openui.html')) return next();
					res.setHeader('Content-Type', 'text/html');
					res.end(
						await vite.transformIndexHtml(
							req.url,
							`<html><head><meta name="viewport" content="width=device-width, initial-scale=1"></head><body><div id="root" style="max-width:680px;margin:0 auto;padding:16px"></div><script type="module" src="/scripts/openui/fixture.tsx"></script></body></html>`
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
				replacement: path.join(here, '../chat-scroll/tauri.ts'),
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
	const page = await browser.newPage({ viewport: { width: 740, height: 960 } });
	const errors = [];
	page.on('pageerror', (e) => {
		errors.push(e.message);
		console.error(e.message);
	});
	page.setDefaultTimeout(15000);
	// A Markdown answer must not fetch the entire SDK just to plot a table.
	const requests = [];
	const record = (request) => requests.push(request.url());
	page.on('request', record);
	await page.goto(server.resolvedUrls.local[0] + 'openui.html?table-only');
	await page.locator('.hui-trend').waitFor();
	await page.waitForLoadState('networkidle');
	page.off('request', record);
	assert.deepEqual(
		requests.filter(
			(url) =>
				url.includes('/openui/adaptive.tsx') ||
				url.includes('@openuidev_react-ui')
		),
		[]
	);
	await page.goto(server.resolvedUrls.local[0] + 'openui.html');
	await page.getByText('预计每月 ¥32240').waitFor();
	await page.locator('.hui-content svg').first().waitFor();
	await page.evaluate(() => document.fonts.ready);
	if (process.env.OPENUI_SCREENSHOTS)
		await page.screenshot({
			path: process.env.OPENUI_SCREENSHOTS + '/' + engine + '.png',
			fullPage: true,
		});
	const line = page
		.locator('.hui-content path[stroke="var(--husk-accent)"]')
		.first();
	await line.waitFor();
	const hoverChart = async (mode) => {
		const plot = await line.evaluate((el) =>
			el.ownerSVGElement.getBoundingClientRect().toJSON()
		);
		await page.mouse.move(
			plot.x + plot.width * 0.88,
			plot.y + plot.height * 0.43
		);
		const bubble = page.locator('.openui-chart-tooltip');
		await bubble.getByText('425', { exact: true }).waitFor();
		await page.waitForFunction(
			() =>
				getComputedStyle(document.querySelector('.openui-portal-tooltip'))
					.opacity === '1'
		);
		const rows = await bubble
			.locator('.openui-chart-tooltip-content-item')
			.evaluateAll((items) =>
				items.map((item) => {
					const label = item
						.querySelector('.openui-chart-tooltip-content-label')
						.getBoundingClientRect();
					const value = item
						.querySelector('.openui-chart-tooltip-content-value')
						.getBoundingClientRect();
					return { top: label.top, valueTop: value.top, right: value.right };
				})
			);
		assert.equal(rows.length, 2);
		for (const row of rows) {
			assert.ok(Math.abs(row.top - row.valueTop) < 1);
			assert.ok(Math.abs(row.right - rows[0].right) < 1);
		}
		const style = await bubble.evaluate((el) => {
			const css = getComputedStyle(el);
			const box = el.getBoundingClientRect();
			return {
				radius: css.borderRadius,
				font: css.fontSize,
				bg: css.backgroundColor,
				fit: box.left >= 0 && box.right <= innerWidth,
			};
		});
		assert.equal(style.radius, '10px');
		assert.equal(style.font, '12px');
		assert.ok(style.fit);
		assert.equal(
			await bubble
				.locator('.openui-chart-tooltip-content-item-separator:visible')
				.count(),
			0
		);
		if (process.env.OPENUI_SCREENSHOTS)
			await page.screenshot({
				path:
					process.env.OPENUI_SCREENSHOTS +
					'/' +
					engine +
					'-tooltip-' +
					mode +
					'.png',
				fullPage: true,
			});
		await page.mouse.move(0, 0);
		await bubble.waitFor({ state: 'hidden' });
		return style.bg;
	};
	const lightBubble = await hoverChart('light');

	const stroke = () => line.evaluate((el) => getComputedStyle(el).stroke);
	const original = await stroke();
	await page.evaluate(() =>
		document.documentElement.style.setProperty('--husk-accent', '#a13e85')
	);
	assert.notEqual(await stroke(), original);
	await page.getByRole('tab', { name: '趋势' }).focus();
	await page.keyboard.press('ArrowRight');
	await page.getByText('425').waitFor();
	await page.getByPlaceholder('单价').fill('90');
	await page.getByText('预计每月 ¥36270').waitFor();
	await page.waitForLoadState('networkidle');
	await page.reload();
	await page.getByText('预计每月 ¥36270').waitFor();
	await page.setViewportSize({ width: 344, height: 960 });
	await page.evaluate(() => document.documentElement.classList.add('dark'));
	await line.waitFor();
	const darkBubble = await hoverChart('dark');
	assert.notEqual(lightBubble, darkBubble);
	await page.getByText('调整方案').click();
	const review = page.getByLabel('发送内容');
	await page.mouse.move(0, 0);
	await review.waitFor();
	await page.evaluate(() =>
		Promise.allSettled(
			document
				.getAnimations()
				.filter((a) => a instanceof CSSTransition)
				.map((a) => a.finished)
		)
	);
	assert.match(await review.inputValue(), /每月单价 90/);
	assert.equal(await page.locator('body').getAttribute('data-sent'), null);
	assert.ok(
		await page
			.locator('.hui-content')
			.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)
	);
	if (process.env.OPENUI_SCREENSHOTS)
		await page.screenshot({
			path: process.env.OPENUI_SCREENSHOTS + '/' + engine + '-compact.png',
			fullPage: true,
		});
	await page.getByRole('button', { name: '发送', exact: true }).click();
	await page.getByText('已发送至当前会话').waitFor();
	assert.match(
		await page.locator('body').getAttribute('data-sent'),
		/每月单价 90/
	);
	await page.waitForLoadState('networkidle');
	await page.goto(server.resolvedUrls.local[0] + 'openui.html?controls');
	await page.getByText('订阅偏好').waitFor();
	const reset = page.getByRole('button', { name: '恢复默认' });
	await reset.locator('svg[focusable="false"]').waitFor();
	// Remount without reloading JS so the SDK takes the warm icon-cache path.
	for (let i = 0; i < 2; i++) {
		await page.evaluate(
			() => (document.documentElement.dataset.replyDisplay = 'markdown')
		);
		await page.locator('.hui-plain').waitFor();
		await page.evaluate(
			() => (document.documentElement.dataset.replyDisplay = 'auto')
		);
		await page.locator('.hui-adaptive').waitFor();
		await page.evaluate(
			() =>
				new Promise((resolve) =>
					requestAnimationFrame(() => requestAnimationFrame(resolve))
				)
		);
		assert.equal(await page.locator('.hui-errors').count(), 0);
		await reset.locator('svg[focusable="false"]').waitFor();
	}
	const checkFit = async () =>
		assert.ok(
			await page
				.locator('.hui-content')
				.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)
		);
	await checkFit();
	const actionMetrics = await page
		.locator('.openui-buttons button')
		.evaluateAll((buttons) =>
			buttons.map((button) => {
				const style = getComputedStyle(button);
				return [
					button.getBoundingClientRect().height,
					style.fontSize,
					style.paddingInlineStart,
				];
			})
		);
	assert.deepEqual(actionMetrics, [
		[32, '12px', '12px'],
		[32, '12px', '12px'],
	]);
	const plan = page.getByLabel('计费周期');
	await plan.click();
	await page.getByRole('menuitemradio', { name: '年付' }).click();
	assert.equal(await plan.innerText(), '年付');
	await reset.click();
	assert.equal(await plan.innerText(), '月付');
	const toggle = page.getByRole('switch');
	await toggle.click();
	assert.equal(await toggle.getAttribute('aria-checked'), 'false');
	await page.getByRole('checkbox').click();
	await page.getByLabel('备注').fill('每月结算');
	const sliders = page.getByRole('slider');
	assert.equal(await sliders.count(), 2);
	await sliders.first().press('ArrowRight');
	await page.evaluate(() => {
		document.documentElement.classList.add('dark');
		document.documentElement.style.setProperty('--husk-accent', '#c992ea');
	});
	await page.evaluate(async () => {
		await new Promise((r) =>
			requestAnimationFrame(() => requestAnimationFrame(r))
		);
		await Promise.allSettled(
			document
				.getAnimations()
				.filter((a) => a instanceof CSSTransition)
				.map((a) => a.finished)
		);
	});
	if (process.env.OPENUI_SCREENSHOTS)
		await page.screenshot({
			path: process.env.OPENUI_SCREENSHOTS + '/' + engine + '-controls.png',
			fullPage: true,
		});
	const date = page.getByLabel('开始时间');
	await date.press('Enter');
	const calendar = page.getByRole('dialog', { name: '选择日期' });
	await calendar.waitFor();
	await page.waitForFunction(() => {
		const popup = document.querySelector('[role=dialog]');
		return (
			popup &&
			getComputedStyle(popup).opacity === '1' &&
			getComputedStyle(popup).pointerEvents !== 'none'
		);
	});
	const box = await calendar.boundingBox();
	assert.ok(box && box.x >= 0 && box.x + box.width <= 344);
	if (process.env.OPENUI_SCREENSHOTS)
		await page.screenshot({
			path: process.env.OPENUI_SCREENSHOTS + '/' + engine + '-date.png',
			fullPage: true,
		});
	assert.equal(await calendar.locator('input,select').count(), 0);
	const year = calendar.getByRole('button', { name: /^年份/ });
	const month = calendar.getByRole('button', { name: /^月份/ });
	await year.click();
	const menu = page.getByRole('menu');
	await menu.waitFor();
	await page.waitForFunction(() => {
		const el = document.querySelector('[role=menu]');
		return (
			el &&
			getComputedStyle(el).opacity === '1' &&
			getComputedStyle(el).pointerEvents !== 'none'
		);
	});
	const current = menu.locator('[aria-checked=true]');
	assert.ok(
		await current.evaluate((el) => {
			const bounds = el.closest('[role=group]').getBoundingClientRect();
			const row = el.getBoundingClientRect();
			return row.top >= bounds.top && row.bottom <= bounds.bottom;
		}),
		'current year visible on open'
	);
	if (process.env.OPENUI_SCREENSHOTS)
		await page.screenshot({
			path: process.env.OPENUI_SCREENSHOTS + '/' + engine + '-year.png',
			fullPage: true,
		});
	const checkMenuScroll = async () => {
		const list = menu.getByRole('group');
		assert.equal(
			await menu.evaluate((el) => getComputedStyle(el).overflowY),
			'hidden'
		);
		const shell = await menu.boundingBox();
		const viewport = await list.boundingBox();
		assert.ok(
			viewport.y - shell.y >= 8 &&
				shell.y + shell.height - viewport.y - viewport.height >= 8
		);
		assert.ok(shell.x + shell.width - viewport.x - viewport.width >= 6);
		for (const edge of ['top', 'bottom']) {
			const visible = await list.evaluate((el, edge) => {
				el.scrollTop = edge === 'top' ? 0 : el.scrollHeight;
				const bounds = el.getBoundingClientRect();
				const row = (
					edge === 'top' ? el.firstElementChild : el.lastElementChild
				).getBoundingClientRect();
				return (
					el.scrollHeight > el.clientHeight &&
					row.top >= bounds.top - 1 &&
					row.bottom <= bounds.bottom + 1
				);
			}, edge);
			assert.ok(visible, edge + ' menu option visible');
		}
	};
	await checkMenuScroll();
	await menu.getByRole('menuitemradio', { name: '2028' }).click();
	await menu.waitFor({ state: 'hidden' });
	assert.match(await year.innerText(), /2028/);
	await month.press('Enter');
	await menu.waitFor();
	await page.waitForFunction(() => {
		const el = document.querySelector('[role=menu]');
		return (
			el &&
			getComputedStyle(el).opacity === '1' &&
			getComputedStyle(el).pointerEvents !== 'none'
		);
	});
	await checkMenuScroll();
	await menu.getByRole('menuitemradio', { name: '二月', exact: true }).click();
	await menu.waitFor({ state: 'hidden' });
	assert.match(await month.innerText(), /二月/);
	await calendar.getByRole('gridcell').filter({ hasText: /^29$/ }).waitFor();
	await year.press('Enter');
	await menu.waitFor();
	await page.keyboard.press('Escape');
	await menu.waitFor({ state: 'hidden' });
	assert.ok(await calendar.isVisible());
	await calendar
		.getByRole('gridcell')
		.filter({ hasText: /^12$/ })
		.getByRole('button')
		.click();
	assert.match(await date.innerText(), /2028年2月12日/);
	const range = page.getByLabel('试用区间');
	await range.click();
	const rangePopup = page.getByRole('dialog', { name: '选择日期范围' });
	assert.equal(await rangePopup.locator('select,input').count(), 0);
	for (const day of [13, 18])
		await rangePopup
			.getByRole('gridcell')
			.filter({ hasText: new RegExp('^' + day + '$') })
			.getByRole('button')
			.click();
	await rangePopup.getByRole('button', { name: '完成' }).click();
	assert.match(await range.innerText(), /13日.*18日/);
	await page.waitForLoadState('networkidle');
	await page.reload();
	await page.getByText(/12日/).waitFor();
	assert.match(await range.innerText(), /13日.*18日/);
	await range.click();
	await rangePopup.getByRole('button', { name: '清除' }).click();
	await page.keyboard.press('Escape');
	assert.equal(await range.innerText(), '选择日期范围');
	await checkFit();
	assert.equal(await page.locator('.hui-errors').count(), 0);
	await page.goto(server.resolvedUrls.local[0] + 'openui.html?smart');
	await page.getByText('输入量 1200').waitFor();
	await page.locator('.hui-trend').waitFor();
	await page.getByRole('button', { name: '付费转化（人）' }).click();
	await page.locator('.hui-trend').getByText('153 人').waitFor();
	await page.getByRole('button', { name: '新增试用（人）' }).click();
	await page.locator('.hui-trend').getByText('425 人').waitFor();
	await page.getByText('数据', { exact: true }).click();
	await page.getByLabel('复制表格').waitFor({ state: 'attached' });
	const viewport = page.locator('.hui-data-viewport');
	const thumb = page.locator(
		'.hui-data-frame [data-orientation="horizontal"] > div'
	);
	await thumb.waitFor();
	assert.ok(await viewport.evaluate((el) => el.scrollWidth > el.clientWidth));
	const handle = await thumb.boundingBox();
	const frame = await viewport.boundingBox();
	assert.ok(handle.x >= frame.x + 10);
	await page.mouse.move(handle.x + 6, handle.y + handle.height / 2);
	await page.mouse.down();
	await page.mouse.move(
		frame.x + frame.width - 5,
		handle.y + handle.height / 2,
		{ steps: 8 }
	);
	await page.mouse.up();
	await page.waitForFunction(() => {
		const el = document.querySelector('.hui-data-viewport');
		return (
			el.scrollLeft > 0 && el.scrollLeft + el.clientWidth >= el.scrollWidth - 1
		);
	});
	await page.setViewportSize({ width: 740, height: 960 });
	await thumb.waitFor({ state: 'hidden' });
	await page.setViewportSize({ width: 344, height: 960 });
	await page.getByText('图表', { exact: true }).click();
	await page.getByPlaceholder('记录观察').fill('跟踪变化');
	await page.getByText('模拟新增 100 个输入词元').click();
	await page.getByText('输入量 1300').waitFor();
	assert.equal(
		await page.getByPlaceholder('记录观察').inputValue(),
		'跟踪变化'
	);
	await checkFit();
	if (process.env.OPENUI_SCREENSHOTS)
		await page.screenshot({
			path: process.env.OPENUI_SCREENSHOTS + '/' + engine + '-smart.png',
			fullPage: true,
		});
	await page.goto(server.resolvedUrls.local[0] + 'openui.html?gallery');
	await page.waitForLoadState('networkidle');
	await page.evaluate(() => document.fonts.ready);
	for (const [width, dark] of [
		[344, false],
		[740, true],
		[344, true],
		[740, false],
	]) {
		await page.setViewportSize({ width, height: 960 });
		await page.evaluate(
			(dark) => document.documentElement.classList.toggle('dark', dark),
			dark
		);
		await page.evaluate(
			() =>
				new Promise((resolve) =>
					requestAnimationFrame(() => requestAnimationFrame(resolve))
				)
		);
		await page.evaluate(() =>
			Promise.allSettled(
				document
					.getAnimations()
					.filter((a) => a.effect?.getTiming().iterations !== Infinity)
					.map((a) => a.finished)
			)
		);
		const editable = page.locator('.openui-editable-table-wrapper');
		const cell = editable.locator(
			'tbody tr:last-child td:first-child .openui-editable-table-cell-base'
		);
		assert.equal(
			await editable.evaluate((el) => getComputedStyle(el).borderRadius),
			'18px'
		);
		await cell.dblclick();
		await cell.locator('input').waitFor();
		assert.ok(
			await cell.evaluate((el) => {
				const style = getComputedStyle(el);
				return (
					style.borderBottomLeftRadius === '17px' &&
					style.borderBottomRightRadius === '17px' &&
					style.boxShadow.includes('inset')
				);
			})
		);
		await page.keyboard.press('Escape');
		await cell.locator('input').waitFor({ state: 'hidden' });
		await editable.locator('thead').click();
		const actions = page.getByRole('group', { name: '表格更改' });
		const edit = async (value) => {
			await cell.dblclick();
			await cell.locator('input').fill(value);
			await cell.locator('input').press('Enter');
		};
		await edit('项目乙');
		await actions.getByText('已修改 1 处').waitFor();
		for (const name of ['重置', '保存更改']) {
			const button = actions.getByRole('button', { name });
			assert.deepEqual(
				await button.evaluate((el) => {
					const css = getComputedStyle(el);
					return [css.height, css.fontSize, css.borderRadius, css.paddingLeft];
				}),
				['32px', '12px', '14px', '12px']
			);
		}
		assert.ok(await actions.evaluate((el) => el.scrollWidth <= el.clientWidth));
		await actions.getByRole('button', { name: '重置' }).click();
		await actions.waitFor({ state: 'hidden' });
		await cell.getByText('项目甲').waitFor();
		const block = page.locator('.hui-content [data-streamdown="code-block"]');
		await block.locator('pre code .token.keyword').waitFor();
		assert.equal(
			await block.locator('pre code').innerText(),
			'const count = 18'
		);
		assert.equal(
			await block
				.locator('pre code')
				.evaluate((el) => getComputedStyle(el).backgroundColor),
			'rgba(0, 0, 0, 0)'
		);
		assert.equal(await block.getByLabel('复制代码').count(), 1);
		const tickGap = await page.evaluate(() => {
			const bar = document.querySelector('.openui-bar-chart-bar');
			const tick = document.querySelector('.openui-bar-chart-x-tick');
			return (
				tick.getBoundingClientRect().top - bar.getBoundingClientRect().bottom
			);
		});
		assert.ok(tickGap >= 2 && tickGap < 14, 'bar label gap ' + tickGap);
		for (const name of ['bar-chart', 'horizontal-bar-chart']) {
			const bars = page.locator('.openui-' + name + '-bar');
			await bars.first().waitFor();
			assert.equal(await bars.count(), 3);
		}
		assert.equal(
			await page
				.locator(
					'.openui-bar-chart-internal-line:visible,.openui-horizontal-bar-chart-internal-line:visible,.openui-segmented-bar-segment-line:visible'
				)
				.count(),
			0
		);
		const report = await page.evaluate(() =>
			Array.from(document.querySelectorAll('.hui-content')).map(
				(el, index) => ({
					index,
					width: el.scrollWidth - el.clientWidth,
					height: el.clientHeight,
					error: el.closest('section').querySelector('.hui-errors p')
						?.textContent,
				})
			)
		);
		console.log(
			'Gallery',
			width,
			dark ? 'dark' : 'light',
			report.length,
			report.filter((row) => row.width > 1 || row.height < 10 || row.error)
		);
		if (process.env.OPENUI_SCREENSHOTS)
			await page.screenshot({
				path:
					process.env.OPENUI_SCREENSHOTS +
					'/' +
					engine +
					'-gallery-' +
					(dark ? 'dark-' : 'light-') +
					width +
					'.png',
				fullPage: true,
			});
		assert.equal(report.length, 18);
		assert.ok(
			report.every((row) => row.width <= 1 && row.height >= 10 && !row.error)
		);
	}
	const grid = page.locator('.openui-editable-table-wrapper');
	await grid.locator('.openui-editable-table-cell-base').dblclick();
	await grid.locator('input').fill('项目乙');
	await grid.locator('input').press('Enter');
	await page.getByRole('button', { name: '保存更改' }).click();
	await review.waitFor();
	assert.match(await review.inputValue(), /项目乙/);
	assert.equal(await page.locator('body').getAttribute('data-sent'), null);
	await page.getByRole('button', { name: '取消', exact: true }).click();
	await grid.getByText('项目乙').waitFor();
	assert.deepEqual(errors, []);
} finally {
	await browser?.close();
	await server.close();
}
