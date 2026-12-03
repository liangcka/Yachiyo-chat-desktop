import { describe, expect, it, vi } from "vitest";
import {
  deleteMcpServer,
  getMcpServerStatus,
  listMcpServers,
  listMcpServerStatuses,
  MCP_PRESETS,
  type McpServerConfig,
  type McpServerStatus,
  parseMcpToolName,
  reconnectMcpServer,
  refreshMcpServerTools,
  saveMcpServer,
  testMcpServer,
  toggleMcpServer,
} from "./mcp-manager";

describe("mcp-manager service", () => {
  it("parseMcpToolName 准确解析普通工具与 MCP 工具", () => {
    expect(parseMcpToolName("read_file")).toEqual({ isMcp: false });
    expect(parseMcpToolName("run_command")).toEqual({ isMcp: false });

    const mcpParsed = parseMcpToolName("mcp__sqlite__query");
    expect(mcpParsed.isMcp).toBe(true);
    expect(mcpParsed.serverId).toBe("sqlite");
    expect(mcpParsed.originalToolName).toBe("query");

    const multiUnderscore = parseMcpToolName("mcp__github__create_issue");
    expect(multiUnderscore.isMcp).toBe(true);
    expect(multiUnderscore.serverId).toBe("github");
    expect(multiUnderscore.originalToolName).toBe("create_issue");
  });

  it("MCP_PRESETS 包含常见数据库与开发者工具且配置完整", () => {
    expect(MCP_PRESETS.length).toBeGreaterThanOrEqual(4);
    const sqlite = MCP_PRESETS.find((p) => p.id === "sqlite");
    expect(sqlite).toBeDefined();
    expect(sqlite?.config.transport.type).toBe("stdio");

    const sse = MCP_PRESETS.find((p) => p.id === "remote_sse");
    expect(sse).toBeDefined();
    expect(sse?.config.transport.type).toBe("sse");

    const streamableHttp = MCP_PRESETS.find((p) => p.id === "remote_http");
    expect(streamableHttp).toBeDefined();
    expect(streamableHttp?.config.transport.type).toBe("streamable_http");
  });

  it("在 Web fallback 环境下通过 HTTP API 正确调用接口", async () => {
    const mockServers: McpServerConfig[] = [
      {
        id: "test",
        name: "Test Server",
        enabled: true,
        transport: { type: "stdio", command: "node", args: ["server.js"] },
      },
    ];
    const mockStatus: McpServerStatus = {
      config: mockServers[0]!,
      state: "connected",
      is_online: true,
      tool_count: 1,
      tools: [{ name: "ping", inputSchema: {} }],
      last_error: null,
      stderr_logs: ["boot ok"],
      reconnect_attempts: 0,
      last_connected_at: 1700000000000,
    };

    globalThis.fetch = vi.fn().mockImplementation((url: string, init?: RequestInit) => {
      if (url.endsWith("/api/mcp/statuses")) {
        return Promise.resolve({
          ok: true,
          json: () => Promise.resolve({ statuses: [mockStatus] }),
        });
      }
      if (url.endsWith("/api/mcp/servers/test/status")) {
        return Promise.resolve({
          ok: true,
          json: () => Promise.resolve({ status: mockStatus }),
        });
      }
      if (url.endsWith("/api/mcp/servers/test/reconnect")) {
        return Promise.resolve({
          ok: true,
          json: () => Promise.resolve({ success: true, status: mockStatus }),
        });
      }
      if (url.endsWith("/api/mcp/servers/test/refresh-tools")) {
        return Promise.resolve({
          ok: true,
          json: () => Promise.resolve({ success: true, status: mockStatus }),
        });
      }
      if (url.includes("/api/mcp/servers") && (!init || init.method === "GET")) {
        return Promise.resolve({
          ok: true,
          json: () => Promise.resolve({ servers: mockServers }),
        });
      }
      if (url.includes("/api/mcp/servers") && init?.method === "POST") {
        return Promise.resolve({
          ok: true,
          json: () => Promise.resolve({ success: true }),
        });
      }
      if (url.includes("/api/mcp/test") && init?.method === "POST") {
        return Promise.resolve({
          ok: true,
          json: () => Promise.resolve({ success: true, tools: [{ name: "ping", inputSchema: {} }] }),
        });
      }
      return Promise.resolve({
        ok: true,
        json: () => Promise.resolve({ success: true }),
      });
    }) as unknown as typeof fetch;

    const list = await listMcpServers();
    expect(list).toHaveLength(1);
    expect(list[0]?.id).toBe("test");

    const statuses = await listMcpServerStatuses();
    expect(statuses).toHaveLength(1);
    expect(statuses[0]?.state).toBe("connected");
    expect(statuses[0]?.stderr_logs).toEqual(["boot ok"]);

    const singleStatus = await getMcpServerStatus("test");
    expect(singleStatus?.tool_count).toBe(1);

    const reconnected = await reconnectMcpServer("test");
    expect(reconnected.success).toBe(true);
    expect(reconnected.status?.state).toBe("connected");

    const refreshed = await refreshMcpServerTools("test");
    expect(refreshed.success).toBe(true);
    expect(refreshed.status?.tools).toHaveLength(1);

    const saved = await saveMcpServer(mockServers[0]!);
    expect(saved).toBe(true);

    const testRes = await testMcpServer(mockServers[0]!);
    expect(testRes.success).toBe(true);
    expect(testRes.tools).toHaveLength(1);

    const toggled = await toggleMcpServer("test", false);
    expect(toggled).toBe(true);

    const deleted = await deleteMcpServer("test");
    expect(deleted).toBe(true);
  });
});
