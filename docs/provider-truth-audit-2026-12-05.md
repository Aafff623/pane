# Provider 额度真实性审计（2026-12-05）

Refs [#127](https://github.com/Aafff623/pane/issues/127).

本轮审计 Pane 的 79 个额度 provider family，加上只统计本地花费的 `mcode`（MiniMax Code），共 80 个前端目录条目。重点核对额度查询通道、Token 容量估算和 ModelDial 数据来源。审计目标不是扩大覆盖率，而是把“厂商实测”“第三方参考”“本地推算”“未知”分开。

## 结论

1. Pane 的原始额度大多来自厂商自身接口或厂商客户端会话；本机日志只用于花费/趋势，不冒充账户剩余额度。
2. ModelDial 的订阅页是第三方估算目录，不是厂商额度 API。2026-12-05 抓取到的 210 条 `current` 记录全部为 `kind=estimate`，没有 `Team`、`Business` 或 `Enterprise` 记录。
3. ModelDial 官方 Skill 和 `/agent` 页面只发布评测榜与雷达 API，没有订阅额度接口。Pane 只能读取 Next.js bundle 中嵌入的数据，因此必须按不稳定外部输入处理。
4. 已取消 Team/Business 自动借用 Plus 容量，取消 Enterprise 美元→Token 自动换算。ModelDial 只保留为用户在单个额度窗口手动绑定后的第三方参考。
5. 第三方参考现在显示发布日期、参考记录数和“不是厂商额度”；超过 45 天直接拒绝，读取失败、页面改版或字段不足时清除旧值并显示未知。没有同账号、同池、同窗口证据的本地容量推算已删除。
6. 未验证事项仍明确保留：没有第二台真实设备时，不能声称完成厂商账号实测或 LAN 双机验收；没有对应权限时，不把文档中的兼容路径说成已测接口。

## 可信度分级

| 等级 | 含义 |
| --- | --- |
| A | 厂商公开文档可核对的额度/余额接口，或官方公开计费口径。 |
| B | 厂商客户端、登录会话或兼容适配路径；当前代码可工作，但接口契约不保证公开稳定。 |
| C | 用户自部署、用户自定义 Base URL 或兼容协议；字段随部署版本变化。 |
| D | 只读取本机文件、本地数据库或本地服务；只证明本机观测，不是账户实时额度。 |
| E | 原始账户接口已失效或只剩凭据验证，不得展示伪造余额。 |

## 本轮第一方复核

本轮实际读取并保存了以下公开页面；它们用于确认计量口径，不用于伪造精确 Token 上限：

| 来源 | 本轮可确认 | 不能推出 |
| --- | --- | --- |
| [OpenAI: Using Codex with your ChatGPT plan](https://help.openai.com/en/articles/11369540-using-codex-with-your-chatgpt-plan) | Codex 包含在 ChatGPT 各档位，usage limits 随套餐变化 | 没有公开固定的每档 Token 数 |
| [Anthropic pricing](https://claude.com/pricing) | Pro/Max/Ultra 有 5 小时与每周限制，额度取决于模型、聊天长度和文件大小 | 没有公开固定的 Token 总量 |
| [Kimi Code 会员权益](https://www.kimi.com/help/kimi-code/benefits) | 新套餐取消每周限制，保留 5 小时滚动窗口和共享月总额度 | 没有公开固定的模型 Token 数 |
| [Z.ai Plan Update](https://docs.z.ai/devpack/notice/usage-revision) | 个人 Coding Plan 使用 credits 与滚动/周窗口 | credits 不能直接等同于 Token |
| [MiniMax M Plan FAQ](https://platform.minimax.io/docs/m-plan/faq) | 档位相对倍率为 1× / 3× / 7.5× / 11.5×，额度按套餐规则计量 | 没有公开固定的 M3.1/M4 Token 上限 |
| [MiMo Token Plan](https://mimo.mi.com/docs/en-US/price/token-plan) | 个人/团队档按 monthly Credits 计费；模型共享额度 | Credits 不是厂商公布的 Token 数 |
| [ModelDial API 与 Skill](https://modeldial.com/agent) / [SKILL.md](https://modeldial.com/modeldial-skill/SKILL.md) | 公开接口覆盖 Radar、评测快照与配置建议 | 没有任何订阅额度 API，Skill 也不能替代额度查询 |

这解释了为什么卡片上的 Token 容量不能直接来自厂商：厂商公开的是套餐、窗口、credits 或“取决于使用”的限制，而非统一模型下的固定 Token 余额。

## ModelDial 数据审计

### 抓取证据

- 页面：[`https://modeldial.com/subscriptions`](https://modeldial.com/subscriptions)，页面标注数据日期 `2026-11-25`，本轮读取时间 `2026-12-05`。
- 页面收录 210 条当前记录；全部 `kind=estimate`，`token_basis` 包含 `scenario`、`source_projection`、`measured_quota_delta`、`community_cross_validation`、`cross_window_projection` 等，不是统一官方读数。
- 当前套餐仅覆盖：
  - OpenAI：Plus / Pro 100 / Pro 200 / Pro 500。
  - Claude：Pro / Max 5x / Max 20x。
  - Google Antigravity：AI Pro / Ultra 5× / Ultra 20×。
  - Kimi CN：Plus / Pro / Max / Ultra。
  - MiniMax：国际/国内 Go / Explore / Build（国内另有 Scale）。
  - MiMo：国际/国内 Lite / Standard / Pro / Max。
  - GLM：国内/国际 Lite / Pro / Max。
- 因此没有证据把 Codex Team/Business 自动映射到 Plus，也没有 Enterprise 的套餐容量参考。
- ModelDial Skill 和公开 API 只覆盖 Radar（模型能力/批次/费用参考）。订阅额度数据位于网站 bundle 的 `JSON.parse('[...]')` 数据块中，不是稳定 API。

各套餐群的原始依据在 ModelDial 记录中仍指向外部样本/公开页，举例如下：

| Provider | ModelDial 记录中的依据示例 | 证据强度 |
| --- | --- | --- |
| OpenAI | ChatGPT pricing、Reddit 用户五小时测量、`codex-quota.manetli.com`、OpenAI plan help | 混合：有用户测量，但周值多为作者外推 |
| Claude | Claude pricing、SemiAnalysis agent workload、Linux.do 五小时比例观察 | 混合：月度来源 + 窗口比例推算 |
| Google Antigravity | 受控 4 次探测、Google 官方套餐页、社区 meter delta | 混合：少量受控测量 + 跨档推算 |
| Kimi CN | Kimi 官方会员权益/模型页、社区窗口比例 | 官方规则 + 第三方窗口/用量推算 |
| MiniMax | 官方 M Plan FAQ、公开 X 会话测试、社区短窗/周窗观察 | 混合：公开单次会话 + 跨区/跨窗推算 |
| MiMo | 官方 Token Plan credits、Reddit 权重探针 | 官方 credits + 第三方 token 权重 |
| GLM | Z.ai 官方 credits 规则、社区原帖与交叉推断 | 官方规则 + 社区容量推断 |

### 原有逻辑的问题

| 原逻辑 | 问题 | 处理 |
| --- | --- | --- |
| Team/Business 自动借用 Plus 容量 | ModelDial 没有 Team/Business 记录；窗口、席位和共享池规则不同 | 删除自动映射。用户只能在卡片来源里手动绑定一个明确参考 |
| Enterprise 剩余美元 × 公开费率 × Token mix → Token | 企业合同价、模型构成、缓存和速度档位不固定，第三方 mix 不能作为账户容量 | 删除自动换算，只保留厂商返回的 USD 额度 |
| 同一套餐不同模型容量合并 | ModelDial 区间来自不同模型负载，不是单一账户的确定容量 | 保留为带样本数的第三方区间；不再自动套用 |
| 自动按套餐名称匹配 | 第三方样本和实际账号合同不能从名称证明一致 | 改为显式绑定；未绑定不显示第三方估算 |
| bundle 解析失败自动沿用旧数据 | 旧数据没有来源/年龄提示会误导 | 超过 45 天拒绝；失败时清除旧值并显示未知 |

### 当前实现

- `QuotaReference` 增加 `source`、`source_url`、`retrieved_at`；每个区间带参考记录数 `samples`，缺失上界时标记 `high_known=false`，UI 显示为开放上界而不是精确单值。
- 只接受 `kind=estimate` 且有 `token_basis` 的当前记录。
- 从页面 HTML 和所有 Next chunk 提取数据，最多 40 个 chunk；解析失败不伪造数据。
- 页面日期超过 45 天、日期无效或读取失败时返回不可用；Rust 缓存命中与前端渲染都会重新校验 45 天年龄。
- UI 的“厂商报告 Token 读数”“ModelDial 第三方参考”“未知”三种口径分开显示，不再提供自动本地容量推算。
- 卡片来源弹窗不再有“自动匹配”；用户为具体账号/额度窗口手动选择参考，或保持不显示。
- 来源弹窗在套餐不匹配时明确提示“跨套餐参考”，网站不可用时仍可清除已有绑定。

## Provider 清单

下表按当前 `provider_catalog.rs` 的 79 个额度 family，以及 `src/providerCatalog.ts` 中仅用于本地花费的 `mcode` 生成。等级表示本轮能证实的通道类别；未列的旧接口细节以 [`provider-api-verification.md`](provider-api-verification.md) 和 [`providers.md`](providers.md) 为准。

机器可维护的逐 family 索引在 [`provider-evidence.json`](provider-evidence.json)，记录读取入口、凭据类型（可多通道）、单位、窗口来源、来源等级、核验状态、推算策略和更新日期。每条证据还固定到真实 adapter 文件与函数、测试文件（或明确 `unverified`）和额度契约哈希；`tests/provider-evidence.test.mjs` 会在新增 Provider、遗漏 adapter/test、认证口径矛盾或 endpoint/单位/窗口发生变化却未更新证据时失败。

| Family | Provider | 通道 | 等级 | 本轮可证实内容 | 容量估算 |
| --- | --- | --- | --- | --- | --- |
| claude | Claude | 厂商客户端/会话 | B | Claude Code 登录态 → Anthropic OAuth usage 端点 | ModelDial 第三方参考；仅手动绑定 |
| codex | Codex | 厂商客户端/会话 | B | Codex 登录态 → usage / reset-credit 端点 | ModelDial 第三方参考；仅手动绑定 |
| codebuddy | CodeBuddy | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| codebuddycn | CodeBuddy CN | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| workbuddy | WorkBuddy | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| workbuddyai | WorkBuddy AI | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| cursor | Cursor | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| opencode | OpenCode | 厂商接口 + 本地兜底 | B | OpenCode usage API；本地 SQLite 兜底 | 无容量估算 |
| copilot | Copilot | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| grok | Grok | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| devin | Devin | 厂商客户端/会话 | B | 代码适配器；精确契约见 provider-api-verification.md | 无容量估算 |
| minimax | MiniMax | 订阅额度接口 | A | 官方 M Plan 规则；Token Plan remains 接口 | ModelDial 第三方参考；仅手动绑定 |
| mcode | MiniMax Code | 本地观测 | D | 本机 MiniMax/cc-switch 账本；只用于花费统计 | 无容量估算 |
| openrouter | OpenRouter | API key 账单/余额接口 | A | `/api/v1/key` 与 Management credits | 无容量估算 |
| zai | Z.ai | 订阅额度接口 | A | 官方 quota limit 插件接口 | ModelDial 第三方参考；仅手动绑定 |
| antigravity | Antigravity | 厂商接口 + 本地兜底 | B | Antigravity 登录态/本地 IDE 数据 | ModelDial 第三方参考；仅手动绑定 |
| deepseek | DeepSeek | API key 账单/余额接口 | A | 官方 user/balance | 无容量估算 |
| moonshot | Kimi API | API key 账单/余额接口 | B | Open Platform balance；本轮未重新验证公开契约 | 无容量估算 |
| elevenlabs | ElevenLabs | API key 账单/余额接口 | A | 官方 user/subscription | 无容量估算 |
| ollama | Ollama | 本地观测 | D | 本机 Ollama 服务 | 无容量估算 |
| codebuff | Codebuff | API key 账单/余额接口 | B | 兼容 usage/subscription 适配 | 无容量估算 |
| kilo | Kilo | API key 账单/余额接口 | B | Kilo tRPC credits/plan | 无容量估算 |
| aihubmix | AihubMix | API key 账单/余额接口 | B | billing subscription/usage 兼容接口 | 无容量估算 |
| onenewapi | One/New API | 自部署/兼容接口 | C | 用户站点 key + Access Token；版本差异大 | 无容量估算 |
| qwen | Qwen Code | 厂商接口 + 本地兜底 | B | 控制台 RPC；本地 JSONL 兜底 | 无容量估算 |
| hermes | Hermes | 本地观测 | D | 本机数据库/日志 | 无容量估算 |
| kimi | Kimi Code | 厂商接口 + 本地兜底 | B | 登录态/usage；本地兜底 | ModelDial 第三方参考；仅手动绑定 |
| stepfun | StepFun | API key 账单/余额接口 | B | 官方账户余额适配 | 无容量估算 |
| stepfun-plan | StepFun Step Plan | 订阅额度接口 | B | Dashboard RPC；非推理 key | 无容量估算 |
| bibigpt | BibiGPT | 厂商客户端/会话 | B | 官方客户端/网页会话 | 无容量估算 |
| shandianshuo | 闪电说 | 订阅额度接口 | B | 客户端套餐/积分 | 无容量估算 |
| siliconflow | SiliconFlow | 已失效/仅验钥 | E | 官方已停用账户余额接口 | 无容量估算 |
| novita | Novita AI | API key 账单/余额接口 | A | 官方 balance detail | 无容量估算 |
| relaybalance | Custom Relay | 自部署/兼容接口 | C | 用户站点 billing 兼容接口 | 无容量估算 |
| orcaterm | Tencent Cloud OrcaTerm | 厂商客户端/会话 | B | 桌面会话 billing RPC | 无容量估算 |
| qodercn | Qoder CN | 厂商客户端/会话 | B | Qoder 会话；本地 token 推算显示为估算 | 无容量估算 |
| traecn | Trae CN | 厂商客户端/会话 | B | Trae CN 客户端/会话 | 无容量估算 |
| commandcode | Command Code | 订阅额度接口 | B | credits/subscriptions 适配；路径未公开核实 | 无容量估算 |
| doubao | Doubao | 订阅额度接口 | B | 客户端套餐窗口 | 无容量估算 |
| clawsgo | ClawsGO | 订阅额度接口 | B | 客户端额度适配 | 无容量估算 |
| bocha | BochaAI | API key 账单/余额接口 | B | remaining 余额适配；公开契约未核实 | 无容量估算 |
| tavily | Tavily | API key 账单/余额接口 | A | 官方 usage | 无容量估算 |
| firecrawl | Firecrawl | API key 账单/余额接口 | A | 官方 credit usage | 无容量估算 |
| clinepass | ClinePass | 订阅额度接口 | B | usage-limits 适配；精确路径未公开核实 | 无容量估算 |
| sensenova | SenseNova | 订阅额度接口 | B | 客户端套餐接口适配 | 无容量估算 |
| apigoto | APIGOTO | 订阅额度接口 | A | 官方 usage；USD + RPMCredits | 无容量估算 |
| opendesign | OpenDesign | 订阅额度接口 | B | 控制面/钱包接口 | 无容量估算 |
| brave | Brave Search | API key 账单/余额接口 | A | 官方 rate-limit headers | 无容量估算 |
| giphy | GIPHY | API key 账单/余额接口 | B | API key usage 适配 | 无容量估算 |
| amp | Amp | API key 账单/余额接口 | B | Amp usage 适配 | 无容量估算 |
| bedrock | AWS Bedrock | API key 账单/余额接口 | B | SigV4 Cost Explorer；需账号权限 | 无容量估算 |
| chutes | Chutes | API key 账单/余额接口 | B | subscription_usage 适配 | 无容量估算 |
| deepgram | Deepgram | API key 账单/余额接口 | A | 官方 project balances | 无容量估算 |
| deepl | DeepL | API key 账单/余额接口 | B | 账户 usage 适配；不再写入推断的月周期 | 无容量估算 |
| serpapi | SerpApi | API key 账单/余额接口 | B | 官方返回套餐续期日；不再写入推断的 30 天周期 | 无容量估算 |
| stability | Stability AI | API key 账单/余额接口 | B | credits/balance 适配 | 无容量估算 |
| kiro | Kiro | 订阅额度接口 | B | Kiro 客户端/套餐接口 | 无容量估算 |
| openai-api | OpenAI API | API key 账单/余额接口 | A | Admin key → organization Costs API；不是订阅额度 | 无容量估算 |
| poe | Poe | API key 账单/余额接口 | A | 官方 current_balance | 无容量估算 |
| tokenrhythm | TokenRhythm | API key 账单/余额接口 | B | 客户端/账户额度适配 | 无容量估算 |
| xfyun | 讯飞星火 | API key 账单/余额接口 | B | 平台余额/套餐适配 | 无容量估算 |
| zcode | ZCode | 厂商客户端/会话 | B | Start Plan 客户端数据 | 无容量估算 |
| xfyun-speech | 讯飞开放平台语音 | 厂商客户端/会话 | B | 官方服务用量适配 | 无容量估算 |
| venice | Venice | API key 账单/余额接口 | A | 官方 rate_limits/balance | 无容量估算 |
| vertexai | Vertex AI | 本地观测 | D | 本地日志/估算；不是实时账户余额 | 无容量估算 |
| windsurf | Windsurf | 厂商客户端/会话 | B | 客户端套餐/usage | 无容量估算 |
| warp | Warp | 订阅额度接口 | B | GraphQL request-limit 适配 | 无容量估算 |
| mimo | MiMo | 订阅额度接口 | B | Token Plan 客户端/接口 | ModelDial 第三方参考；仅手动绑定 |
| trae | Trae | 厂商客户端/会话 | B | Trae 客户端套餐 | 无容量估算 |
| qoder | Qoder | 厂商客户端/会话 | B | Qoder 客户端套餐 | 无容量估算 |
| zed | Zed | 本地观测 | D | 本地账户/日志 | 无容量估算 |
| factory | Droid | 订阅额度接口 | B | billing limits 适配 | 无容量估算 |
| jetbrains | JetBrains AI | 本地观测 | D | 客户端本地数据 | 无容量估算 |
| groq | Groq | API key 账单/余额接口 | A | 官方 rate-limit headers；非每日余额 | 无容量估算 |
| huggingface | Hugging Face | API key 账单/余额接口 | B | billing usage-v2；权限边界未完全公开 | 无容量估算 |
| longcat | LongCat | 订阅额度接口 | B | 客户端套餐适配 | 无容量估算 |
| sub2api | sub2api | 自部署/兼容接口 | C | 自部署 usage；字段依版本 | 无容量估算 |
| mistral | Mistral | API key 账单/余额接口 | B | API key 用量/账单适配 | 无容量估算 |
| perplexity | Perplexity | API key 账单/余额接口 | B | API key 用量/额度适配 | 无容量估算 |
| volcengine | Volcengine Ark | 订阅额度接口 | B | 官方 Coding Plan RPC | 无容量估算 |

## 逐项修改

- ModelDial parser：拒绝非 `estimate`/无 `token_basis` 记录；增加来源、读取时间、样本数；拒绝 45 天以上数据；扩大 chunk 发现到 40 个并去重。
- ModelDial 映射：删除 Team/Business → Plus、Enterprise USD→Token、自动套餐匹配。
- DeepL/SerpApi：不再把推断的 30 天周期写入 `period_ms`；只显示厂商实际重置时间/详情中的续期日，避免把推断周期画成精确窗口。
- UI：厂商报告 Token 读数、第三方参考、未知分别标注；第三方参考只在用户显式选择时展示，并显示参考记录数；跨套餐绑定明确提示，网站不可用时仍可解绑。
- 测试：覆盖“无自动映射”、手动绑定、参考记录数、来源元数据、Team 不借用 Plus、Enterprise 无自动换算、45 天边界、失败/过期清除、逐 family 证据门禁。
- 规范：新增 provider 数据真实性门禁，要求来源 URL、权限/凭据、计量单位、窗口、采集时间、样本/方法、失败行为和回归测试。

逐厂商结果按上表处理：

- 受影响并修改：`codex`、`claude`、`antigravity`、`zai`、`kimi`、`minimax`、`mimo`。它们的厂商额度读取不变；只改变 ModelDial 容量参考的显示方式。
- 复核后无需改代码：其余额度 provider 仍按原有官方/客户端/API-key/本地通道读取。表中 B–E 级只表示契约稳定性或权限边界，不代表本轮已用真实账号重新实测。
- 明确保留风险：`siliconflow` 是 E 级（余额接口停用）；`onenewapi`、`relaybalance`、`sub2api` 是 C 级（部署相关）；`ollama`、`hermes`、`vertexai`、`zed`、`jetbrains`、`mcode` 是 D 级（本地观测，不是账户实时余额）。

## 未验证事项

- 本轮没有对 79 个 provider 逐一持有真实付费账号并执行一次账户 API 实测；A/B/C/D 等级表示“代码与公开依据可证实的通道类别”，不等于每个账号都可用。
- ModelDial 页面 JS 数据块没有公开版本化契约；Next bundle 改版、字段变更或请求失败时必须显示无参考。
- `moonshot`、`huggingface`、`codebuff`、`kilo`、`commandcode`、`chutes`、`warp`、`bocha`、`clinepass` 等路径的精确权限/响应契约仍未公开核实，不能因适配器存在就承诺所有 key 可读。
- 需要在真实 ModelDial 账号、Codex Team/Business/Enterprise、Claude 多档、Kimi 国际版以及 LAN 双机环境完成 Owner 验收。
