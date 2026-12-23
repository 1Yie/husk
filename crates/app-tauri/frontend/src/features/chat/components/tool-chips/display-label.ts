/** Visible tool name. The row keeps the id for matching; the chip shows this.
 *  Every tool the hosts actually install is named here: the fallback below
 *  Title-Cases the id, which reads as a raw identifier (`fuzzy_patch` →
 *  "Fuzzy Patch") next to the rows that do speak Chinese. */
const NAMED: Record<string, string> = {
	// Kernel session tools.
	ask_question: '询问用户',
	ask_parent: '向父代理提问',
	answer_child: '回答子代理',
	todo: '任务清单',
	delegate: '委派子代理',
	wait_child: '等待子代理',
	link_workspace: '关联工作区',
	batch_execute: '批量执行',
	// Workspace and shell tools, plus the ids older sessions recorded.
	smart_read: '读取文件',
	read_file: '读取文件',
	fs_read: '读取文件',
	read: '读取文件',
	smart_grep: '搜索代码',
	grep: '搜索代码',
	glob: '搜索代码',
	search: '搜索代码',
	list_dir: '查看目录',
	smart_test_runner: '运行测试',
	apply_patch: '应用补丁',
	edit_file: '应用补丁',
	write_file: '应用补丁',
	fs_write: '应用补丁',
	fuzzy_patch: '局部修改',
	bash: '运行命令',
	shell: '运行命令',
	exec_command: '运行命令',
	run_command: '运行命令',
	pty: '运行命令',
	bg_run: '后台任务',
	service: '后台服务',
	// Web and desktop tools.
	browser_open: '打开网页',
	browser_tabs: '浏览器标签',
	browser_navigate: '浏览网页',
	browser_snapshot: '读取页面',
	browser_find: '查找网页元素',
	browser_act: '操作网页',
	browser_wait: '等待网页',
	browser_extract: '提取网页内容',
	browser_screenshot: '网页截图',
	browser_download: '下载网页附件',
	browser_upload: '上传网页附件',
	// Display names for archived conversations.
	pilot__browser_navigate: '浏览网页',
	pilot__browser_snapshot: '读取页面',
	pilot__browser_find: '查找网页元素',
	pilot__browser_act: '操作网页',
	pilot__browser_screenshot: '网页截图',
	pilot__browser_tabs: '浏览器标签',
	pilot__browser_emulate: '模拟设备',
	pilot__browser_inspect: '检查网页',
	pilot__browser_files: '浏览器文件',
	pilot__credential_search: '查找登录凭据',
	pilot__credential_fill: '授权登录',
	pilot__request_human_handoff: '请求接管',
	pilot__manual_takeover: '请求接管',
	pilot__browser_dom: '检查页面结构',
	pilot__browser_verify: '验证页面',
	pilot__browser_visual_diff: '比较页面截图',
	web_fetch: '访问网页',
	web_download: '下载文件',
	image_search: '搜索图片',
	view_image: '查看图片',
	screenshot: '截图',
	ui_snapshot: '读取界面',
	computer: '操作桌面',
	// Coding-mode tools.
	skill: '加载技能',
	submit_plan: '提交计划',
	remember: '记住偏好',
	memory_search: '检索记忆',
	goal_complete: '目标完成',
	goal_blocked: '目标受阻',
	serena: 'Serena',
	codemode: 'Code Mode',
	code_mode: 'Code Mode',
	// Office documents.
	office_create: '新建文档',
	office_open: '打开文档',
	office_close: '关闭文档',
	office_save: '保存文档',
	office_get: '读取文档',
	office_query: '查询文档',
	office_set: '修改文档',
	office_add: '添加内容',
	office_remove: '删除内容',
	office_move: '移动内容',
	office_batch: '批量修改文档',
	office_merge: '合并文档',
	office_import: '导入文档',
	office_view: '预览文档',
	office_validate: '校验文档',
	office_help: '查看文档帮助',
	office_skill: '加载文档技能',
	office_raw: '直接写入文档',
	office_exec: '运行文档脚本',
};

/** One line for a Code Mode host report. The model still receives the JSON. */
export function summarizeCodeModeResult(text: string): string | null {
	if (!text.startsWith('{')) return null;
	let value: unknown;
	try {
		value = JSON.parse(text);
	} catch {
		return null;
	}
	if (!value || typeof value !== 'object') return null;
	const record = value as Record<string, unknown>;
	if (typeof record.invocation !== 'string') return null;
	if (
		!('execution_id' in record) &&
		!('publication' in record) &&
		!('view' in record)
	) {
		return null;
	}
	const view = record.view as Record<string, unknown> | undefined;
	if (
		record.error_code === 'PUBLICATION_RECOVERY' ||
		view?.publication === 'recovery_required'
	) {
		return '发布需要核对，请检查已生效的文件，避免重复执行。';
	}
	if (
		view?.publication === 'awaiting_user_decision' &&
		record.invocation === 'completed'
	) {
		return '程序已完成，改动仍待确认。';
	}
	if (typeof record.result === 'string' && record.result.trim()) {
		return record.result.trim();
	}
	const intent =
		typeof record.summary === 'string' ? record.summary.trim() : '';
	if (record.invocation === 'completed') {
		const applied = Array.isArray(view?.applied)
			? view.applied.length
			: (view?.applied_count ?? view?.applied);
		const tail = applied === 0 ? '已完成，没有改动文件。' : '已完成。';
		return intent ? `${intent}，${tail}` : tail;
	}
	if (record.invocation === 'failed') {
		const reason =
			typeof record.reason === 'string' && record.reason.length > 0
				? record.reason
				: '执行没有完成。';
		const stage = typeof record.stage === 'string' ? record.stage : '';
		const tail = stage ? `失败（${stage}）：${reason}` : `失败：${reason}`;
		return intent ? `${intent}，${tail}` : tail;
	}
	if (record.invocation === 'drain_pending') {
		return '仍在清理，这次改动先留着。';
	}
	return null;
}

export function displayToolLabel(label: string): string {
	const named = NAMED[label];
	if (named) return named;
	if (!/^[a-z0-9_]+$/.test(label)) return label;
	return label
		.split('_')
		.filter(Boolean)
		.map((part) => part.charAt(0).toUpperCase() + part.slice(1))
		.join(' ');
}
