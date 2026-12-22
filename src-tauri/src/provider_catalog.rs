use crate::usage_units::UsageUnit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryKind {
    /// A provider-specific adapter produces a complete Snapshot.
    NativeSnapshot,
    /// A provider-specific API-key adapter reads a balance or quota endpoint.
    NativeBalance,
    /// A provider-specific coding-plan adapter reads plan windows.
    NativeCodingPlan,
    /// More than one credential/query path contributes to the Snapshot.
    Composite,
    /// The provider is local-only and does not query a remote quota endpoint.
    LocalOnly,
}

/// Dashboard grouping. Two built-in groups: coding agents (the historical
/// default) and quota-metered MCP/search services. A catalog category may
/// fall outside the built-ins (闪电说's `Productivity`) — the frontend
/// renders those sections only when a visible provider carries them, so a
/// fresh install still shows just the two built-ins.
/// Keep in sync with `src/providerCatalog.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderCategory {
    Coding,
    Mcp,
    Productivity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    ApiKey,
    OAuth,
    WebSession,
    Local,
    None,
}

impl AuthKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api_key",
            Self::OAuth => "oauth",
            Self::WebSession => "web_session",
            Self::Local => "local",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeKind {
    ActiveGet,
    PassiveHeader,
    Static,
    LocalCounter,
}

impl ProbeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ActiveGet => "active_get",
            Self::PassiveHeader => "passive_header",
            Self::Static => "static",
            Self::LocalCounter => "local_counter",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaScope {
    Key,
    Account,
    Team,
    Unknown,
}

impl QuotaScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Account => "account",
            Self::Team => "team",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetSemantics {
    ApiTimestamp,
    MonthlyInferred,
    None,
}

impl ResetSemantics {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiTimestamp => "api_timestamp",
            Self::MonthlyInferred => "monthly_inferred",
            Self::None => "none",
        }
    }
}

/// Coarse descriptor derived from the catalog's existing capability flags.
/// Provider parsers remain authoritative for the exact quota shape; this
/// record exists so UI/refresh/doctor can ask the same questions without a
/// per-provider match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ProviderDescriptor {
    pub family_id: &'static str,
    pub auth_kind: AuthKind,
    pub probe_kind: ProbeKind,
    pub quota_scope: QuotaScope,
    pub reset_semantics: ResetSemantics,
    pub pace_capability: bool,
}

