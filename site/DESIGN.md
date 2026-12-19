# Pane 落地页设计规范

适用于 `site/` 下的营销页面：首页、`/demo/`、`/privacy/`、`/terms/`，中英两套路由。

**不适用于**桌面应用面板和设置界面——那是 [`docs/desktop-ui-conventions.md`](../docs/desktop-ui-conventions.md)。两套界面服务不同场景：这里第一屏先建立「真实桌面工具」的可信感，面板那边一屏装几十个服务商的数据。

## 一、设计方向

**工程规格表的纸面感。** 不画氛围插画、不做玻璃拟态、不堆渐变光斑。首屏由暖纸底、Geist 大字、真实 Pane 深色面板截图（按语言分别生成，2× 清晰度）和四格硬数据组成；整页像一份本地优先工具的规格页：细分隔线、小号等宽索引（folio）、真实产品前端、可核实的边界说明。

从参考站只留有用的部分：`note.tomato.loan` 的「大标题 + 真实产品界面 + 一处强调词」，`island.nodelane.net` 的强收口 CTA；不复制它们的动漫插画、蓝紫渐变卡、玻璃胶囊导航与巨型页脚字标。

## 二、品牌资产（锁定）

- 名称 `Pane` 与 `public/pane-logo.png`（蓝黑仪表盘图标）。
- 产品真实界面：`public/img/pane-hero-en.webp` / `pane-hero-zh.webp` 是从 `/pane-demo/index.html?theme=dark&lang=…` 以 878×1280 视口、2× 密度实拍后裁掉底部混排区域得到的真实面板；Panel 区仍是可交互的 `/pane-demo/` iframe。
- Pane 真实色彩资产：炭黑面板、lime 数据色（甜甜圈主段）、青/蓝/珊瑚数据色、产品蓝 `#0066b8`、Geist 字体。

## 三、色彩

Token 在 `src/styles/globals.css` 顶部，明暗两套：

| 用途 | Token | 浅色（纸面） | 深色（石墨） |
|---|---|---|---|
| 页面底色 | `--background` | `#f3f1eb` | `#111214` |
| 正文 | `--foreground` | `#15171a` | `#eeeae2` |
| 卡片/表面 | `--card` | `#faf9f5` | `#17191c` |
| 次要文字 | `--muted-foreground` | `#55524b` | `#a7a399` |
| 行动蓝 | `--primary` | `#0066b8` | `#7ab8ff` |
| 边框 | `--border` | `#d6d1c6` | `#2c2f34` |
| 深色带 | `--band` | `#15171a` | `#1a1c20` |
| 信号色 | `--signal` | `#b8e36f` | `#b8e36f` |

- 约 85% 是纸/石墨中性色；`--primary` 只用于主按钮、链接与标题里的一个强调词；`--signal`（取产品环形图 lime，压成可作装饰的 `#b8e36f`）只做 folio 方块、选中条、深色带里的关键词与勾块，不做文字颜色。
- 不使用 `backdrop-filter`、渐变背景、径向光斑、玻璃卡片、多色投影。
- 深色带（Local-first、Footer）在浅色页是 `#15171a`，在深色页是 `#1a1c20` 加上下细线。

## 四、字体与字号

- 正文与标题统一用 **Geist**（`public/fonts/geist-variable.woff2`，本地 `@font-face`，不走 Google 网络请求；随附 OFL 文本 `public/fonts/Geist-OFL.txt`），与桌面应用的默认字体一致。中文回退 `HarmonyOS Sans SC / MiSans / PingFang SC / Noto Sans SC / Microsoft YaHei UI`。
- 等宽辅助信息用系统等宽栈（`--font-mono`），只用于 folio、图注、平台规格、版本号。
- 字重：标题 700（不用 800/750，避免中文合成粗体发糊）；中文标题字距 `-0.018em`，英文 `-0.035em`。
- 首屏标题 `clamp(2.55rem, 4.85vw, 4.15rem)` / 1.04 / 700；区块标题 `clamp(2rem, 3.6vw, 3.1rem)`；区块说明 `clamp(1rem, 1.15vw, 1.075rem)` / 1.72。正文最小 11px，只有图注/规格敢用 11–12px。

## 五、布局与区块

容器 `1280px`，左右 20/32/40px；圆角只保留 `6 / 8 / 10 / 12 / 14px`。不用胶囊按钮，主按钮 8px 圆角。

