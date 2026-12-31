import { describe, expect, it } from "vitest";
import { describeRunFailure, runFailure } from "./run-failure";

describe("运行失败", () => {
  it.each([
    ["API_KEY_MISSING", "", "密钥", "settings"],
    ["PROVIDER_ERROR", "上游返回错误 401 Unauthorized：Incorrect API key provided", "密钥", "settings"],
    ["PROVIDER_ERROR", "上游返回错误 403: forbidden", "权限", "settings"],
    ["PROVIDER_ERROR", "上游返回错误 402 Payment Required", "额度", "settings"],
    ["PROVIDER_ERROR", "insufficient balance", "余额", "settings"],
    ["PROVIDER_ERROR", "上游返回错误 429：insufficient_quota", "额度", "settings"],
    ["PROVIDER_ERROR", "上游返回错误 429 Too Many Requests", "频繁", "retry"],
    ["PROVIDER_ERROR", "上游返回错误 404：unknown", "模型", "settings"],
    ["PROVIDER_ERROR", "model not found", "模型", "settings"],
    ["INVALID_REQUEST", "maximum context length exceeded", "压缩上下文", "context"],
    ["PROVIDER_ERROR", "上游返回错误 503 Service Unavailable", "服务", "retry"],
    ["PROVIDER_ERROR", "上游网络错误: 401 bytes", "连接", "retry"],
    ["PROVIDER_ERROR", "上游网络错误: error sending request for url (http://localhost:11434/v1/chat/completions)", "已经启动", "retry"],
    ["PROVIDER_ERROR", "上游网络错误: error sending request for url (https://localhost.example.com/v1/chat/completions)", "连接", "retry"],
    ["PROVIDER_ERROR", "上游流读取失败: EOF", "连接", "retry"],
    ["PROVIDER_ERROR", "上游超时", "连接", "retry"],
    ["NETWORK_ERROR", "", "连接", "retry"],
    ["STREAM_ERROR", "STREAM_DISCONNECTED", "连接", "retry"],
    ["WORKSPACE_BUSY", "", "其他任务", "retry"],
    ["WORKSPACE_UNAVAILABLE", "", "项目", "project"],
    ["WORKSPACE_REQUIRED", "", "项目", "project"],
    ["INVALID_REQUEST", "", "请求", "none"],
    ["STORAGE_ERROR", "", "本地空间", "none"],
    ["PROVIDER_ERROR", "错误在第 401 行，端口 504", "运行出错", "retry"],
    ["PROVIDER_ERROR", "上游返回错误 4010", "运行出错", "retry"],
  ] as const)("%s %s", (code, detail, keyword, action) => {
    const failure = runFailure(code, detail, 12);
    const zh = describeRunFailure(failure, "zh-CN");
    const ja = describeRunFailure(failure, "ja-JP");
    expect(zh.title).toContain(keyword);
    expect(zh.action).toBe(action);
    expect(ja.title).not.toBe(zh.title);
    expect(ja.action).toBe(action);
  });

  it("写入前清除密钥、授权头和查询凭据，限制原文长度", () => {
    const detail = "上游返回错误 403：sk-proj-private_key Bearer abc.def-123== https://a/?key=secret1&token=secret2&api_key=secret3&access_token=secret4&model=test " + "长".repeat(1000);
    const failure = runFailure("PROVIDER_ERROR", detail, 23);
    expect(failure).toMatchObject({ at: 23, code: "PROVIDER_ERROR" });
    expect(failure.detail).toContain("model=test");
    expect(failure.detail).not.toMatch(/private|abc|secret/);
    expect(failure.detail!.length).toBeLessThanOrEqual(512);
  });
});
