# 卡巴斯基告警证据（2026-12-07）

## 已核查对象

| 对象 | SHA-256 | 签名 |
| --- | --- | --- |
| `Pane_0.13.7_x64-setup.exe`（GitHub Release 原文件） | `11858989c294a9ab24357624a46beb3415d6b51311e89c570c6e415d1d39886d` | NotSigned |
| 解包后的 `pane.exe`（38,175,744 B） | `EAF02199815BD627B6C8EA1F39302DA3C43B3B5EBF3C55CC05EBD5CAD607FBC5` | NotSigned |

安装器字节数与 GitHub Release digest 一致；内层 exe 由 7-Zip 从该安装器解出，未运行安装器。

## 公开情报查询

| 平台 | 安装器 | 内层 `pane.exe` |
| --- | --- | --- |
| [VirusTotal](https://www.virustotal.com/gui/file/11858989c294a9ab24357624a46beb3415d6b51311e89c570c6e415d1d39886d) | `Item not found`（未收录） | `Item not found`（未收录） |
| [Kaspersky OpenTIP](https://opentip.kaspersky.com/11858989c294a9ab24357624a46beb3415d6b51311e89c570c6e415d1d39886d/results) | `No search results` | `No search results` |

截图见 `evidence/`。

## 结论

公开情报库没有这两个文件的样本，因此无法从公开结果复现 `Trojan.Win32.Wofith.rge`。这不能证明是误报，也不能证明文件被感染；只能说明卡巴斯基的告警来自本地扫描或尚未共享的样本。

## 需要 Owner 提供

1. 卡巴斯基告警截图或导出报告，需包含检测对象完整路径（安装器还是 `%LocalAppData%\Pane-Aafff623\pane.exe`）。
2. 检测名称、数据库版本、扫描时间、Kaspersky 产品版本。
3. 如果卡巴斯基提供了“发送到 Kaspersky”或隔离区文件，导出对应样本哈希。

拿到对象路径后，按对应哈希重新查询 OpenTIP/VT；若仍未收录，再考虑：

- 授权把样本上传到 VirusTotal（会上传并分享给安全厂商，需 Owner 明确同意）。
- 通过 Kaspersky OpenTIP 的 false positive 渠道提交，附 SHA-256、版本和复现说明。

在取得原始检测记录前，不认定误报，不建议关闭或排除杀毒软件。
