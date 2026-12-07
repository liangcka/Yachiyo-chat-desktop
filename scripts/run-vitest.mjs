import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SOURCE_DIRS = ["src", "functions", "functions-tests", "scripts", "public"];

function isUncRepo() {
  if (process.platform !== "win32" || process.env.YACHIYO_VITEST_DIRECT === "1") {
    return false;
  }
  try {
    return fs.realpathSync.native(REPO_ROOT).startsWith("\\\\");
  } catch {
    return false;
  }
}

function runRobocopy(sourceDir, targetDir, extraArgs = []) {
  const result = spawnSync(
    "robocopy",
    [sourceDir, targetDir, "/MIR", "/MT:16", ...extraArgs, "/NFL", "/NDL", "/NJH", "/NJS", "/NC", "/NS", "/NP"],
    { stdio: "inherit" },
  );
  if (result.error) {
    throw result.error;
  }
  // Robocopy 退出码 0-7 均表示成功复制或无变更，>=8 才表示错误
  if ((result.status ?? 16) >= 8) {
    throw new Error(`robocopy 同步失败 (${sourceDir} -> ${targetDir})，退出码: ${result.status}`);
  }
}

function computeLockHash() {
  const hash = crypto.createHash("sha256");
  for (const name of ["package-lock.json", "package.json"]) {
    const filePath = path.join(REPO_ROOT, name);
    if (fs.existsSync(filePath)) {
      hash.update(name);
      hash.update(fs.readFileSync(filePath));
    }
  }
  return hash.digest("hex");
}

function syncNodeModulesCache(cacheRoot) {
  const dstNm = path.join(cacheRoot, "node_modules");
  const stampFile = path.join(cacheRoot, ".lock-hash");
  const lockHash = computeLockHash();
  const vitestEntry = path.join(dstNm, "vitest", "vitest.mjs");
  const currentStamp = fs.existsSync(stampFile) ? fs.readFileSync(stampFile, "utf8").trim() : "";

  if (currentStamp === lockHash && fs.existsSync(vitestEntry)) {
    return;
  }

  runRobocopy(path.join(REPO_ROOT, "node_modules"), dstNm, ["/XD", ".vite", ".cache"]);
  fs.writeFileSync(stampFile, lockHash, "utf8");
}

function removeReparsePointIfPresent(targetDir) {
  if (!fs.existsSync(targetDir)) {
    return;
  }
  if (fs.lstatSync(targetDir).isSymbolicLink()) {
    fs.rmdirSync(targetDir);
  }
}

function syncWorkspaceSources(cacheRoot) {
  for (const dirName of SOURCE_DIRS) {
    const srcDir = path.join(REPO_ROOT, dirName);
    const dstDir = path.join(cacheRoot, dirName);
    removeReparsePointIfPresent(dstDir);
    if (fs.existsSync(srcDir)) {
      runRobocopy(srcDir, dstDir);
    }
  }

  for (const entry of fs.readdirSync(REPO_ROOT, { withFileTypes: true })) {
    if (!entry.isFile()) {
      continue;
    }
    const srcFile = path.join(REPO_ROOT, entry.name);
    const dstFile = path.join(cacheRoot, entry.name);
    const srcStat = fs.statSync(srcFile);
    if (fs.existsSync(dstFile)) {
      const dstStat = fs.statSync(dstFile);
      if (dstStat.size === srcStat.size && Math.abs(dstStat.mtimeMs - srcStat.mtimeMs) < 1000) {
        continue;
      }
    }
    fs.copyFileSync(srcFile, dstFile);
  }
}

function runVitest() {
  const args = process.argv.slice(2);
  if (!isUncRepo()) {
    const localVitest = path.join(REPO_ROOT, "node_modules", "vitest", "vitest.mjs");
    const direct = spawnSync(process.execPath, [localVitest, ...args], {
      cwd: REPO_ROOT,
      stdio: "inherit",
    });
    if (direct.error) {
      throw direct.error;
    }
    process.exit(direct.status ?? 1);
  }

  const cacheRoot = path.join(process.env.LOCALAPPDATA || os.tmpdir(), "yachiyo-vitest-cache");
  fs.mkdirSync(cacheRoot, { recursive: true });
  syncNodeModulesCache(cacheRoot);
  syncWorkspaceSources(cacheRoot);

  const cachedVitest = path.join(cacheRoot, "node_modules", "vitest", "vitest.mjs");
  const result = spawnSync(process.execPath, [cachedVitest, ...args], {
    cwd: cacheRoot,
    stdio: "inherit",
    env: {
      ...process.env,
      YACHIYO_VITEST_ROOT: cacheRoot,
    },
  });
  if (result.error) {
    throw result.error;
  }
  process.exit(result.status ?? 1);
}

runVitest();
