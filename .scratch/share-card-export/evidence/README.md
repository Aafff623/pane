# #106 分享卡视觉证据

这些图由真实的 `renderShareCardHtml` + `renderSnapshot` 管线在 Chrome 159
（headless，CDP）中渲染并导出，**使用演示数据（不是用户真实账本）**；导出路径与
应用内「保存 PNG」相同（2x 画布，卡片宽度 420px，输出 920px 宽 PNG）。

| 文件 | 主题 | 导出尺寸 |
|---|---|---|
| `cream.png` | 奶油白 | 920×2266 |
| `wrapped.png` | Wrapped 扁平 | 920×2438 |
| `neon.png` | 荧光紫黑 | 920×2110 |
| `receipt.png` | 像素纸质小票 | 920×2076 |
| `activity.png` | Activity 环形 | 920×1762 |
| `minimax.png` | MiniMax 橙黑 | 920×2084 |
| `editorial.png` | 彩色编辑式 | 920×2054 |
| `studio-receipt-dialog.png` | 真实应用内预览对话框（420×720 @2x，mock Tauri IPC） | 840×1440 |

- `render-report.json`：七套主题的导出尺寸、卡片高度与溢出检查；长模型名 / 空区间 /
  不可用状态在七套主题下均无水平溢出。
- `studio-report.json`：真实应用（mock IPC）中入口 → 5 个范围 + 7 套风格 → 预览 →
  复制 / 保存 → 复制失败回退 → Esc 关闭并归还焦点的实测记录。复制与保存使用同一份
  316412 字节的 PNG base64；失败时提示原因并聚焦「保存 PNG」。

## 像素小票字体许可

- 字体：Fusion Pixel Font 12px proportional `zh_hans`
  （`fusion-pixel-12px-proportional-zh_hans.otf.woff2`，版本 `2026.11.10`）
- 来源：<https://github.com/TakWolf/fusion-pixel-font/releases/tag/2026.11.10>
- 许可：SIL Open Font License 1.1（上游同时提供 MIT；字体随 OFL 分发）
- 仓库内位置：`src/assets/fonts/fusion-pixel-12px-zh_hans.woff2`，
  许可全文 `src/assets/fonts/Fusion-Pixel-OFL.txt`
- 导出时以 `@font-face` + data URI 内嵌，SVG/PNG 自包含；`闪电说` 等中文在
  `receipt.png` 中按像素字体渲染。

## 未在此环境验证

- Windows Tauri/WebView2 实机 100% / 125% 缩放下复制与保存的目检（本机未构建/启动
  Rust 端，预览与 IPC 用 Chrome + mock `__TAURI_INTERNALS__` 验证）。
- owner 对七套主题与像素纸票质感的最终目检。
