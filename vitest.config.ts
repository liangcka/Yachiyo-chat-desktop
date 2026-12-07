import react from "@vitejs/plugin-react";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

function isUncWorkspace(): boolean {
  if (process.env.YACHIYO_VITEST_ROOT) {
    return true;
  }
  if (process.platform !== "win32") {
    return false;
  }
  try {
    return fs.realpathSync.native(process.cwd()).startsWith("\\\\");
  } catch {
    return false;
  }
}

function resolveFromConfigDir(relativePath: string): string {
  const targetUrl = new URL(relativePath, import.meta.url);
  try {
    return fileURLToPath(targetUrl);
  } catch {
    // Vite runner 在 Windows UNC 路径下会将 \\host\share 编码为无 hostname 的 file:///host/share URL
    if (process.platform === "win32" && targetUrl.protocol === "file:" && !targetUrl.hostname) {
      return `\\\\${decodeURIComponent(targetUrl.pathname).replace(/^\/+/, "").replace(/\//g, "\\")}`;
    }
    return path.resolve(process.cwd(), relativePath);
  }
}

export default defineConfig({
  plugins: [react()],
  resolve: {
    preserveSymlinks: isUncWorkspace(),
    alias: {
      "virtual:pwa-register/react": resolveFromConfigDir("./src/test/pwa-register-stub.ts"),
    },
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    setupFiles: ["./src/test/setup.ts"],
  },
});
