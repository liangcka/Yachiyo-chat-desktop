# Agent Note: Artifacts 实时沙箱画布与离线预览运行时

Status: implemented

## Problem

既有 `ArtifactsPaneView.tsx` 仅列举工具步骤与图像缩略图，`MarkdownContent.tsx` 仅渲染静态代码框，且 `tauri.conf.json` 配置 `frame-src: 'none'` 与 `script-src: 'self'`，无法实时预览交互式 HTML、SVG、Mermaid 图表与单文件 React 组件，也缺少流式生成防闪烁与报错自修复闭环。

## Decision

1. **流式状态机解析与多版本追踪 (`src/features/artifacts/artifact-parser.ts`)**：
   - 单遍扫描识别 `<antArtifact>` / `<artifact>` 自定义标签及可配置的 `html` / `svg` / `mermaid` / `jsx` / `tsx` 围栏代码块，保持普通语言代码块与旧历史消息渲染语义不变。
   - 抑制流式尾部尚未闭合的半截开标签文本，在语法闭合前保持 `closed: false` 与 `isStreaming` 标记；跨消息按显式 `id` 或同名标题聚合生成 `v1`、`v2`… 多版本历史。
2. **强隔离沙箱与不放宽 `'unsafe-inline'` 的最小 CSP 演进**：
   - `ArtifactSandboxPreview.tsx` 固定使用 `<iframe sandbox="allow-scripts">`（禁止附加 `allow-same-origin`），并在 `srcdoc` 中注入 `<meta http-equiv="Content-Security-Policy">`（`default-src 'none'; script-src 'self' blob:; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'`）。
   - `src-tauri/tauri.conf.json` 仅将 `frame-src` 调整为 `'self'`、`script-src` 调整为 `'self' blob:`（`public/_headers` 同步放行 `blob:`），不引入 `'unsafe-inline'` 或 `'unsafe-eval'`，完整保留 Tauri 对主窗口脚本的静态资产 CSP 校验。
   - `sandbox-document.ts` 剥离 HTML 中的 `<script>` 与静态 `on*` 事件属性，由沙箱内部 `bootstrap.js` 在不透明 `"null"` 源内创建受控 `blob:null/...` 脚本执行，彻底阻断对 `window.parent`、`localStorage`、IndexedDB、Tauri IPC 与外部网络的访问。
   - `sandbox-types.ts` 的 `parseSandboxMessage` 校验 `event.source === iframe.contentWindow`、不透明源 `"null"` 及每实例随机 `channel` token，防止跨上下文伪造消息。
3. **100% 离线本地运行时打包 (`vite.config.ts`、`jsx-compiler.ts`、`sandbox-react-entry.ts`)**：
   - 禁止依赖 `esm.sh` / `unpkg` 等外网 CDN。在 `vite.config.ts` 中通过 `artifactSandboxAssetsPlugin` 于开发态中间件及构建产物 `assets/sandbox/` 提供经典 IIFE 资产：`bootstrap.js`、`react-runtime.js`（本地 `esbuild` 打包 `react` + `react-dom/client` + `lucide-react`）与 `mermaid.min.js`（本地 `mermaid` 独立 IIFE），并排除出 PWA 预缓存清单以防超出 2MB 预缓存上限。
   - 单文件 JSX/TSX 由按需动态加载的本地 `sucrase` 在宿主侧编译为 CommonJS 字符串，无需 `'unsafe-eval'`，同时可在编译阶段立即捕获语法错误。
4. **右侧画布双视图与报错一键自修复闭环 (`ArtifactsPaneView.tsx`、`MarkdownContent.tsx`、`DesktopRightPane.tsx`、`DesktopLayout.tsx`)**：
   - `ArtifactsPaneView.tsx` 在存在可预览产物时呈现「实时产物 / 执行记录」双标签（仅有工具步骤或空白时保持既有展示与兼容）；流式期间锁定源码视图与生成提示条防闪烁，闭合后自动无缝切入实时预览，并提供版本切换、预览/源码切换、复制源码、单文件下载、刷新与明暗主题 `postMessage` 无刷新同步。
   - 沙箱捕获编译错误、React `ErrorBoundary` 渲染异常、`window.onerror`、`unhandledrejection` 与 `securitypolicyviolation` 并展示底部错误条；点击「一键修复」通过 `buildArtifactFixPrompt` 组装 Artifact 标识、完整报错堆栈与当前源码，直接回填给 `controller.send` 触发修复。

## Alternatives considered

- **通过外网 CDN (`esm.sh` / `unpkg`) 动态导入 React 与 Mermaid**：在离线桌面端及弱网环境下直接白屏，且违反沙箱零外联策略，故否决。
- **在 `tauri.conf.json` 中放开 `script-src 'unsafe-inline' 'unsafe-eval'` 与关闭 `script-src` 资产校验**：会削弱主窗口防范 XSS 触达 Tauri IPC 的能力，改为 `script-src 'self' blob:` 配合沙箱内部 `blob:` 加载更稳妥。
- **使用 `<script type="module">` 加载沙箱依赖**：不透明 `"null"` 源的 `sandbox="allow-scripts"` 子框加载 ES Module 会触发严格 CORS 校验；改用经典 IIFE 脚本无此限制。

## Consequences

- 新增前端运行依赖 `mermaid` 与 `sucrase`；预览运行时资产置于 `dist/assets/sandbox/` 按需加载，不影响主包首屏体积。
- 沙箱内仅支持原生 HTML/SVG、Mermaid 与内置 `react`/`react-dom/client`/`lucide-react`，引用其他第三方 npm 包或外链 CDN 脚本时会被沙箱拦截并在底部错误栏提示一键修复为纯本地实现。

## Verification

- `npm run typecheck`
- `npm run lint`
- `npm run test:unit`
- 在本地 Vite 生产构建产物与 Edge/Chromium（断网阻断全部外部请求并施加严格 CSP）实测 HTML 隔离与点击、Mermaid 离线渲染与语法报错捕获、React TSX 离线编译渲染与 ErrorBoundary 异常上报。
