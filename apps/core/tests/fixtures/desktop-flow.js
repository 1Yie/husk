// Served only by scripts/check-desktop-flow.py. Exercise the actual renderer
// through its DOM, without substituting Tauri commands or injecting events from Core.
(async () => {
	const phase = PHASE;
	const errors = [];
	const originalError = console.error;
	console.error = (...args) => {
		errors.push(args.map(String).join(' '));
		originalError(...args);
	};
	window.addEventListener('error', (event) => errors.push(event.message));
	window.addEventListener('unhandledrejection', (event) =>
		errors.push(String(event.reason))
	);
	const report = (result) =>
		fetch(RESULT_PATH, {
			method: 'POST',
			body: JSON.stringify({ phase, ...result }),
		});
	const visible = (selector) =>
		[...document.querySelectorAll(selector)].filter(
			(el) => el.getClientRects().length && !el.disabled
		);
	const wait = async (label, read) => {
		for (let n = 0; n < 240; n++) {
			if (errors.length) throw new Error('WebView error during ' + label);
			const value = read();
			if (value) return value;
			await new Promise((resolve) => setTimeout(resolve, 50));
		}
		throw new Error('Timed out: ' + label);
	};
	const button = (name) =>
		wait(name, () =>
			visible('button').find(
				(el) => el.ariaLabel === name || el.innerText.trim() === name
			)
		);
	const transcript = () =>
		visible('[data-terminal-scroll]')[0]?.innerText || '';
	const meter = async (cost) => {
		// Compact title bars show only the icon. Both layouts expose the
		// exact request total in the same details popover.
		const tokens = await button('Token 用量');
		tokens.click();
		await wait('latest request tokens', () => {
			const panel = document.getElementById(tokens.getAttribute('aria-controls'));
			return panel?.innerText.includes('本次 Token 用量') &&
				/\b150 tok\b/.test(panel.innerText);
		});
		tokens.click();
		await wait('usage closed', () => tokens.ariaExpanded === 'false');
		await wait(
			'session cost ' + cost,
			() => visible('button[aria-label="会话成本 ' + cost + '"]')[0]
		);
	};
	try {
		await wait('composer', () => visible('textarea[data-composer]')[0]);
		await wait(
			'splash',
			() => !document.querySelector('#husk-splash:not(.leaving)')
		);
		if (phase === 'send') {
			(await button('新建会话')).click();
			// Make an explicit selection so the request goes through the
			// first-send confirmation path across the native bridge.
			await wait('draft ready', () =>
				visible('[data-draft-session="true"] textarea[data-composer]')[0]
			);
			const modes = await wait(
				'permission picker',
				() =>
					visible(
						'button[aria-label^="权限模式"], button[aria-label="模式与权限"]'
					)[0]
			);
			modes.dispatchEvent(
				new PointerEvent('pointerdown', {
					bubbles: true,
					button: 0,
					pointerType: 'mouse',
				})
			);
			(
				await wait(
					'default permission',
					() => visible('[role="menuitem"][aria-label="默认"]')[0]
				)
			).click();
			await wait(
				'picker closed',
				() => !visible('[role="menuitem"][aria-label="默认"]').length
			);
			for (const action of ['refuse', 'accept']) {
				await wait('idle composer', () =>
					document.querySelector('button[aria-label^="无法发送"]')
				);
				const input = visible('textarea[data-composer]')[0];
				input.focus();
				Object.getOwnPropertyDescriptor(
					HTMLTextAreaElement.prototype,
					'value'
				).set.call(input, 'proof-' + action);
				input.dispatchEvent(new Event('input', { bubbles: true }));
				const submit = await wait(
					'send button',
					() => visible('button[aria-label="发送"]')[0]
				);
				submit.click();
				await wait('submitted ' + action, () =>
					transcript().includes('proof-' + action)
				);
				(await button(action === 'accept' ? '允许' : '拒绝')).click();
				await wait(action, () => transcript().includes('finished-' + action));
				await meter(action === 'refuse' ? '$0.500' : '$1.00');
			}
		} else {
			(await button('新建会话')).click();
			await wait(
				'empty draft',
				() => !transcript().includes('finished-accept')
			);
			const row = await wait('saved conversation', () =>
				visible('#session-navigation [role=button]').find((el) =>
					/proof-refuse|Desktop fixture/.test(el.innerText)
				)
			);
			row.click();
		}
		await wait('restored turns', () =>
			[
				'proof-refuse',
				'finished-refuse',
				'proof-accept',
				'finished-accept',
			].every((marker) => transcript().split(marker).length === 2)
		);
		await meter('$1.00');
		if (errors.length) throw new Error('Unhandled WebView errors');
		await report({ ok: true });
	} catch (error) {
		await report({
			ok: false,
			error: String(error),
			page: document.body.innerText.slice(-1500),
			errors,
			buttons: visible('button')
				.map((el) => el.ariaLabel)
				.filter(Boolean)
				.slice(-16),
		});
	}
})();
