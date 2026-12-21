# 补全 macOS 侧栏浏览器的 Safari 版本标识

Accepted: 2026-12-18

## Problem

本机无痕 WKWebView 的请求头和 `navigator.userAgent` 都止于 `AppleWebKit/605.1.15 (KHTML, like Gecko)`。依赖 `Version/` 和 `Safari/` 的页面无法从中读取浏览器版本。

## Proposal

在 `crates/app-tauri/backend/ipc/browser/native.rs` 创建 macOS 子视图时，通过 Tauri 的 `user_agent` 设置桌面 Safari 格式的完整 UA。沿用本机实测的标准 Mac WebKit 前缀，从系统 Safari 的应用包读取并校验主、次版本，追加 `Version/<主>.<次> Safari/605.1.15`。版本不可用时保留 WKWebView 默认值。

## Alternatives

只改页面脚本会遗漏首个 HTTP 请求。写死 Safari 版本会在系统更新后失准。保留系统引擎，避免用 Chromium 标识宣称不具备的能力。

## Acceptance criteria

### Observable main path

原生测试页收到的首个请求 UA 与页面读取的值相同，且携带本机 Safari 主、次版本。

### Boundary, failure, and compatibility matrix

无效版本不能进入请求头。保留无痕存储、导航和权限策略；其他平台、主窗口和模型请求沿用各自的 UA。

### Verification layers and explicit gaps

运行 `nice -n 10 cargo test -p husk --bin husk ipc::browser` 和 `HUSK_TEST_NATIVE_BROWSER=1 nice -n 10 cargo test -p husk --test native_browser`。只验证本机页面，不以特定第三方站点为验收条件。

## Risks

Safari 格式的 UA 会影响站点分流，不能补齐缺失的 Web API。仅对 macOS 网页标签设置该值。

## Checklist

- [x] 设置原生子视图 UA，覆盖版本处理边界。
- [x] 验证首个请求与脚本一致，更新侧栏浏览器说明。

## Result

macOS 27.3 的原生窗口测试先复现了缺失版本的 UA，修复后首个页面请求和 `navigator.userAgent` 都以 `Version/27.3 Safari/605.1.15` 结尾。浏览器 IPC 两项测试通过。其他平台及外部站点未测试。
