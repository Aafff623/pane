# LAN quota sharing

Pane serves selected quota pools from its existing cache. Start sharing in Settings → Network & privacy → LAN quota sharing. Enter one local RFC 1918 IPv4 address and port. The listener starts off after each Pane launch. Port 6736 and the local API stay on loopback. Pane never changes the firewall. If Windows asks for access, verify that the network is private before allowing it. Guest Wi-Fi and networks with device isolation may prevent connections.

Select exact account/pool pairs, enter a recipient note and shared alias, and preview what the recipient can see. Send the invitation privately and verify the SHA-256 certificate fingerprint through a separate channel. The invitation expires in five minutes and can be used once. Stop sharing to disconnect clients. Revoke a device to invalidate its credential, including after the listener restarts. An offline device receives the revocation when it reconnects. Exported copies and screenshots cannot be recalled.

## Share protocol v1

The invitation is a JSON object with `schema` (`pane.share.v1`), `address` (`IPv4:port`), `certificate` (base64url, unpadded DER), `code` (32 random bytes, base64url without padding), and `expiresAt` (Unix milliseconds).

The client verifies the certificate hash against the independently supplied fingerprint and trusts only that invitation certificate. Connect with HTTPS using `pane-share.invalid` for the TLS server name and HTTP Host, resolved directly to the invitation address. Disable proxies and redirects. Keep both secrets out of URLs and logs.

| Request | Authorization | Response |
| --- | --- | --- |
| `GET /share/v1/mobile` | none (static shell, no data) | HTTP 200 self-contained read-only pairing page. |
| `POST /share/v1/pair` with empty body | `Authorization: Bearer <code>` | HTTP 200 with `schema`, `grantId`, `expiresAt`, and `credential` (32 random bytes, same encoding). Store the credential in the OS credential vault. |
| `GET /share/v1/limits` | `Authorization: Bearer <credential>` | HTTP 200 with an allowlisted [`openusage.limits.v2`](local-http-api.md) snapshot. Empty `providers` means no authorized pools currently have a reading. |

Requests have no body or query parameters. Only pairing accepts a browser Origin, which must match the exact HTTPS authority. HTTP `401` or `403` on a limits request means invalid or revoked access. `410` means expired access. Clear that source’s offline reading on confirmed revocation, expiry or source removal. `429` and `503` are retryable. Connection, certificate and protocol errors retain the most recent validated snapshot until grant expiry. A successful response replaces the previous snapshot, including when it is empty. Keep `observedAt` from the response separate from the receiver’s `lastSuccessfulSync`.

The snapshot contains public product/family and recognized subscription names, the alias chosen by the sender, generic pool labels, grant-scoped opaque IDs, structured readings, reset and window, and observation/cache state. `unlimited: true` is sent only when the provider explicitly reported uncapped quota. Missing numeric fields are unknown. `errors` is empty. Account names from Pane’s local API, seller URLs, custom pool names, raw provider identifiers and upstream errors are excluded.

`observedAt` is the vendor-read time carried by the published snapshot. A cache hit, repeated publish, receiver retry or app restart must not restamp it. When a snapshot mixes fresh and restored rows, or cannot prove when the reading was taken, `observedAt` is omitted and `cacheState` is `unknown` (not `stale`).

Each grant is bound to the pool semantics: account key plus opaque resource identity derived from kind, unit, window and structured scope. A value change, reset or renewal keeps the identity; a unit, window, scope or label change invalidates the old selection and requires the sender to choose it again. Resources whose identity is insufficient for that check (`shareable: false`) are omitted. Shared snapshots do not contribute to local usage or spend totals.

The listener limits request headers to 8 KiB, responses to 512 KiB, connections to eight concurrent sessions, and TLS plus request processing to five seconds per connection. A grant covers at most 32 pools. The reference receiver polls every 45 seconds on success and backs off to 90 seconds after failures. It never triggers a vendor query.

## Mobile browser

Open `https://<private IPv4>:<port>/share/v1/mobile` on the same network. The existing TLS listener serves an empty, self-contained pairing page. It accepts the exact bound IPv4 authority in addition to the native host. Newly generated certificates include the initial IP. Pane preserves existing certificates and pins. For an older certificate or a changed address, the phone needs a trusted local DNS mapping of `pane-share.invalid` to the sender and the same port.

Before pasting an invite, verify the browser's actual TLS certificate fingerprint independently against the sender and require a trusted HTTPS connection. Stop if the device cannot establish trust or verify the identity. Browser JavaScript can compare the invitation certificate to the entered fingerprint but cannot pin the live TLS peer like the native client. Never put the invite or credential in a link.

Paste the invitation and fingerprint separately. The page serves with `Referrer-Policy: no-referrer` and CSP `form-action 'none'`, ignores and scrubs URL query/fragment parameters on load, uses the existing bearer endpoints, stores the grant and readings only in page memory and checks the shared cache every 45 seconds while visible. Manual refresh also reads only the cache. Disconnecting, revoking, switching grants, reloading or leaving clears the in-memory snapshot immediately and requires a new invite. Revoke unused grants on the sender. A failed sync labels retained readings offline. Expiry or confirmed revocation clears them.

The mobile summary counts matching accounts. High usage means at least 60% used without exhaustion, independent of vendor peak hours. Search is a subset of MCP. Unknown families remain visible under All. The protocol omits upstream errors, so the page reports only unavailable resources, stale or unknown readings and synchronization failures.
