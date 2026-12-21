# WSL 开关实机验证（2026-12-08）

## 环境

- Windows，WSL2；本机只有 `docker-desktop` 内部发行版，没有 Ubuntu 等用户发行版。
- 正式版 v0.13.7 已临时退出，避免旧代码默认 `both` 干扰测量；v0.13.8 调试版 `pane.exe` 运行。
- `docker-desktop` 初始为 `Stopped`，`wsl --list --running` 为空。

## 关闭 WSL

1. 设置 → 常规 → 用量与显示 → WSL 用量统计，保持关闭；`config.json` 的 `wslMode` 为 `off`。
2. 关闭状态下触发两次 `fetch_spend`：日志显示 `spend: scan starting` / `8 providers`。
3. 每次扫描后 `wsl --list --running` 为空，`docker-desktop` 仍为 `Stopped`。
4. 重启调试版后 `wslMode` 仍为 `off`；启动扫描完成后 `docker-desktop` 仍为 `Stopped`。

旧版默认 `both` 会执行 `wsl.exe -d docker-desktop -- printenv HOME`，足以把该发行版启动；本次关闭状态下它始终保持停止，说明没有执行按发行版启动命令。

## 开启 WSL

1. 打开 WSL 用量统计，`config.json` 变为 `wslMode: "running"`。
2. 触发扫描；`docker-desktop` 仍为 `Stopped`，运行列表为空。内部发行版被过滤，未执行 `printenv`。
3. 随后关闭开关，`wslMode` 回到 `off`。

本机没有真实用户发行版，因此“运行中的发行版日志被统计”未实机验收；只验证了开启状态不会枚举/启动停止的内部发行版。需要在有 Ubuntu 等发行版的机器上补一次。

## 限制

- 无法在扫描瞬间停止一个运行中的用户发行版来验证竞态；代码在检查与访问之间仍有 Windows 可能短暂唤醒的窗口，设置说明已明确。
- 未做 `wsl --shutdown`；只对无 Docker 任务的 `docker-desktop` 执行过一次 `wsl --terminate` 以清理测试前置状态。
