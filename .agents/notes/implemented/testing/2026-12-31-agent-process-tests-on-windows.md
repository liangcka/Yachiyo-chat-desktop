# 进程与运行测试在 Windows 上执行

## Status

implemented

## Problem

`agent_scenarios`、`command_lifecycle`、`context_budget`、`process`、`supplement`、`run_changes` 六个集成测试整份标了 `#![cfg(unix)]`。桌面版主要运行在 Windows，而命令执行、子进程清理、改动账本恰好是平台差异最大的部分；在 Windows 上执行 `cargo test` 时这 32 项显示为 0 项，容易误以为已经覆盖。

## Decision

- 去掉整份文件的平台限制。`tests/support/mod.rs` 提供两个平台各自的命令写法：`shell(unix, windows)`、启动并等待后台子进程、读取 pid 与判断进程是否存活。断言不按平台区分。
- Windows 的后台子进程用 `Start-Process -NoNewWindow` 启动。在编写测试的机器上，由测试程序经 PowerShell 以 `-WindowStyle Hidden` 启动会停住十几秒而超时，同样的命令由 Node 启动只要 0.7 秒。那台机器装有安全软件，推测是它拦下了未签名程序拉起的隐藏窗口，没有进一步证实。

## Consequences

- 移植后发现两处真实问题，均已修复：保留过的文件仍被当成待处理，会被“撤销全部待处理”一并撤销；`powershell -ExecutionPolicy Bypass -File test.ps1` 没有被识别为验证命令，运行结束时会误报“未运行验证命令”。

## Verification

- 在 Windows 上单独运行这六个文件，32 项全部通过。
