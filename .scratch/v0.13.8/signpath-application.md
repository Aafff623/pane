# SignPath Foundation 申请材料（草稿）

## 结论

Pane 符合免费 OSS 签名的主要条件（MIT、公开仓库、持续发布、有文档和卸载），但有一个需要先决策的许可风险和三件待补材料。

**许可风险：GSAP。** `package.json` 使用 `gsap@3.15.0`，其许可是 `Standard 'no charge' license`，不是 OSI 批准许可；GSAP 还在启动动画、皮肤过渡和主题切换中使用。SignPath 要求所有组件使用 OSI 批准、无商业双授权的许可，这一条可能直接导致申请被拒。三个选项：

1. 向 SignPath 说明 GSAP 3.x 已无付费/商业双授权，请其确认是否接受（不保证通过）。
2. 用 Web Animations API / CSS 替换 GSAP 的四处用法（`comicStartup.ts`、`main.ts` 启动动画、`skinTransition.ts`、`themeStartup.ts`），工作量和视觉回归都不小。
3. 放弃免费方案，走 Certum 开源云签名（€49/年）或其他商业证书。

在 Owner 决定前，不提交申请。

1. 在 README/官网加入 SignPath 要求的 Code signing policy 段。
2. 确认 GitHub 账号开启 MFA，并指定 Authors / Reviewers / Approvers（单人项目由 Owner 兼任）。
3. 确认仓库内没有专有组件；皮肤、字体、图标等第三方资产必须能追溯到 OSI/OFL 许可。

## 资格对照

| 条件 | Pane 现状 | 动作 |
| --- | --- | --- |
| OSI 许可、无商业双授权 | MIT | 保持 |
| 无专有组件 | 代码 MIT；Phosphor 图标 MIT；Geist 字体 OFL；皮肤为自制 PNG；**GSAP 为非 OSI 的 no-charge 许可** | 先解决 GSAP 许可或改走付费签名 |
| 持续维护 | v0.13.7 已发布 | 保持 |
| 已发布 | GitHub Releases + Gitee 镜像 | 提供 latest release 链接 |
| 有文档 | README、官网、隐私政策 | 补 Code signing policy |
| 隐私政策 | `docs/privacy.md` | 提供链接 |
| 可卸载 | NSIS 卸载项 `Pane-Aafff623` | 保持 |
| 可验证构建 | tag 触发的 GitHub Actions，lockfile 已提交 | 申请时说明构建命令 |
| 元数据一致 | 安装器 ProductName/FileVersion 与版本一致 | 每次 release 校验 |
| MFA | 待 Owner 确认 | 开启 GitHub 2FA |
| 角色 | 待 Owner 指定 | 至少列出 Approver |
| 每次 release 人工批准 | SignPath 固定流程 | 接受 |

## 需要加到仓库/官网的文案

```md
## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- Committers and reviewers: [Aafff623](https://github.com/Aafff623)
- Approvers: [Aafff623](https://github.com/Aafff623)
- Privacy policy: [docs/privacy.md](docs/privacy.md)
```

若官网有独立下载页，同一段必须出现在下载页或页脚链接。

## 申请表草稿（英文）

> Pane is a local-first desktop dashboard for AI subscription quotas and token spend, built with Tauri, Rust and TypeScript. Windows is the primary platform; macOS and Linux are preview builds.
>
> Repository: https://github.com/Aafff623/pane
> License: MIT
> Latest release: https://github.com/Aafff623/pane/releases/latest
> Download page: https://github.com/Aafff623/pane#install
> Privacy policy: https://github.com/Aafff623/pane/blob/main/docs/privacy.md
> Build: GitHub Actions, tag-triggered `pnpm exec tauri build --bundles nsis` from the tagged commit; `pnpm-lock.yaml` and `Cargo.lock` are committed.
> Artifact to sign: Windows NSIS installer `Pane_<version>_x64-setup.exe`.
> Why signing: the unsigned installer triggers SmartScreen and at least one consumer AV heuristic; users cannot verify the publisher.
> Team: Aafff623 is the author, reviewer and release approver; GitHub 2FA is enabled.

## CI 集成方案

SignPath 的每次签名都需要人工批准，不能直接塞进 Tauri 的同步 `signCommand`。Release workflow 改为两阶段：

1. `build`：生成未签名 NSIS 安装器，上传 artifact；不再直接生成 `latest.json`。
2. `sign`：调用 `signpath/github-action-submit-signing-request`，等待 Owner 在 SignPath 批准，下载签名后的安装器。
3. `publish`：对签名后的安装器运行 `pnpm exec tauri signer sign <installer>` 重新生成 updater `.sig`，用新 SHA-256 生成 `latest.json`，再创建 GitHub Release。

需要的仓库 secrets：

- `SIGNPATH_API_TOKEN`
- `SIGNPATH_ORGANIZATION_ID`

需要在 SignPath 项目里配置：

- Artifact configuration：NSIS installer（后续可扩展内层 `pane.exe`）。
- Signing policy：manual approval，Approver 为 Owner。
- Origin verification：仅接受 `Aafff623/pane` 的 GitHub Actions artifact。

风险：

- 人工审批超时会让 release job 失败；审批窗口需在 SignPath 设置，超时后手动重跑。
- 签名会改变安装器字节，现有 minisign `.sig` 和 `latest.json` 必须重算，不能沿用构建阶段的文件。
- SignPath Foundation 是证书主体，发布者显示为基金会；这是免费方案的既定条件。

## 暂不做

- 不购买 Certum/Azure 证书。
- 不在申请通过前修改 release workflow。
- 不把 API token 写入仓库或日志。
