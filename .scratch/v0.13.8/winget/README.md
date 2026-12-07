# WinGet 首次上架 manifest 草稿

当前草稿指向已发布的 0.13.7；`winget validate --manifest .scratch\v0.13.8\winget` 已通过。

## 现状

- `Aafff623.Pane` 仍不在 `microsoft/winget-pkgs`。
- 首次 manifest PR：`microsoft/winget-pkgs#463652`，当前指向 0.13.2，`mergeable=true`、`mergeable_state=blocked`，等待 moderator。
- 首次 PR 合并前，Release workflow 的 winget job 会检测 404 并跳过，不再产生无意义的失败。

## Owner 授权后的更新步骤

1. 在 `Aafff623/winget-pkgs` fork 的 PR 分支（`add-aafff623-pane-0.11.1-20261028`）更新三个文件：
   - `Aafff623.Pane.yaml`：`PackageVersion`
   - `Aafff623.Pane.installer.yaml`：`PackageVersion`、`ReleaseDate`、`DisplayVersion`、`InstallerUrl`、`InstallerSha256`
   - `Aafff623.Pane.locale.en-US.yaml`：`PackageVersion`、`ReleaseNotes`、`ReleaseNotesUrl`
2. 安装器 URL 与 SHA-256 必须来自正式 Release 资产；不要使用本地构建。
3. 提交前运行 `winget validate --manifest <目录>`。
4. push 到 fork 后，PR #463652 会自动更新；在 PR 留言请 moderator 审核。

## v0.13.8 发布后

把三个文件里的 `0.13.7` 全部替换为 `0.13.8`，更新：

- `InstallerUrl`：`https://github.com/Aafff623/pane/releases/download/v0.13.8/Pane_0.13.8_x64-setup.exe`
- `InstallerSha256`：v0.13.8 Release 资产的 SHA-256
- `ReleaseDate`：v0.13.8 发布日期
- `ReleaseNotes` / `ReleaseNotesUrl`：v0.13.8 的 CHANGELOG 主题和 tag

再运行一次 `winget validate`，然后按上面的步骤更新 PR。