/// Login-style families whose credential is a Pane OAuth/Hosted login.
/// Keep in sync with `supportsOAuth: true` in src/providerCatalog.ts.
pub const OAUTH_FAMILIES: &[&str] = &[
    "codex", "codebuddy", "codebuddycn", "workbuddy", "workbuddyai", "copilot", "grok",
    "kiro", "windsurf", "trae", "qoder", "zed",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderDefinition {
    pub family_id: &'static str,
    pub display_name: &'static str,
    pub query_kind: QueryKind,
    pub supports_api_key: bool,
    pub supports_extra_accounts: bool,
    pub icon_key: &'static str,
    pub category: ProviderCategory,
    pub primary_unit: UsageUnit,
}

impl ProviderDefinition {
    pub fn descriptor(&self) -> ProviderDescriptor {
        let auth_kind = if self.supports_api_key {
            AuthKind::ApiKey
        } else if OAUTH_FAMILIES.contains(&self.family_id) {
            AuthKind::OAuth
        } else if WEB_SESSION_FAMILIES.contains(&self.family_id) {
            AuthKind::WebSession
        } else if self.query_kind == QueryKind::LocalOnly {
            AuthKind::Local
        } else {
            AuthKind::None
        };
        let probe_kind = if self.query_kind == QueryKind::LocalOnly {
            ProbeKind::LocalCounter
        } else {
            ProbeKind::ActiveGet
        };
        let quota_scope = if self.supports_api_key {
            QuotaScope::Key
        } else if auth_kind == AuthKind::OAuth
            || auth_kind == AuthKind::WebSession
            || self.supports_extra_accounts
        {
            QuotaScope::Account
        } else {
            QuotaScope::Unknown
        };
        let (reset_semantics, pace_capability) = match self.query_kind {
            QueryKind::NativeCodingPlan | QueryKind::NativeSnapshot | QueryKind::Composite => {
                (ResetSemantics::ApiTimestamp, true)
            }
            QueryKind::NativeBalance | QueryKind::LocalOnly => (ResetSemantics::None, false),
        };
        ProviderDescriptor {
            family_id: self.family_id,
            auth_kind,
            probe_kind,
            quota_scope,
            reset_semantics,
            pace_capability,
        }
    }
}

// Keep this list in the same stable order as the dashboard's provider list.
// This is intentionally a capability catalog, not a second query dispatcher.
const PROVIDER_DEFINITIONS: &[ProviderDefinition] = &[
    ProviderDefinition {
        family_id: "claude",
        display_name: "Claude",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "claude",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "codex",
        display_name: "Codex",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Pane-managed logins (auth center) are independent accounts, so the
        // family is account-aware; the frontend renders them as parallel
        // cards like Antigravity's slots rather than merged tabs.
        supports_extra_accounts: true,
        icon_key: "codex",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "codebuddy",
        display_name: "CodeBuddy",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Login-only family: every Pane sign-in is its own account card.
        supports_extra_accounts: true,
        icon_key: "codebuddy",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "codebuddycn",
        display_name: "CodeBuddy CN",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Same login-only family; shares the CodeBuddy mark (one brand,
        // two regional sites).
        supports_extra_accounts: true,
        icon_key: "codebuddy",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "workbuddy",
        display_name: "WorkBuddy",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Same login-only family; Tencent's desktop AI assistant, billed
        // through the same credits gateway.
        supports_extra_accounts: true,
        icon_key: "workbuddy",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "workbuddyai",
        display_name: "WorkBuddy AI",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // WorkBuddy's INTERNATIONAL build — a different product from
        // CodeBuddy International (`.ai`): different host, OAuth platform,
        // billing prefix and desktop auth file. Same brand mark.
        supports_extra_accounts: true,
        icon_key: "workbuddy",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "cursor",
        display_name: "Cursor",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Cursor accounts are imported token pairs / OAuth logins (its own
        // store lives in cursor-accounts.json), same multi-account UI.
        supports_extra_accounts: true,
        icon_key: "cursor",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "opencode",
        display_name: "OpenCode",
        query_kind: QueryKind::Composite,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "opencode",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "copilot",
        display_name: "Copilot",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Pane-managed GitHub logins (auth center) are independent
        // accounts — same parallel-card treatment as Codex's logins.
        supports_extra_accounts: true,
        icon_key: "copilot",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "grok",
        display_name: "Grok",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Pane-managed xAI logins (auth center) are independent accounts —
        // same parallel-card treatment as Codex's logins.
        supports_extra_accounts: true,
        icon_key: "grok",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "devin",
        display_name: "Devin",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "devin",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "minimax",
        display_name: "MiniMax",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "minimax",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "openrouter",
        display_name: "OpenRouter",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "openrouter",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "zai",
        display_name: "Z.ai",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "zai",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "antigravity",
        display_name: "Antigravity",
        query_kind: QueryKind::Composite,
        supports_api_key: false,
        // Antigravity "accounts" are captured Google OAuth slots (its own
        // storage lives in antigravity-accounts.json, not accounts/), but
        // the multi-account UI contract is the same.
        supports_extra_accounts: true,
        icon_key: "antigravity",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "deepseek",
        display_name: "DeepSeek",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "deepseek",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "moonshot",
        display_name: "Kimi API",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "kimi",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "elevenlabs",
        display_name: "ElevenLabs",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "elevenlabs",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "ollama",
        display_name: "Ollama",
        query_kind: QueryKind::Composite,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "ollama",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "codebuff",
        display_name: "Codebuff",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "codebuff",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "kilo",
        display_name: "Kilo",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "kilo",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "aihubmix",
        display_name: "AihubMix",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "aihubmix",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "onenewapi",
        display_name: "One/New API",
        query_kind: QueryKind::Composite,
        supports_api_key: false,
        // Relay sites are accounts: one merged family card with a tab per
        // site key (or per token-only site), like the Kimi account model.
        supports_extra_accounts: true,
        icon_key: "onenewapi",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "qwen",
        display_name: "Qwen Code",
        query_kind: QueryKind::Composite,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "qwen",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "hermes",
        display_name: "Hermes",
        query_kind: QueryKind::LocalOnly,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "hermes",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "kimi",
        display_name: "Kimi Code",
        query_kind: QueryKind::Composite,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "kimi",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "stepfun",
        display_name: "StepFun",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "stepfun",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "stepfun-plan",
        display_name: "StepFun Step Plan",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "stepfun",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "bibigpt",
        display_name: "BibiGPT",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "bibigpt",
        category: ProviderCategory::Productivity,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "shandianshuo",
        display_name: "闪电说",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "shandianshuo",
        category: ProviderCategory::Productivity,
        primary_unit: UsageUnit::Minutes,
    },
    ProviderDefinition {
        family_id: "siliconflow",
        display_name: "SiliconFlow",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "siliconflow",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "novita",
        display_name: "Novita AI",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "novita",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "relaybalance",
        display_name: "Custom Relay",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "relaybalance",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "orcaterm",
        display_name: "腾讯云 OrcaTerm",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "orcaterm",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Requests,
    },
    ProviderDefinition {
        family_id: "qodercn",
        display_name: "Qoder CN",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "qodercn",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "traecn",
        display_name: "Trae CN",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "traecn",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "commandcode",
        display_name: "Command Code",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        // Several GOAT subscriptions side by side (commandcode@fp cards).
        supports_extra_accounts: true,
        icon_key: "commandcode",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "doubao",
        display_name: "Doubao",
        query_kind: QueryKind::NativeCodingPlan,
        // Web-session provider: sign-in cookies from the desktop app, no
        // API key exists.
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "doubao",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "clawsgo",
        display_name: "ClawsGO",
        query_kind: QueryKind::NativeCodingPlan,
        // Web-session token from the browser's localStorage — pasted as
        // the "API key".
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "clawsgo",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "bocha",
        display_name: "BochaAI",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "bocha",
        category: ProviderCategory::Mcp,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "tavily",
        display_name: "Tavily",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "tavily",
        category: ProviderCategory::Mcp,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "firecrawl",
        display_name: "Firecrawl",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "firecrawl",
        category: ProviderCategory::Mcp,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "clinepass",
        display_name: "ClinePass",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "clinepass",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "sensenova",
        display_name: "SenseNova",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "sensenova",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "apigoto",
        display_name: "APIGOTO",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "apigoto",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "opendesign",
        display_name: "OpenDesign",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: false,
        supports_extra_accounts: true,
        icon_key: "opendesign",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "brave",
        display_name: "Brave Search",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "brave",
        category: ProviderCategory::Mcp,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "giphy",
        display_name: "GIPHY",
        query_kind: QueryKind::NativeBalance,
        // Credential is the developer-dashboard access_token, pasted through
        // the same key lane (keyring-backed) as every other provider.
        supports_api_key: true,
        supports_extra_accounts: false,
        icon_key: "giphy",
        category: ProviderCategory::Mcp,
        primary_unit: UsageUnit::Requests,
    },
    ProviderDefinition {
        family_id: "amp",
        display_name: "Amp",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "amp",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "bedrock",
        display_name: "AWS Bedrock",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "bedrock",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "chutes",
        display_name: "Chutes",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "chutes",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "deepgram",
        display_name: "Deepgram",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "deepgram",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "deepl",
        display_name: "DeepL",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "deepl",
        category: ProviderCategory::Productivity,
        primary_unit: UsageUnit::Characters,
    },
    ProviderDefinition {
        family_id: "serpapi",
        display_name: "SerpApi",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "serpapi",
        category: ProviderCategory::Mcp,
        primary_unit: UsageUnit::Requests,
    },
    ProviderDefinition {
        family_id: "stability",
        display_name: "Stability AI",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "stability",
        category: ProviderCategory::Productivity,
        primary_unit: UsageUnit::Credits,
    },
    ProviderDefinition {
        family_id: "kiro",
        display_name: "Kiro",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: false,
        // Pane-managed Kiro logins (auth center, browser PKCE) are
        // independent accounts — same parallel-card treatment as Codex.
        supports_extra_accounts: true,
        icon_key: "kiro",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "openai-api",
        display_name: "OpenAI API",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "openai",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "poe",
        display_name: "Poe",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "poe",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        // Web-session only: the console's money endpoints reject the API
        // key (verified 2026-10-19), so no key slot — the user signs in
        // through Pane's login window and the session lives in Pane's own
        // WebView2 profile.
        family_id: "tokenrhythm",
        display_name: "TokenRhythm",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: false,
        supports_extra_accounts: true,
        icon_key: "tokenrhythm",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        // Web-session only: the API key authenticates inference, not the
        // console quota endpoints. The Spark-X2.6 free grant is read from
        // the signed-in MaaS console.
        family_id: "xfyun",
        display_name: "讯飞星火",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: false,
        supports_extra_accounts: true,
        icon_key: "xfyun",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    // The open platform's speech resource packs: a different domain, a
    // different credential (console web session, not a MaaS API key) and a
    // different envelope than #38, so it is its own family and card.
    // ZCode's own Start Plan: a local account session (the ZCode desktop
    // client's encrypted JWT), not the Z.ai API key the card above uses.
    ProviderDefinition {
        family_id: "zcode",
        display_name: "ZCode",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "zcode",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "xfyun-speech",
        display_name: "讯飞开放平台语音",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        supports_extra_accounts: true,
        icon_key: "xfyun-speech",
        category: ProviderCategory::Productivity,
        primary_unit: UsageUnit::Requests,
    },
    ProviderDefinition {
        family_id: "venice",
        display_name: "Venice",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "venice",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "vertexai",
        display_name: "Vertex AI",
        query_kind: QueryKind::LocalOnly,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "vertexai",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "windsurf",
        display_name: "Windsurf",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Login-only family: every Pane sign-in is its own account card.
        supports_extra_accounts: true,
        icon_key: "windsurf",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "warp",
        display_name: "Warp",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "warp",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "mimo",
        display_name: "MiMo",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "mimo",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "trae",
        display_name: "Trae",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Pane-managed Trae logins (auth center, international edition)
        // are independent accounts — same treatment as Codex's.
        supports_extra_accounts: true,
        icon_key: "trae",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "qoder",
        display_name: "Qoder",
        query_kind: QueryKind::NativeSnapshot,
        supports_api_key: false,
        // Pane-managed Qoder logins (auth center, device login) are
        // independent accounts — same parallel-card treatment as Codex.
        supports_extra_accounts: true,
        icon_key: "qoder",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "zed",
        display_name: "Zed",
        query_kind: QueryKind::LocalOnly,
        supports_api_key: false,
        // Pane-managed Zed logins (auth center) are independent accounts;
        // the bare card stays the editor's local usage telemetry.
        supports_extra_accounts: true,
        icon_key: "zed",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "factory",
        display_name: "Droid",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "factory",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "jetbrains",
        display_name: "JetBrains AI",
        query_kind: QueryKind::LocalOnly,
        supports_api_key: false,
        supports_extra_accounts: false,
        icon_key: "jetbrains",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "groq",
        display_name: "Groq",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "groq",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "huggingface",
        display_name: "Hugging Face",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "huggingface",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "longcat",
        display_name: "LongCat",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "longcat",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "sub2api",
        display_name: "sub2api",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "sub2api",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "mistral",
        display_name: "Mistral",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "mistral",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "perplexity",
        display_name: "Perplexity",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "perplexity",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "volcengine",
        display_name: "Volcengine Ark",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "volcengine",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "openkodo",
        display_name: "OpenKodo",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "openkodo",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "api88",
        display_name: "88API",
        query_kind: QueryKind::NativeBalance,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "api88",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
    ProviderDefinition {
        family_id: "zenmux",
        display_name: "ZenMux",
        query_kind: QueryKind::NativeCodingPlan,
        supports_api_key: true,
        supports_extra_accounts: true,
        icon_key: "zenmux",
        category: ProviderCategory::Coding,
        primary_unit: UsageUnit::Tokens,
    },
];

pub fn provider_definitions() -> &'static [ProviderDefinition] {
    PROVIDER_DEFINITIONS
}

/// Every catalog row's coarse descriptor, in catalog order.
pub fn provider_descriptors() -> Vec<ProviderDescriptor> {
    provider_definitions().iter().map(ProviderDefinition::descriptor).collect()
}

pub fn descriptor(family_id: &str) -> Option<ProviderDescriptor> {
    provider_definition(family_id).map(ProviderDefinition::descriptor)
}

pub fn provider_definition(family_id: &str) -> Option<&'static ProviderDefinition> {
    PROVIDER_DEFINITIONS
        .iter()
        .find(|definition| definition.family_id == family_id)
}

/// Known env-var fallbacks per provider, for get_credential_status and the
/// read-only source probe. The saved-file probe is providers::stored_key_file;
/// local-CLI detection is each provider's own local_credential_hint.
pub fn provider_env_vars(provider: &str) -> &'static [&'static str] {
    match provider {
        "openrouter" => &["OPENROUTER_API_KEY"],
        "zai" => &["ZAI_API_KEY", "GLM_API_KEY"],
        "commandcode" => &["COMMAND_CODE_API_KEY"],
        "clawsgo" => &["CLAWSGO_TOKEN"],
        "minimax" => &["MINIMAX_API_KEY"],
        "deepseek" => &["DEEPSEEK_API_KEY"],
        "moonshot" => &["MOONSHOT_API_KEY", "KIMI_API_KEY"],
        "elevenlabs" => &["ELEVENLABS_API_KEY", "XI_API_KEY"],
        "codebuff" => &["CODEBUFF_API_KEY"],
        "kilo" => &["KILO_API_KEY"],
        "aihubmix" => &["AIHUBMIX_API_KEY"],
        "qwen" => &["BAILIAN_TOKEN_PLAN_API_KEY", "DASHSCOPE_API_KEY"],
        "kimi" => &["KIMI_CODING_API_KEY"],
        "opencode" => &["OPENCODE_GO_API_KEY"],
        "stepfun" => &["STEPFUN_API_KEY"],
        "stepfun-plan" => &[],
        "bocha" => &["BOCHA_API_KEY"],
        "tavily" => &["TAVILY_API_KEY"],
        "clinepass" => &["CLINE_API_KEY"],
        "apigoto" => &["APIGOTO_API_KEY"],
        "amp" => &["AMP_API_KEY"],
        "chutes" => &["CHUTES_API_KEY"],
        "deepgram" => &["DEEPGRAM_API_KEY"],
        "openai-api" => &["OPENAI_ADMIN_KEY"],
        "poe" => &["POE_API_KEY"],
        "venice" => &["VENICE_API_KEY"],
        "warp" => &["WARP_API_KEY", "WARP_TOKEN"],
        "mimo" => &["MIMO_API_KEY"],
        "factory" => &["FACTORY_API_KEY"],
        "groq" => &["GROQ_API_KEY"],
        "huggingface" => &["HF_TOKEN", "HUGGINGFACE_API_KEY", "HUGGING_FACE_HUB_TOKEN"],
        "longcat" => &["LONGCAT_COOKIE"],
        "sub2api" => &["SUB2API_API_KEY"],
        "mistral" => &["MISTRAL_COOKIE"],
        "perplexity" => &["PERPLEXITY_SESSION_TOKEN", "PERPLEXITY_COOKIE"],
        "volcengine" => &["VOLC_ACCESS_KEY"],
        "ollama" => &["OLLAMA_API_KEY"],
        "openkodo" => &["OPENKODO_API_KEY"],
        "api88" => &["API88_API_KEY"],
        "zenmux" => &["ZENMUX_API_KEY"],

        "firecrawl" => &["FIRECRAWL_API_KEY", "FIRECRAWL_FIRECRAWL_API_KEY"],
        "brave" => &["BRAVE_API_KEY", "BRAVE_SEARCH_API_KEY"],
        "giphy" => &["GIPHY_PARTNER_TOKEN", "GIPHY_ACCESS_TOKEN"],
        "siliconflow" => &["SILICONFLOW_API_KEY"],
        "novita" => &["NOVITA_API_KEY"],
        _ => &[],
    }
}

pub fn supports_extra_accounts(family_id: &str) -> bool {
    provider_definition(family_id).is_some_and(|definition| definition.supports_extra_accounts)
}

pub fn supports_api_key(family_id: &str) -> bool {
    provider_definition(family_id).is_some_and(|definition| definition.supports_api_key)
}

/// Families whose credential is a Pane-hosted browser session rather than a
/// pasted API key. Keep in sync with the frontend catalog's `webSession` flag.
pub const WEB_SESSION_FAMILIES: &[&str] = &["tokenrhythm", "xfyun", "xfyun-speech", "bibigpt", "opendesign"];

pub fn is_web_session(family_id: &str) -> bool {
    WEB_SESSION_FAMILIES.contains(&family_id)
}

pub fn default_disabled_families() -> Vec<&'static str> {
    provider_definitions().iter().filter(|definition| {
        !matches!(
            definition.family_id,
            "claude" | "codex" | "cursor" | "grok" | "zai" | "minimax"
                | "antigravity" | "kimi" | "windsurf" | "codebuddy" | "codebuddycn" | "workbuddy"
                | "workbuddyai"
        )
    }).map(|definition| definition.family_id).collect()
}

pub fn valid_card_id(id: &str) -> bool {
    let (family, account) = id.split_once('@').map_or((id, None), |(family, account)| (family, Some(account)));
    provider_definition(family).is_some() && account.is_none_or(|account| {
        !account.is_empty() && account.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    })
}

/// Families whose saved credential also carries a user-chosen relay base
/// URL (stored alongside the key, hashed into account card ids). Shared by
/// lib.rs's save paths and accounts.rs so the two can't drift apart.
pub fn takes_base_url(family_id: &str) -> bool {
    matches!(family_id, "relaybalance" | "sub2api" | "api88" | "zenmux")
}

/// Returns the family part of a card id. Account fingerprints and One/New API
/// key ids use the same separator.
pub fn family_of(id: &str) -> String {
    id.split_once('@')
        .map_or_else(|| id.to_string(), |(family, _)| family.to_string())
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn query_kind_for_instance(id: &str) -> Option<QueryKind> {
    provider_definition(&family_of(id)).map(|definition| definition.query_kind)
}

#[cfg(test)]
mod tests {
    use super::{
        family_of, is_web_session, provider_definition, provider_definitions,
        query_kind_for_instance, supports_extra_accounts, takes_base_url, ProviderCategory,
        QueryKind,
    };

    #[test]
    fn catalog_marks_web_session_families() {
        assert!(is_web_session("tokenrhythm"));
        assert!(is_web_session("xfyun"));
        assert!(!is_web_session("deepseek"));
        assert!(!is_web_session("unknown"));
    }

    #[test]
    fn catalog_marks_the_multi_account_families() {
        // Every API-key family (sub-accounts = separate keys), plus
        // Antigravity's captured OAuth slots, Cursor's imported logins,
        // the One/New API relay sites (site = account), and the
        // Pane-managed login families (copilot/grok).
        let expected = [
            "codex",
            "codebuddy",
            "codebuddycn",
            "workbuddy",
            "workbuddyai",
            "cursor",
            "opencode",
            "copilot",
            "grok",
            "minimax",
            "openrouter",
            "zai",
            "antigravity",
            "deepseek",
            "moonshot",
            "elevenlabs",
            "ollama",
            "codebuff",
            "kilo",
            "aihubmix",
            "onenewapi",
            "qwen",
            "kimi",
            "stepfun",
            "stepfun-plan",
            "siliconflow",
            "novita",
            "relaybalance",
            "commandcode",
            "clawsgo",
            "clinepass",
            "apigoto",
            "opendesign",
            "amp",
            "chutes",
            "deepgram",
            "deepl",
            "serpapi",
            "stability",
            "kiro",
            "openai-api",
            "poe",
            "tokenrhythm",
            "xfyun",
            "xfyun-speech",
            "venice",
            "windsurf",
            "warp",
            "mimo",
            "trae",
            "qoder",
            "zed",
            "factory",
            "groq",
            "huggingface",
            "longcat",
            "sub2api",
            "mistral",
            "perplexity",
            "volcengine",
            "openkodo",
            "api88",
            "zenmux",
        ];
        let actual: Vec<&str> = provider_definitions()
            .iter()
            .filter(|definition| definition.supports_extra_accounts)
            .map(|definition| definition.family_id)
            .collect();
        assert_eq!(actual, expected.to_vec());
        for family in expected {
            assert!(
                supports_extra_accounts(family),
                "{family} should support extra accounts"
            );
        }
        assert!(!supports_extra_accounts("claude"));
    }

    #[test]
    fn relay_base_url_families_are_flagged() {
        assert!(takes_base_url("relaybalance"));
        assert!(takes_base_url("sub2api"));
        assert!(takes_base_url("api88"));
        assert!(takes_base_url("zenmux"));
        assert!(!takes_base_url("deepseek"));
    }

    #[test]
    fn catalog_lists_every_api_key_settings_provider() {
        let expected = [
            "opencode",
            "minimax",
            "openrouter",
            "zai",
            "deepseek",
            "moonshot",
            "elevenlabs",
            "ollama",
            "codebuff",
            "kilo",
            "aihubmix",
            "qwen",
            "kimi",
            "stepfun",
            "stepfun-plan",
            "siliconflow",
            "novita",
            "relaybalance",
            "commandcode",
            "clawsgo",
            "clinepass",
            "apigoto",
            "giphy",
            "amp",
            "chutes",
            "deepgram",
            "deepl",
            "serpapi",
            "stability",
            "openai-api",
            "poe",
            "venice",
            "warp",
            "mimo",
            "factory",
            "groq",
            "huggingface",
            "longcat",
            "sub2api",
            "mistral",
            "perplexity",
            "volcengine",
            "openkodo",
            "api88",
            "zenmux",
        ];
        let actual: Vec<&str> = provider_definitions()
            .iter()
            .filter(|definition| definition.supports_api_key)
            .map(|definition| definition.family_id)
            .collect();
        assert_eq!(actual, expected.to_vec());
    }

    #[test]
    fn catalog_exposes_query_kind_and_unknowns_are_absent() {
        assert_eq!(
            provider_definition("deepseek").map(|definition| definition.query_kind),
            Some(QueryKind::NativeBalance)
        );
        assert!(provider_definition("unknown").is_none());
        assert!(provider_definitions()
            .iter()
            .any(|definition| definition.family_id == "kimi"));
    }

    #[test]
    fn catalog_keeps_the_mandatory_api_key_query_families() {
        let expected = [
            ("kimi", QueryKind::Composite),
            ("stepfun", QueryKind::NativeBalance),
            ("stepfun-plan", QueryKind::NativeCodingPlan),
            ("siliconflow", QueryKind::NativeBalance),
            ("opencode", QueryKind::Composite),
            ("novita", QueryKind::NativeBalance),
            ("relaybalance", QueryKind::NativeBalance),
        ];
        for (family, query_kind) in expected {
            let definition = provider_definition(family)
                .unwrap_or_else(|| panic!("mandatory API-key family {family} is missing"));
            assert_eq!(
                definition.query_kind, query_kind,
                "unexpected route for {family}"
            );
        }
    }

    #[test]
    fn instance_routes_resolve_through_their_family() {
        assert_eq!(family_of("deepseek@1"), "deepseek");
        assert_eq!(family_of("relaybalance@1"), "relaybalance");
        assert_eq!(family_of("onenewapi@key-7"), "onenewapi");
        assert_eq!(family_of("kimi"), "kimi");
        assert_eq!(
            query_kind_for_instance("deepseek@1"),
            Some(QueryKind::NativeBalance)
        );
        assert_eq!(query_kind_for_instance("kimi"), Some(QueryKind::Composite));
        assert_eq!(
            query_kind_for_instance("onenewapi@key-7"),
            Some(QueryKind::Composite)
        );
        assert_eq!(query_kind_for_instance("unknown@1"), None);
    }

    #[test]
    fn shandianshuo_stays_productivity() {
        // Regression (2026-10-12 review): 6188a6f flattened 闪电说 to Coding
        // and deleted the Productivity variant against the user's recorded
        // preference (.scratch/ui-defaults/issues/03). The dashboard keeps
        // exactly two BUILT-IN groups; this catalog category renders only
        // when a visible provider carries it.
        let sd = provider_definition("shandianshuo").expect("shandianshuo in catalog");
        assert_eq!(sd.category, ProviderCategory::Productivity);
        let mut extras: Vec<&str> = provider_definitions()
            .iter()
            .filter(|d| d.category == ProviderCategory::Productivity && d.family_id != "shandianshuo")
            .map(|d| d.family_id)
            .collect();
        extras.sort_unstable();
        assert_eq!(
            extras,
            vec!["bibigpt", "deepl", "stability", "xfyun-speech"],
            "DeepL/Stability are the API-key pilot productivity cards; xfyun-speech is the console speech-pack card; bibigpt is the video-summary credit card"
        );
    }
}
