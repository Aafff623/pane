# Pane LAN quota sharing spike

Issue [#125](https://github.com/Aafff623/pane/issues/125), baseline `086275d6`.

| Evidence | Decision |
| --- | --- |
| `/v1/limits` rendered `fetchedAt` from `generated_at`; quota rows returned before reset/period projection. Last-good collection time already exists in `CachedSnap.at`. | Keep v1 frozen, fix its quota reset fields additively, and add `/v2/limits`. v2 separates `generatedAt` from real `observedAt`. |
| Snapshot ids can carry account or key fingerprints. Provider metrics have only display labels as resource identity. | Publish stable opaque `providerId`/`accountKey`; derive `resourceId` from account plus label and document that a label rename changes it. LAN projection must use an explicit alias. |
| Existing HTTP server is loopback-only, no auth/CORS, and accepts only loopback Host. LAN reuse would expose diagnostics and management data if forwarded. | LAN sharing must be a separate listener and whitelist projection, never a reverse proxy. Default off. |
| Island has an Agent page with sessions and quota rings. The TLS transport test verifies the pinned certificate against a second, unrelated certificate and verifies the share route in isolation. | Deliver v2 first, then integrate Island over loopback. Both receivers implement the versioned TLS pairing contract. Real dual-device acceptance is tracked separately. |

Local Pane provides the authority for authentication, quota collection and cache
time. Native clients receive typed readings only. No credential, raw card id,
error text, route detail or full configuration enters the v2 envelope.
