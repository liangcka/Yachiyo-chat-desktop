import react from "@vitejs/plugin-react";
import { build as esbuild } from "esbuild";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import { VitePWA } from "vite-plugin-pwa";

const ROOT_DIR = path.dirname(fileURLToPath(import.meta.url));

function artifactSandboxAssetsPlugin(): Plugin {
  const buildEntry = async (entryRelative: string, minify: boolean): Promise<string> => {
    const result = await esbuild({
      entryPoints: [path.resolve(ROOT_DIR, entryRelative)],
      bundle: true,
      write: false,
      format: "iife",
      platform: "browser",
      target: ["es2020"],
      minify,
      define: {
        "process.env.NODE_ENV": '"production"',
      },
    });
    const out = result.outputFiles?.[0]?.text;
    if (!out) {
      throw new Error(`沙箱运行时打包失败: ${entryRelative}`);
    }
    return out;
  };

  let cachedReactRuntime: string | undefined;
  let cachedMermaid: string | undefined;

  const getAssetSource = async (assetName: string, isProd: boolean): Promise<string | undefined> => {
    if (assetName === "bootstrap.js") {
      return await buildEntry("src/features/artifacts/sandbox-bootstrap.ts", isProd);
    }
    if (assetName === "react-runtime.js") {
      if (!cachedReactRuntime) {
        cachedReactRuntime = await buildEntry("src/features/artifacts/sandbox-react-entry.ts", isProd);
      }
      return cachedReactRuntime;
    }
    if (assetName === "mermaid.min.js") {
      if (!cachedMermaid) {
        const mermaidPath = path.resolve(ROOT_DIR, "node_modules/mermaid/dist/mermaid.min.js");
        cachedMermaid = fs.readFileSync(mermaidPath, "utf8");
      }
      return cachedMermaid;
    }
    return undefined;
  };

  return {
    name: "yachiyo-artifact-sandbox-assets",
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const urlPath = req.url?.split("?")[0];
        if (!urlPath?.startsWith("/assets/sandbox/")) {
          next();
          return;
        }
        const assetName = urlPath.slice("/assets/sandbox/".length);
        try {
          const source = await getAssetSource(assetName, false);
          if (!source) {
            next();
            return;
          }
          res.statusCode = 200;
          res.setHeader("Content-Type", "application/javascript; charset=utf-8");
          res.setHeader("Cache-Control", "no-store");
          res.end(source);
        } catch (err) {
          next(err);
        }
      });
    },
    async generateBundle() {
      for (const assetName of ["bootstrap.js", "react-runtime.js", "mermaid.min.js"]) {
        const source = await getAssetSource(assetName, true);
        if (source) {
          this.emitFile({
            type: "asset",
            fileName: `assets/sandbox/${assetName}`,
            source,
          });
        }
      }
    },
  };
}

export default defineConfig({
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
    proxy: {
      "/api": {
        target: "http://127.0.0.1:28888",
        changeOrigin: true,
      },
    },
  },
  build: {
    emptyOutDir: true,
    rollupOptions: {
      input: {
        main: path.resolve(ROOT_DIR, "index.html"),
        quickEntry: path.resolve(ROOT_DIR, "quick-entry.html"),
      },
      output: {
        chunkFileNames: (chunkInfo) => {
          if (chunkInfo.moduleIds.some((id) => id.includes("monaco-editor"))) {
            return "assets/monaco/[name]-[hash].js";
          }
          return "assets/[name]-[hash].js";
        },
      },
    },
  },
  plugins: [
    artifactSandboxAssetsPlugin(),
    react(),
    VitePWA({
      registerType: "prompt",
      strategies: "generateSW",
      includeAssets: [
        "yachiyo-mark.svg",
        "yachiyo-192.png",
        "yachiyo-512.png",
        "apple-touch-icon.png",
      ],
      manifest: {
        name: "Yachiyo Chat",
        short_name: "Yachiyo",
        description: "月见八千代的桌面对话、代码编辑与项目工作区。",
        lang: "zh-CN",
        id: "/",
        start_url: "/",
        scope: "/",
        display: "standalone",
        orientation: "any",
        background_color: "#07102d",
        theme_color: "#142d67",
        icons: [
          {
            src: "/yachiyo-192.png",
            sizes: "192x192",
            type: "image/png",
            purpose: "any",
          },
          {
            src: "/yachiyo-512.png",
            sizes: "512x512",
            type: "image/png",
            purpose: "any",
          },
          {
            src: "/yachiyo-mark.svg",
            sizes: "any",
            type: "image/svg+xml",
            purpose: "any",
          },
        ],
      },
      workbox: {
        cleanupOutdatedCaches: true,
        navigateFallback: "/index.html",
        navigateFallbackDenylist: [/^\/api\//],
        // Monaco 编辑器核心与 80+ 语言包按需动态加载，从 SW 预缓存排除以避免首屏膨胀；
        // 余额小鲸鱼脚本约 1MB、沙箱离线运行时按需加载，同样排除
        globIgnores: ["**/*worker*.js", "**/editor.api*.js", "**/monaco/**", "**/whale-widget*.js", "**/sandbox/**"],
        runtimeCaching: [
          {
            urlPattern: /\/assets\/sandbox\/.*\.js$/,
            handler: "CacheFirst",
            options: {
              cacheName: "sandbox-assets-cache",
              expiration: {
                maxEntries: 16,
                maxAgeSeconds: 30 * 24 * 60 * 60,
              },
              cacheableResponse: {
                statuses: [0, 200],
              },
            },
          },
          {
            urlPattern: /\/assets\/monaco\/.*\.js$/,
            handler: "CacheFirst",
            options: {
              cacheName: "monaco-assets-cache",
              expiration: {
                maxEntries: 120,
                maxAgeSeconds: 30 * 24 * 60 * 60,
              },
              cacheableResponse: {
                statuses: [0, 200],
              },
            },
          },
        ],
      },
    }),
  ],
});
