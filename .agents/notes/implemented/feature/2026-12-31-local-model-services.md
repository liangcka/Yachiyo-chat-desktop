# 连接本机的模型服务

## Status

implemented

## Problem

- 自定义端点只接受 `https://`，而 Ollama、LM Studio、llama.cpp 等本机服务默认只提供 `http://localhost`，无法添加。
- 即使绕过地址检查，表单仍要求 20 位以上的 API Key；网关还会先走系统代理，代理返回的错误会掩盖“服务没有启动”。

## Decision

- 本机之外仍然必须使用 `https://`。只有桌面版、且主机是 `localhost` 或回环地址字面量时才接受 `http://`；解析 URL 后再判断主机，不做域名解析，因此 `localhost.example.com`、`localhost@example.com` 都会被拒绝。前端 `isValidBaseUrl` 与网关 `is_valid_base_url` 规则相同，云函数不变。
- 模型服务的重定向会把请求正文（307、308）和 `x-api-key` 这类自定义头带到新地址。从 https 或本机转向其他 http 地址时一律不跟随，按原响应的状态码报错。网页抓取与它共用客户端，自己接着走完这种跳转，各跳共用一个总时限。
- 本机服务的 Key 可以留空，也不限制最短长度。留空时保存占位值，后面的存储与请求流程不需要为“没有 Key”增加分支。
- 对本机服务只使用不经代理的客户端，不再换线路重试。
- 自定义模型表单提供 Ollama 与 LM Studio 的默认地址；模型仍由用户从服务返回的列表里选择。
- 连接失败时提示“本机的模型服务没有响应，请确认它已经启动”。拒绝连接说明服务没有启动，不再重试，约两秒就能看到提示；接受连接之后才断开的照常重试。

## Alternatives considered

- 允许局域网地址使用 `http://`：Key 与代码会以明文经过网络，需要时应当由用户在服务前面配置 https。
- 把 Ollama 做成独立的厂商卡片：厂商卡片以固定的模型列表和必填的 Key 为前提，本机服务两者都没有。

## Consequences

- 上下文长度由本机服务决定，常比应用按模型名推断的小；超出时有的服务会静默丢掉开头的内容。指南里说明需要在服务端调大，并在高级配置里填写同样的值。

## Verification

- `gateway_tests.rs`：地址规则；用真实的本地 HTTP 服务列出模型并完成一次对话。`http.rs` 的单元测试覆盖重定向。
- `agent_tests.rs`：服务没有启动时不重试。
- `llm.test.ts`、`LlmSettingsPanel.test.tsx`、`run-failure.test.ts`：前端规则、一键填入、换成远程地址后重新要求 Key、失败提示。