1. **Navbar**：sticky 实色细底栏（高 64px），左品牌 + 等宽 meta，中间文字导航，右侧 GitHub / 语言 / 主题 / 行动蓝 Download。移动端为全屏纸面菜单（非玻璃抽屉），大号链接 + 底部蓝色 CTA，`Esc` 关闭并把焦点还给按钮。
2. **Hero**：左右 5.1 / 6.9 分栏。左：folio 方块 meta、两行标题（第二行行动蓝强调）、说明、主按钮 + 下划线文字链接、四格硬数据（80 来源 / 0 Pane 账号 / 0 遥测 / MIT）。右：真实 Pane 深色面板 2× 截图，细黑框 + 极轻阴影，不加旋转、不加浮动徽标；图注用等宽字给出 `Real Pane front end · sample data` 与 `Alt + 2 summons · Esc dismisses`。移动端图在文下，首屏可见面板头部。
3. **SourcesLedger（folio 01）**：28 个已有服务商 logo 的 7×4 细线表格（移动端 2 列显示前 8 个 + 更多入口），logo 灰度、悬停恢复彩色；没有跑马灯与胶囊。
4. **PanelShowcase（folio 02，`#panel-anatomy`）**：左 390px sticky 列表，7 个问题式标签（How much is left? / Is this fresh? …）带 01–07 等宽序号；选中项左侧 2px lime 条与卡片底，描述以 220/160ms 展开。右：带 `PANEL / LIVE DEMO / 0x` 顶栏的平面舞台，嵌入真实 iframe（固定深色主题，`theme="dark"`），底部说明与 shortcut 浮层（不再有玻璃、光晕、Live 徽标）。
5. **Capabilities（folio 03，`#features`）**：左 sticky 标题，右两列六项能力清单；细分隔线，单色 Phosphor 图标，无编号装饰、无卡片盒。
6. **LocalFirst（folio 04，`#trust`）**：全宽深色带。左：声明式标题、说明与四条信任事实（lime 小方块）。右：`DATA BOUNDARY` 三行规格表（Reads / Writes / Network，逐条具体到公开价目表匿名 GET 与 `127.0.0.1`），下方 `0 / 0 / 1` 三格事实与隐私说明链接。
7. **DownloadSection（folio 05，`#download`）**：左：标题、主按钮、全部版本、快捷键说明与版本/镜像/源码/MIT/WinGet 小字；右：两个大号 `Alt` + `2` 键帽（产品自身记忆点）与三行平台规格表（Windows / macOS Beta / Linux）。没有蓝色渐变横幅与光斑。
8. **FAQ（folio 06，`#faq`）**：左 sticky 标题，右扁平 Accordion；细线分隔、纯箭头旋转，无圆形按钮壳。
9. **Footer**：深色带，品牌 + 三列链接 + 免责声明/版权；无巨型水印字标。

每个区块开头统一 `folio → h2 → 说明`（`tests/site.test.mjs` 绑定）。

## 六、动效

- 全部原生 CSS，无运行时库、无无限循环动画（无浮动、无光斑漂移、无轨道旋转、无跑马灯）。
- 首屏文案 5 项 `riseIn` 0.6s `cubic-bezier(0.22,1,0.36,1)`，间隔 60ms；等待滚动元素由 `Reveal` 控制 `opacity/translateY(12px)` 0.55s，`.js` 在首帧前写入避免闪灭重播。
- Tab 展开 `grid-template-rows` 0.22s + opacity 0.16s；Accordion 0.24s/0.18s；按钮 hover 仅颜色与 1px 位移。
- `prefers-reduced-motion: reduce` 关闭位移与首屏动画、保留 150ms 透明度过渡；`motion_check` 桌面与手机均 0 问题。

## 七、内容与双语

- 事实全部来自 `src/content/facts.ts`（80 来源、v0.13.6、仓库/发布/镜像/许可）。
- 首屏标题保持测试绑定的两段式：EN `Your AI usage.` + `One panel.`；ZH `你的 AI 用量，` + `一屏看清。`
- 文案避免营销模板句：不写「Seven areas」内部结构，不把 Header/Action bar 当卖点，面板标签用用户问题；本地优先只在 Hero 数据、Local-first 带与 FAQ 出现，不在每节重复。
- 中英 `src/components/i18n.ts` key 结构一一对应；`/zh/` 首屏用中文界面截图，`/` 用英文界面截图，均显示 v0.13.6。

## 八、素材与渲染验收

1. `npm run build`（静态导出 + postbuild 中文 lang → `out/`）
2. `npm test` 9 项通过（页面/资源、分享元数据、folio 开场、worker、事实绑定、demo 来源哈希）
3. `shoot.mjs` 1440×900 / 390×844 实拍无控制台错误、无横向溢出、无坏图；中英、明暗、demo、privacy 各走一遍
4. 实操：7 个面板标签切换并确认 iframe 收到 `pane-demo-guide` 且固定 dark；FAQ 展开；主题切换；移动菜单 `Esc` 关闭并归还焦点
5. `motion_check.mjs --audit` 桌面与手机 0 工程问题、无 reduced-motion 位移残留；逐帧图人工确认
6. OG 分享图 `public/og-cover.png` 用同一套纸面/产品截图版式重新生成（1200×630）

## 九、取舍记录

- **不用 AI 插画**：上一版黄昏书桌插画踩中 `oil-art-landing` 拉黑清单（日常室内暖光 + 悬浮发光玻璃 + 紫蓝光晕），且与本地开发者工具气质错位；改为真实产品截图做首屏主角。
- **用本地 Geist 而不是 Google Inter**：与产品默认字体一致，离线可控（69 KB）。
- **面板区 iframe 固定深色**：避免同页 hero 深色截图与浅色 demo 像两个产品；`/demo/` 页仍跟随主题。
- **Hero 用 `<picture>`/裸 `<img>`**：静态导出下 `unoptimized` 的 `next/image` 无法给本地截图提供合适 srcset，已用 eslint 注释说明。
- **演示弹窗修复**：`site/demo/bridge.ts` 补 `setupPickedVersion: "1"`，重打 `public/pane-demo/`，访客进入面板不再被升级勾选弹窗挡住。
- **旧的 `pane-panel-dark.png` 与 `public/video/` 已删除**；`pane-optical-glass.webp` 因旧测试绑定资源存在而保留。
