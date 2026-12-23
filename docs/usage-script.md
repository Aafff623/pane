# Usage scripts (controlled QuickJS query modules)

`src-tauri/src/usage_script.rs` lets a long-tail provider describe a quota
request with a small JS script instead of a compiled Rust adapter. It borrows
the idea from cc-switch's `usage_script.rs` (`rquickjs`) but keeps Pane's
stricter credential and URL posture. **No existing provider uses it yet** —
this module is the contract, sandbox, and tests for a later opt-in migration.

## Script contract

The host injects four read-only string globals — never as source text
substitution, so a secret containing quotes or JS can never become code:

| global | source |
| --- | --- |
| `apiKey` | provider key |
| `baseUrl` | provider base URL (must be `https://`) |
| `accessToken` | optional OAuth access token |
| `userId` | optional account/user id |

The script evaluates to an object:

```js
({
  request: {
    url: `${baseUrl}/user/balance`,
    method: "GET",
    headers: {
      Authorization: `Bearer ${apiKey}`,
      Accept: "application/json",
    },
    // body: "optional string",
  },
  extractor(response) {
    // response is the parsed JSON body
    return {
      remaining: response.balance ?? null,
      unit: response.currency ?? "USD",
      planName: response.plan ?? null,
    };
  },
});
```

- `request.url`, `method`, `headers`, `body` are validated on the Rust side;
  unknown fields are rejected.
- `extractor` receives the parsed response JSON and must return a JSON
  **object** or a **non-empty array**.
- The built-in example is `usage_script::EXAMPLE_SCRIPT`.
- A request-only script can omit `extractor` when only `build_request` is
  called; the full `execute` flow requires it.

Public API:

- `build_request(script, &ScriptVars) -> Result<RequestSpec, ScriptError>`
- `extract_result(script, &ScriptVars, &Value) -> Result<Value, ScriptError>`
- `execute(script, &ScriptVars).await -> Result<Value, ScriptError>`

## Security boundaries

- **Runtime limits:** 5 s wall-clock timeout (QuickJS interrupt handler),
  16 MiB JS heap (`set_memory_limit`), 256 KiB stack
  (`set_max_stack_size`). Each evaluation gets a fresh `Runtime`/`Context`.
- **No host capabilities:** the runtime is a blank QuickJS context — no
  `fetch`, `require`, `process`, `env`, filesystem, module loader, or
  network bindings. Scripts cannot read local files or environment
  variables, nor open sockets themselves.
- **Network policy:** `baseUrl` and the script's request URL must both be
  `https://` (no localhost exception), with no credentials/userinfo in the
  URL and the **same origin** (scheme, host, port). Redirects are disabled
  (`providers::http_no_redirect()`), so a 3xx cannot bounce the request —
  or its Authorization header — to another host. Forbidden headers
  (`host`, `connection`, `content-length`, `transfer-encoding`, `upgrade`,
  `proxy-*`) and invalid header values (CR/LF) are rejected; method is
  limited to GET/POST/PUT/PATCH/DELETE/HEAD.
- **Sizes:** request body ≤ 64 KiB, ≤ 32 headers, header value ≤ 8 KiB,
  HTTP timeout 5 s, response body ≤ 1 MiB (checked before and while
  reading).
- **Secrets:** credentials only enter as injected globals. Every
  `ScriptError` message and `ScriptVars`/`RequestSpec` `Debug` output runs
  through secret scrubbing (secrets become `[redacted]`); `RequestSpec`
  `Debug` also strips URL query strings, header values and body contents.
  The module writes no files and emits no logs. HTTP errors expose only
  the status code, not the response body.
- Script source is trusted-in-code-review only as far as behavior says: it
  still runs under all limits above because it may come from deeplinks or
  imported config later.

## rquickjs feasibility (evaluated 2026-12-23)

- **Dependency:** `rquickjs = "0.8"` resolves to 0.8.1 (`rquickjs-core`,
  `rquickjs-sys`), the same major version cc-switch uses.
  Latest published is 0.15, but 0.8.1 is pinned here to match the reference
  implementation and its API surface.
- **Windows MSVC build:** `rquickjs-sys` compiles the bundled QuickJS C
  sources through `cc` 1.15; no `bindgen`/libclang is needed on x64 MSVC
  (only cc-switch's Windows ARM64 target opts into `bindgen`). Both
  `parse-tests` (tests) and `src-tauri` (`cargo check`, MSVC toolchain)
  build cleanly.
- **Binary size:** a minimal release binary grows from 122.5 KiB to 1.0 MiB
  (~0.9 MiB delta) with rquickjs default features; Pane's release profile
  (`opt-level = "s"`, thin LTO, `strip = "symbols"`) will trim that, but it
  was not separately measured. Acceptable for one bundled JS engine.
- **Integration cost:** no existing provider was migrated; the module is
  standalone (`pub mod usage_script`) with its own contract and tests.
