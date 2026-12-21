# Pane LAN quota sharing

Target v0.13.7 · [Issue #125](https://github.com/Aafff623/pane/issues/125)

## A. Stable contract

`openusage.limits.v2` is the first delivery. It preserves `/v1/limits`, adds
opaque account/resource identities, real observation time, cache state,
subscription metadata, resets and windows. It never fabricates a denominator
or substitutes response time for collection time. The checked sample and
fixtures are the contract for Pane and AI Native Island.

## B. LAN service

The share listener is separate from 6736, default off, and serves only a
whitelisted projection of v2. Pairing creates a per-recipient invitation,
TLS identity pin and revocable credential stored in the OS credential store.
No plaintext fallback, LAN-wide discovery of account data, or generic proxy.
Revocation is checked on every request; an already exported offline copy
cannot be remotely erased.

The listener binds only to a user-supplied private IPv4 address and refuses
port 6736. It does not implement discovery, firewall changes, UPnP, a relay,
VPN or public binding. The invitation carries the certificate and a
five-minute, single-use code; the recipient verifies the SHA-256 fingerprint
through a separate channel. The sender stores only a SHA-256 digest of each
recipient credential, while the receiver keeps the credential in the OS
vault. Limits are 32 pools per grant, 32 grants, 8 concurrent connections,
512 KiB responses, 8 KiB request headers, a five-second connection timeout
and per-recipient rate limiting.

## C. Receiver

The receiver pulls a user-added LAN source on a bounded low-frequency timer,
persists the last successful snapshot atomically, and shows `observedAt`
separately from `lastSuccessfulSync`. A source outage, revocation or stale
cache never changes the reading time or resets values to zero. Shared cards
are separated from local cards and never added into local spend totals.
Confirmed revocation or expiry clears that source's cached snapshot and
credential; an offline source keeps the last validated snapshot with its
observed and sync times. Corrupt cache files are reported and ignored rather
than partially trusted.

## Acceptance

Single-machine tests cover contract compatibility, identity/cache times,
projection, one-time pairing, persisted revocation, an unrelated certificate,
strict routes/headers and corrupt snapshots. The LAN protocol requires two
real devices on one LAN: share, offline, restart, recovery, revocation,
AP-isolation and TLS identity mismatch. Without two devices those remain
Owner acceptance items; fixtures are not reported as a completed LAN field test.
