# Windows 发布与签名审计（2026-12-07）

Refs v0.13.8 release hardening. 本文件记录 v0.13.7 安装包的供应链证据、WinGet 首次上架状态和低成本代码签名选项。未完成的验证明确标为待确认，不把推测写成结论。

## v0.13.7 安装包

| 项目 | 结果 |
| --- | --- |
| 资产 | `Pane_0.13.7_x64-setup.exe` |
| 字节数 | 9,551,623 |
| SHA-256 | `11858989c294a9ab24357624a46beb3415d6b51311e89c570c6e415d1d39886d` |
| GitHub Release digest | `sha256:11858989c294a9ab24357624a46beb3415d6b51311e89c570c6e415d1d39886d`（一致） |
| Authenticode | `NotSigned` |
| 文件版本 | `0.13.7` |

下载文件与 GitHub Release 记录的摘要一致，说明拿到的是官方发布资产，不是被中间篡改的副本。Release 由 tag 触发的 GitHub Actions 构建并上传；`pnpm-lock.yaml` 与 `Cargo.lock` 均已提交，构建输入可从 tag 复现。仓库没有 Authenticode 证书配置，CI 只签 Tauri updater 产物（minisign），因此 Windows 安装器和主程序目前都是未签名状态。

## 卡巴斯基告警

用户报告 `Trojan.Win32.Wofith.rge`。本次核查能确认的只有：

- 官方安装包完整、摘要与 Release 记录一致，且来自 CI 构建。
- 安装包和内层 `pane.exe`（`EAF02199815BD627B6C8EA1F39302DA3C43B3B5EBF3C55CC05EBD5CAD607FBC5`）都未做 Authenticode 签名。
- 本机没有安装卡巴斯基产品，无法复现该告警。
- VirusTotal 对安装器和内层 exe 都显示 `Item not found`（未收录）；Kaspersky OpenTIP 对两者都返回 `No search results`；本机 Microsoft Defender 扫描被跳过。截图和查询记录见 `.scratch/v0.13.8/kaspersky-evidence.md`。

现有证据不足以认定这是误报，也不足以认定安装包被感染。公开情报库没有样本，说明告警来自本地扫描或尚未共享的样本。下一步需要拿到卡巴斯基的检测对象（安装器本身还是解包后的 `pane.exe`）、检测版本和完整路径，再按对应哈希查询 VirusTotal / OpenTIP。不得建议用户关闭杀毒软件。

## 低成本签名方案

| 方案 | 成本 | 适用性 |
| --- | --- | --- |
| [SignPath Foundation](https://signpath.org/terms) | 免费 | MIT 许可、公开仓库、持续维护、已有发布物，符合条件；证书主体显示为 SignPath Foundation，每次发布需要项目方批准。以基金会最新条款为准。 |
| [Certum Open Source Code Signing in the Cloud](https://shop.certum.eu/code-signing.html) | €49/年（2026-12 商店页） | 需要开源项目证明；云 HSM 可直接接 CI，证书主体是项目方。 |
| [Azure Artifact Signing](https://azure.microsoft.com/en-us/products/artifact-signing)（原 Trusted Signing） | $9.99/月，5,000 次签名（官网 2026-12 定价） | 需支持地区的组织或个人身份；个人开发者目前仅部分国家可用。中国主体大概率不适用，申请前先核对 onboarding 国家列表。 |
| Certum Standard / EV Cloud | €209 / €379 起 | 非开源或需要 EV 信誉时使用；EV 仍需信誉积累，不能保证所有杀软立刻放行。 |

建议顺序：先申请 SignPath Foundation（零成本、供应链证据最强）；同时准备 Certum 开源云签名作为兜底，避免申请周期阻塞发布。签名接入 Tauri 的 `bundle.windows.signCommand`，并在 CI 中对最终安装器做签名后校验。

## WinGet

- `Aafff623.Pane` 目前不在 `microsoft/winget-pkgs`，本机 `winget search` 无结果。
- 首次 manifest PR [microsoft/winget-pkgs#463652](https://github.com/microsoft/winget-pkgs/pull/463652) 仍为 OPEN，`mergeable=true`、`mergeable_state=blocked`，等待 moderator 审核；PR 当前指向 0.13.2。
- `winget-releaser` 只能更新已存在的 package，因此 package 合并前每个 Release 的 winget job 都会失败。本次在 `winget.yml` 增加 package 存在性检查：404 时输出明确警告并跳过，鉴权/API 错误仍然让 job 失败。
- 首次上架后，Release workflow 的自动更新链路即可工作。把 PR #463652 更新到最新稳定版并请求审核属于对外操作，需 Owner 明确授权。
