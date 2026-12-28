# 前端测试

前端使用 Node.js 24。Vitest、React Testing Library、user-event 和 jsdom 用例与业务源码放在一起，公共测试工具位于 `src/test/`。这层测试无需启动 Rust 后端、Tauri 窗口或模型服务。真实排版在 Playwright 中检查，桌面主窗口和 Core 的联调另在 macOS 上运行。

## 运行

在 `apps/desktop/frontend` 中执行：

```sh
npm ci
npm test                 # 单次运行全部测试
npm run test:watch       # 本地监听改动
npm run test:ui          # Vitest 交互界面
npm run test:coverage    # 覆盖率报告与关键模块门槛
npm run typecheck        # 检查应用、测试、测试工具与配置的类型
npm run check            # 类型检查、覆盖率测试、生产构建
```

运行单个模块或用例：

```sh
npm test -- src/stores/__tests__/agent-store.test.tsx
npm test -- -t 'stale restored tier'
```

开发、CI 和发布均使用 npm。更新依赖时一起提交 `package.json` 和 `package-lock.json`。

## 目录与测试层次

- `src/**/*.test.ts`：档位校验、导航分页边界、事件 reducer、历史回放、IPC 协议。
- `src/**/*.test.tsx`：真实 store 订阅、组件交互、思考与输入栏生命周期，以及事件到界面的完整对话流程。
- `src/test/setup.ts`：jest-dom 断言、DOM 能力安装、Tauri 模块模拟，以及每例结束后的清理。
- `src/test/tauri.ts`：集中管理 native invoke、事件监听、响应与乱序 Promise。
- `src/test/dom.ts`：可手动触发的尺寸/可见性观察器；不伪造浏览器的布局计算结果。
- `src/test/render.tsx`：公共 Provider 和组件渲染函数。

## Tauri 与事件边界

业务模块保持真实，只在原生能力边界模拟 `invoke`、`listen` 和窗口 API。未配置的 native 命令默认抛错，避免空对象响应掩盖缺失的测试依赖。每个用例可以覆写命令响应：

```ts
import { mockCommand, modelInfo, emitAgentEvent } from '@/test/tauri';

mockCommand(
	'agent_session',
	() => ({
		...modelInfo(),
		active_thinking_level: 'xhigh',
	}),
	'model_info'
);

emitAgentEvent({
	root: '/project',
	session: 1,
	event: { ReasoningDelta: { text: '分析边界', parent: null } },
});
```

`deferred<T>()` 用来控制并发请求的返回顺序。用它验证旧模型响应不会覆盖新选择，避免真实网络或依赖 sleep 的竞态测试。

store 的事件订阅通过 `initAgentStore()` 安装，返回 disposer；集成测试在结束后必须调用它。它会释放 native 监听、store 订阅、配置事件和未提交的合并定时器。测试中用 `useAgentStore.getInitialState()` 重置状态，不需要重置模块或引入另一份 React。

## 定时器、DOM 与组件

事件合并和耗时标签使用假定时器，并在 React `act()` 中推进。用户输入、菜单和审批使用 Testing Library 按角色/可访问名称查找，避免整页快照和依赖类名的断言。

思考状态容器测试只替换重 Markdown 子组件，真实保留状态容器和 Radix 交互，因此仍能捕获跨 16k 字符时的节点卸载问题。对话流程测试同样只隔离 Markdown/高亮，事件、reducer、store、ChatStream 和 ComposerBar 均走真实实现。

jsdom 不计算真实排版，也不模拟 GPU、CSS 动画性能、Tauri WebView 或网络延迟。本套件验证业务状态、生命周期与交互；帧率、滚动几何和原生兼容性应另用浏览器或 Tauri 实测。不要在这些测试中用固定毫秒数声称性能通过。

## 浏览器和桌面窗口

完成 `npm ci` 后，在 `apps/desktop/frontend` 中运行下列命令。Linux CI 安装浏览器时还使用 `--with-deps`。

```sh
npx playwright install chromium webkit
bash ../../../scripts/check-frontend-e2e.sh
```

[浏览器检查脚本](../../../scripts/check-frontend-e2e.sh)分别在 Chromium 和 WebKit 中检查会话首次打开、快速切换、浏览器页面、对话和代码模式滚动、生产构建的终端 CSP、工作区面板、终端菜单、设置窗口、Markdown 本地资源与远程徽章。Chromium 还检查 Fast 和 Ultra Fast 的选择与设置、欢迎页窄窗口布局与最近文件的打开路径。脚本核对每项报告的浏览器，任何一项失败或缺少引擎记录都会让脚本失败。单项复验示例见[终端与资源检查](scripts/terminal-reveal/README.md)。

首发回归使用真实输入栏和模拟 IPC。依次检查权限被拒、回读结果与选择不符、回执丢失，以及等待确认时用户改选只读。每次都要求模型提交次数为零，文字和附件仍在草稿中。最后一次按当前选择重试，整个过程只创建一个会话并提交一次。

运行日志和截图按场景与引擎分别保存在 `test-results/browser/<场景>/<引擎>/`。例如，`panels/webkit/` 中的结果来自 WebKit。浏览器页面脚本在同一进程内运行两个引擎，合并日志保存在 `browser-page/both/`。

浏览器夹具模拟了桌面 IPC。要检查真实 Tauri 窗口、默认功能 Core 和本机回环服务的连接，请按[桌面复验说明](../../../docs/goals/husk-core-daemon.md#双版本和-macos-本地签名包)运行。浏览器和原生窗口检查均独立于 `npm run check`。

## 覆盖率与 CI

`npm run test:coverage` 输出整个 `src` 的覆盖率，包含尚未覆盖的页面，避免只报告已测模块而掩盖缺口。思考档位、历史导航边界和输入栏更新判定设置了独立门槛；后续新增测试可逐步扩大门槛范围，不宣称整个前端已经覆盖完整。

[CI 的 frontend 任务](../../../.github/workflows/ci.yml)依次安装依赖、执行类型检查和 `npm run test:ci`、安装并运行浏览器检查，最后执行生产构建。CI 上传 `coverage/`（HTML、LCOV、JSON）和 `test-results/`（JUnit 和浏览器检查记录），保留 7 天。这两个目录都已被 Git 忽略。
