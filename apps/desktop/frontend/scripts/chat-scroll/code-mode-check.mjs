import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { inspectText } from '../terminal-reveal/appearance-check.mjs';

export async function checkCodeMode(page, url, pageErrors) {
	const parent = path.resolve(
		process.env.CHAT_SCROLL_OUTPUT || '.husk/scratch/code-mode-browser'
	);
	const engine = page.context().browser().browserType().name();
	const screenshots = path.join(parent, engine);
	await fs.mkdir(screenshots, { recursive: true });
	const results = [];
	const card = () =>
		page.getByRole('group', { name: 'Code Mode', exact: true });
	const go = async (scenario) => {
		await page.goto(`${url}?scenario=${scenario}`);
		if (scenario !== 'virtual') await card().first().waitFor();
	};
	const open = async (target = card().first()) => {
		await target.getByRole('button', { name: /Code Mode/ }).click();
	};
	// RowDetail clips its descendants while the grid is expanding. WebKit
	// can hit a different row if the click lands before that transition ends.
	const waitForExpansion = async (target) => {
		await target.evaluate(async (el) => {
			await Promise.all(
				el
					.getAnimations({ subtree: true })
					.filter(
						(animation) => animation.transitionProperty === 'grid-template-rows'
					)
					.map((animation) => animation.finished)
			);
		});
	};
	const openDetails = async (target = card()) => {
		const button = target.getByRole('button', { name: '执行详情' });
		await button.waitFor();
		await waitForExpansion(target);
		await button.click();
		await target
			.getByRole('button', { name: '执行详情', expanded: true })
			.waitFor();
		await waitForExpansion(target);
	};
	const text = async (target = card()) => await target.innerText();
	// WebKit can omit text from innerText while the row is expanding.
	const expectExpandedText = async (target, pattern) => {
		await page.waitForFunction(
			([el, source]) => new RegExp(source).test(el.innerText),
			[await target.elementHandle(), pattern.source],
			{ timeout: 5000 }
		);
	};
	const checkGuide = async (parent) => {
		const offset = await parent.evaluate((button) => {
			const icon = button.querySelector('svg').getBoundingClientRect();
			const guide = button.parentElement.querySelector(':scope > div.border-l');
			const center =
				guide.getBoundingClientRect().left +
				parseFloat(getComputedStyle(guide).borderLeftWidth) / 2;
			return Math.abs(icon.left + icon.width / 2 - center);
		});
		assert.ok(offset <= 0.5, `nested tool guide is off by ${offset}px`);
	};
	await page.goto(`${url}?scenario=script-running`);
	const live = page.getByRole('button', { name: /正在读取/ });
	await live.waitFor();
	assert.match(await text(live), /正在读取\s+Code Mode Cargo.toml/);
	await live.click();
	const script = page.getByRole('button', { name: /^Code Mode/ });
	await script.waitFor();
	await expectExpandedText(script, /进行中/);
	assert.equal(await page.locator('[data-code-line]').count(), 0);

	await page.goto(`${url}?scenario=script-tools`);
	await page.getByRole('button', { name: /1 次工具调用/ }).click();
	await script.waitFor();
	await expectExpandedText(script, /调用工具 6 次/);
	assert.doesNotMatch(await text(script), /JavaScript|6 项/);
	await script.evaluate((el) =>
		el.parentElement.scrollIntoView({ block: 'center' })
	);
	await script.locator('..').screenshot({
		path: path.join(screenshots, 'script-tools.png'),
		animations: 'disabled',
	});

	await script.getByText('调用工具 6 次').hover();
	const breakdown = page.getByRole('tooltip');
	await breakdown.waitFor({ timeout: 5000 });
	assert.match(
		await breakdown.textContent(),
		/搜索代码、查看目录 × 3、读取文件 × 2/
	);

	await page.goto(`${url}?scenario=script`);
	const phase = page.getByRole('button', { name: /1 次工具调用/ });
	await phase.waitFor();
	assert.equal(await phase.getAttribute('aria-expanded'), 'false');
	assert.match(await text(phase), /Code Mode 调用工具 2 次/);
	assert.doesNotMatch(await text(phase), /Promise|results/);
	assert.equal(await script.count(), 0);
	await page.screenshot({
		path: path.join(screenshots, 'script-collapsed.png'),
	});
	await phase.click();
	await script.waitFor();
	await checkGuide(script);
	assert.equal(await script.getAttribute('aria-expanded'), 'false');
	assert.equal(await page.locator('[data-code-line]').count(), 0);
	assert.equal(await page.getByRole('button', { name: /^已读取/ }).count(), 2);
	assert.equal(await card().count(), 0);
	await page.screenshot({
		path: path.join(screenshots, 'script.png'),
		animations: 'disabled',
	});
	await script.click();
	await page.locator('[data-code-line]').first().waitFor();
	assert.equal(await page.locator('[data-code-line]').count(), 5);
	await page.getByText('输出 0.23s').waitFor();
	await page.getByText(/\[workspace\]/).waitFor();
	await page.screenshot({
		path: path.join(screenshots, 'script-detail.png'),
		animations: 'disabled',
	});
	const originalSize = page.viewportSize();
	await page.setViewportSize({ width: 390, height: 720 });
	await page.reload();
	await page.evaluate(() => document.documentElement.classList.add('dark'));
	await phase.click();
	await checkGuide(script);
	await script.click();
	await page.getByText('输出 0.23s').waitFor();
	assert.ok(
		await page.evaluate(
			() => document.documentElement.scrollWidth <= innerWidth
		)
	);
	assert.ok(
		await script.evaluate(
			(el) => el.getBoundingClientRect().right <= innerWidth
		)
	);
	await page.screenshot({
		path: path.join(screenshots, 'script-narrow.png'),
		animations: 'disabled',
	});
	await page.setViewportSize(originalSize);
	results.push(
		'codemode uses the shared live preview, collapsed phase and tool details on desktop and narrow screens'
	);
	await go('success');
	assert.equal(await card().count(), 1);
	assert.equal(
		await page.evaluate(
			() =>
				window.__codeModeRequests.filter(
					(req) => req.args?.op === 'code_mode_execution_read'
				).length
		),
		0
	);
	await open();
	await card().locator('[data-code-line]').first().waitFor();
	await page.getByText('stdout: 你好🌱 a', { exact: true }).waitFor();
	await expectExpandedText(card(), /"中文🌱"/);
	assert.equal(
		await card()
			.getByRole('button', { name: '执行详情' })
			.getAttribute('aria-expanded'),
		'false'
	);
	assert.equal(
		await card()
			.getByRole('button', { name: /fs.readDir/ })
			.count(),
		0
	);
	await openDetails();
	await card()
		.getByRole('button', { name: /fs.readDir/ })
		.click();
	await card()
		.getByText(/README.md/)
		.last()
		.waitFor();
	await card().getByText('参数', { exact: true }).click();
	await card().getByRole('button', { name: '复制源码' }).click();
	await page.waitForTimeout(50);
	assert.match(await text(), /已复制|复制失败/);
	await card().evaluate((el) => el.scrollIntoView({ block: 'start' }));
	await page.screenshot({
		path: path.join(screenshots, 'success-light.png'),
		fullPage: true,
	});
	const reads = await page.evaluate(() =>
		window.__codeModeRequests.filter(
			(req) => req.args?.op === 'code_mode_execution_read'
		)
	);
	assert.ok(
		reads.some((req) => req.args.payload.read.from_sequence === 2),
		'event pagination must read the next page'
	);
	assert.ok(
		reads.some((req) => req.args.payload.read.offset > 0),
		'output must be read across pages'
	);
	assert.ok(
		reads.every(
			(req) =>
				req.args.path === '/code-mode-fixture' &&
				req.args.id === 7 &&
				req.args.payload.agent_id === 'agent-fixture' &&
				req.args.payload.execution_id === 'exec-a'
		)
	);
	results.push(
		'native + Console + JSON + lazy paginated artifacts + copy + params'
	);

	await go('null');
	await open();
	await card()
		.locator('pre')
		.filter({ hasText: /^null$/ })
		.waitFor();
	results.push('JSON null');
	for (const scenario of ['syntax', 'runtime', 'prepare']) {
		await go(scenario);
		await open();
		await card().locator('[data-code-line]').first().waitFor();
		assert.equal(
			await card().getByText(new RegExp(`程序错误 a`)).count(),
			1,
			'the error must be shown once'
		);
		if (scenario !== 'prepare') {
			await waitForExpansion(card());
			await card()
				.getByRole('button', { name: /定位第 2 行/ })
				.click();
			await card().locator('[data-code-line="2"]:focus').waitFor();
		} else
			assert.equal(
				await card()
					.getByRole('button', { name: /定位第/ })
					.count(),
				0
			);
		assert.match(await text(), /执行失败/);
	}
	results.push('JS syntax/runtime source + preparation error + single error');
	for (const scenario of ['process', 'denied']) {
		await go(scenario);
		await open();
		await page.getByText('没有 Console 输出', { exact: true }).waitFor();
		assert.match(await text(), /执行完成/);
		assert.doesNotMatch(
			await text(),
			/child stdout|child stderr|路径访问被拒绝/
		);
		await openDetails();
		await card()
			.getByRole('button', {
				name: scenario === 'process' ? /process.run/ : /fs.readDir/,
			})
			.click();
		await card()
			.getByText(scenario === 'process' ? /"exitCode": 7/ : /路径访问被拒绝/)
			.waitFor();
		assert.match(await text(), /执行完成/);
	}
	results.push(
		'handled process nonzero + native rejection stay in operation result'
	);

	await go('repeated-failures');
	assert.match(await text(), /超时/);
	assert.match(await text(), /执行超时：parent execution deadline exceeded/);
	await open();
	await openDetails();
	const failureGroup = card().getByRole('button', {
		name: 'fs.readDir 本地操作失败 × 3',
	});
	await failureGroup.waitFor();
	assert.equal(
		await card()
			.getByRole('button', { name: /fs\.readDir 操作失败/ })
			.count(),
		0
	);
	await failureGroup.click();
	assert.equal(
		await card()
			.getByRole('button', { name: /fs\.readDir 操作失败/ })
			.count(),
		3
	);
	results.push(
		'repeated operation failures group; final timeout stays visible'
	);

	for (const scenario of ['cancel', 'timeout', 'drain', 'pending', 'queued']) {
		await go(scenario);
		const expected = {
			cancel: '已取消',
			timeout: '超时',
			drain: '正在清理',
			pending: '改动待发布',
			queued: '排队中',
		}[scenario];
		await card().getByText(expected, { exact: true }).waitFor();
		if (scenario !== 'queued') {
			await page.evaluate(() => window.__codeModeFixture.lateProgress());
			assert.match(await text(), new RegExp(expected));
		}
	}
	results.push(
		'cancel + timeout + cleanup + publication + queue + late progress'
	);
	for (const scenario of ['missing', 'corrupt', 'missing-ui']) {
		await go(scenario);
		await open();
		await card().getByRole('alert').first().waitFor();
		await expectExpandedText(
			card(),
			scenario === 'missing'
				? /artifact not found/
				: scenario === 'corrupt'
					? /输出 JSON 格式损坏/
					: /执行来源缺失/
		);
	}
	results.push(
		'history replay + missing/corrupt artifacts + explicit missing ui'
	);

	await go('concurrent');
	assert.equal(await card().count(), 2);
	for (let index = 0; index < 2; index++) {
		const target = card().nth(index);
		await open(target);
		await openDetails(target);
		await target
			.getByText(`folder-${index === 0 ? 'a' : 'b'}`, { exact: true })
			.waitFor();
		await expectExpandedText(
			target,
			new RegExp(`folder-${index === 0 ? 'a' : 'b'}`)
		);
		assert.doesNotMatch(
			await text(target),
			new RegExp(`folder-${index === 0 ? 'b' : 'a'}`)
		);
	}
	results.push('concurrent same-name external tool call identity');
	for (const scenario of ['approval', 'approval-actions']) {
		await go(scenario);
		const allow = page.getByRole('button', {
			name: scenario === 'approval' ? '允许' : '允许访问',
			exact: true,
		});
		await allow.waitFor();
		assert.equal(
			await card()
				.first()
				.getByRole('button', { name: /Code Mode/ })
				.getAttribute('aria-expanded'),
			'false'
		);
		await allow.focus();
		await page.keyboard.press('Enter');
		await page.waitForFunction(() =>
			window.__codeModeRequests.some(
				(req) => req.args?.cmd?.ToolDecision?.approved === true
			)
		);
		const decisions = await page.evaluate(() =>
			window.__codeModeRequests
				.filter((req) => req.args?.cmd?.ToolDecision)
				.map((req) => req.args.cmd.ToolDecision)
		);
		assert.equal(decisions[0].request_id, 41);
		if (scenario === 'approval-actions')
			assert.equal(decisions[0].action, 'grant-directory');
	}
	await go('approval');
	await page.getByRole('button', { name: '拒绝', exact: true }).click();
	await page.waitForFunction(() =>
		window.__codeModeRequests.some(
			(req) => req.args?.cmd?.ToolDecision?.approved === false
		)
	);
	await go('approval-timeout');
	await page.getByText('审批超时', { exact: true }).waitFor();
	assert.equal(
		await page.getByRole('button', { name: '允许', exact: true }).count(),
		0
	);
	results.push(
		'collapsed real composer approvals + keyboard allow + grant actions + deny + timeout'
	);

	await go('large');
	await open();
	await card().locator('[data-code-line]').first().waitFor();
	assert.ok((await card().locator('[data-code-line]').count()) < 640);
	while (
		await card()
			.getByRole('button', { name: /还有 .* 行/ })
			.count()
	)
		await card()
			.getByRole('button', { name: /还有 .* 行/ })
			.click();
	assert.match(await text(), /尾部🌱/);
	assert.doesNotMatch(await text(), /�/);
	results.push('large code progressive reveal + cross-page UTF-8');

	await go('switch');
	await open();
	await page.evaluate(() => window.__codeModeFixture.switchSession());
	await page
		.getByRole('button', { name: /Code Mode 程序 other-session/ })
		.waitFor();
	assert.doesNotMatch(await text(), /你好🌱 a|console.log/);
	await open();
	await card()
		.getByText('stdout: 你好🌱 other-session', { exact: true })
		.waitFor();
	await page.evaluate(() => window.__codeModeFixture.unmount());
	await card().waitFor({ state: 'detached' });
	await page.evaluate(() => window.__codeModeFixture.remount());
	await card().waitFor();
	await open();
	await card()
		.getByText('stdout: 你好🌱 other-session', { exact: true })
		.waitFor();
	results.push('pending read session switch + unmount/remount ownership');

	await go('virtual');
	await page.waitForSelector('[data-step-mounted]');
	const stream = page.locator('.stream-scroll');
	const revealProgram = async () => {
		// Each prepend restores the previous viewport. Continue only after
		// that compensation, until the oldest card actually mounts.
		await page.waitForFunction(
			() => {
				const el = document.querySelector('.stream-scroll');
				if (el.querySelector('[aria-label="Code Mode"]')) return true;
				if (el.scrollTop > 0) {
					el.dispatchEvent(
						new WheelEvent('wheel', { deltaY: -1000, bubbles: true })
					);
					el.scrollTop = 0;
				}
				return false;
			},
			undefined,
			{ polling: 100 }
		);
		await card().first().waitFor();
	};
	await page.waitForFunction(
		() => document.querySelector('.stream-scroll')?.scrollTop > 0
	);
	await revealProgram();
	await open();
	await card().locator('[data-code-line]').first().waitFor();
	await stream.evaluate((el) => {
		el.scrollTop = el.scrollHeight;
	});
	await card().first().waitFor({ state: 'detached' });
	await revealProgram();
	results.push('real virtual history reveal/remount');
	await go('success');
	await open();
	await card().locator('[data-code-line]').first().waitFor();
	for (const width of [1100, 390]) {
		await page.setViewportSize({ width, height: width === 390 ? 640 : 720 });
		await page.evaluate(() => document.documentElement.classList.add('dark'));
		await page.waitForTimeout(500);
		assert.equal(
			await card().count(),
			1,
			'one program must remain one main card after resize'
		);
		if (
			(await card()
				.getByRole('button', { name: /Code Mode/ })
				.getAttribute('aria-expanded')) === 'false'
		)
			await open();
		await card().getByText('stdout: 你好🌱 a', { exact: true }).waitFor();
		await page.waitForTimeout(300);
		await card().evaluate((el) => el.scrollIntoView({ block: 'start' }));
		if (width === 1100) {
			const elements = card().locator('*');
			const labels = await elements.evaluateAll((nodes) =>
				nodes.flatMap((el, index) => {
					if (
						!el.getClientRects().length ||
						getComputedStyle(el).visibility !== 'visible' ||
						el.closest('pre')
					)
						return [];
					const number = el.closest('[data-code-line-number]');
					if (!number && el.closest('[data-code-line]')) return [];
					const text = [...el.childNodes]
						.filter((node) => node.nodeType === Node.TEXT_NODE)
						.map((node) => node.textContent.trim())
						.join('');
					return text ? [{ index, text, number: Boolean(number) }] : [];
				})
			);
			assert.ok(
				labels.some((label) => label.number),
				'source line numbers must be included in contrast checks'
			);
			assert.ok(
				labels.some((label) => !label.number),
				'program labels must be included in contrast checks'
			);
			const findings = [];
			for (const { index, text } of labels) {
				const { ratio, fontSize, fontWeight } = await inspectText(
					elements.nth(index)
				);
				const large =
					parseFloat(fontSize) >= (Number(fontWeight) >= 700 ? 18.67 : 24);
				if (ratio < (large ? 3 : 4.5)) findings.push({ text, ratio });
			}
			assert.deepEqual(findings, [], 'dark program text contrast');
		}
		await page.screenshot({
			path: path.join(screenshots, `success-dark-${width}.png`),
			fullPage: true,
		});
		const overflow = await page.evaluate(
			() => document.documentElement.scrollWidth > innerWidth
		);
		assert.equal(overflow, false, `page overflow at ${width}px`);
	}
	await page.setViewportSize({ width: 1100, height: 720 });
	await card().getByText('stdout: 你好🌱 a', { exact: true }).waitFor();
	await page.waitForTimeout(500);
	const drift = await page.locator('.stream-scroll').evaluate(async (el) => {
		el.dispatchEvent(new WheelEvent('wheel', { deltaY: -1, bubbles: true }));
		const before = el.scrollTop;
		await new Promise((resolve) => setTimeout(resolve, 400));
		return Math.abs(el.scrollTop - before);
	});
	assert.ok(
		drift <= 1,
		`settled code artifacts must leave scroll stable (${drift}px)`
	);
	results.push('light/dark + narrow/wide + settled scroll anchor');
	const viewportCases = [
		{ width: 320, height: 568 },
		{ width: 375, height: 812 },
		{ width: 639, height: 800 },
		{ width: 640, height: 800 },
		{ width: 641, height: 800 },
		{ width: 767, height: 800 },
		{ width: 768, height: 1024 },
		{ width: 769, height: 800 },
		{ width: 1023, height: 800 },
		{ width: 1024, height: 768 },
		{ width: 1025, height: 800 },
		{ width: 1279, height: 800 },
		{ width: 1280, height: 800 },
		{ width: 1281, height: 800 },
		{ width: 1440, height: 900 },
		{ width: 1535, height: 800 },
		{ width: 1536, height: 800 },
		{ width: 1537, height: 800 },
	];
	await go('success');
	await open();
	await card().locator('[data-code-line]').first().waitFor();
	await openDetails();
	await card()
		.getByRole('button', { name: /fs.readDir/ })
		.click();
	for (const viewport of viewportCases) {
		await page.setViewportSize(viewport);
		const geometry = await page.evaluate(() => {
			const root = document.documentElement;
			const card = document.querySelector(
				'[role="group"][aria-label="Code Mode"]'
			);
			const trigger = card?.querySelector(':scope > button[aria-expanded]');
			return {
				viewport: innerWidth,
				documentWidth: root.scrollWidth,
				cardWidth: card?.getBoundingClientRect().width ?? 0,
				triggerHeight: trigger?.getBoundingClientRect().height ?? 0,
			};
		});
		assert.equal(geometry.viewport, viewport.width);
		assert.ok(
			geometry.documentWidth <= viewport.width,
			`page overflow at ${viewport.width}px`
		);
		assert.ok(
			geometry.cardWidth <= viewport.width,
			`card overflow at ${viewport.width}px`
		);
		assert.ok(
			geometry.triggerHeight >= 24,
			`main control is too small at ${viewport.width}px`
		);
		await page.locator('.stream-scroll').evaluate((el) => {
			el.scrollTop = 0;
		});
		await page.screenshot({
			path: path.join(screenshots, `viewport-${viewport.width}.png`),
		});
	}
	await page.setViewportSize({ width: 1024, height: 768 });
	await page.evaluate(() => {
		const root = document.documentElement;
		root.style.fontSize = `${parseFloat(getComputedStyle(root).fontSize) * 2}px`;
	});
	const zoom = await page.evaluate(() => {
		const root = document.documentElement;
		const card = document.querySelector(
			'[role="group"][aria-label="Code Mode"]'
		);
		const status = card?.querySelector('[data-code-mode-status]');
		return {
			documentWidth: root.scrollWidth,
			statusFontSize: status
				? Number.parseFloat(getComputedStyle(status).fontSize)
				: 0,
		};
	});
	assert.ok(zoom.statusFontSize >= 20, 'status text must scale to 200%');
	assert.ok(zoom.documentWidth <= 1024, 'page overflow at 200% text');
	await page.locator('.stream-scroll').evaluate((el) => {
		el.scrollTop = 0;
	});
	await page.screenshot({
		path: path.join(screenshots, 'viewport-1024-text-200.png'),
	});
	await page.setViewportSize({ width: 812, height: 375 });
	const landscapeControl = card().getByRole('button', { name: '执行详情' });
	await landscapeControl.scrollIntoViewIfNeeded();
	assert.ok(await landscapeControl.boundingBox());
	await page.screenshot({
		path: path.join(screenshots, 'viewport-812-landscape.png'),
	});
	results.push('18 viewport widths + breakpoint edges + 200% text');

	const browser = page.context().browser();
	assert.ok(browser, 'browser context is available for touch testing');
	const touchContext = await browser.newContext({
		viewport: { width: 320, height: 568 },
		isMobile: true,
		hasTouch: true,
	});
	try {
		const touchPage = await touchContext.newPage();
		touchPage.on('pageerror', (error) => pageErrors.push(error.message));
		for (const viewport of viewportCases.filter(({ width }) => width < 1024)) {
			await touchPage.setViewportSize(viewport);
			await touchPage.goto(`${url}?scenario=success`);
			const touchCard = touchPage.getByRole('group', {
				name: 'Code Mode',
				exact: true,
			});
			await touchCard.waitFor();
			const trigger = touchCard.getByRole('button', { name: /Code Mode/ });
			await trigger.scrollIntoViewIfNeeded();
			const box = await trigger.boundingBox();
			assert.ok(box && box.height >= 24);
			await touchPage.touchscreen.tap(
				box.x + box.width / 2,
				box.y + box.height / 2
			);
			await touchPage.waitForFunction(
				() =>
					document
						.querySelector(
							'[role="group"][aria-label="Code Mode"] > button[aria-expanded]'
						)
						?.getAttribute('aria-expanded') === 'true'
			);
			await touchPage.screenshot({
				path: path.join(screenshots, `viewport-touch-${viewport.width}.png`),
				fullPage: true,
			});
		}
	} finally {
		await touchContext.close();
	}
	results.push('touch targets at every viewport below 1024px');
	assert.deepEqual(pageErrors, [], 'browser runtime errors');
	console.log(
		JSON.stringify(
			{ codeMode: 'pass', results, screenshots, pageErrors },
			null,
			2
		)
	);
}
