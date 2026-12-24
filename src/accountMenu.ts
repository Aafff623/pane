import { isWebSessionFamily, providerDefinition, supportsApiKey } from "./providerCatalog.ts";

export interface MenuAccount {
  id?: string;
  label?: string;
  email?: string;
  maskedKey?: string;
  baseUrl?: string | null;
}

export interface MenuSnapshot {
  id?: string;
  account_card_id?: string;
  name?: string;
}

export interface MenuTargetLike {
  closest(selector: string): unknown;
}

export interface MenuArchiveTarget {
  id: string;
  label: string;
}

export type ArchiveBlockReason = "codex-cli" | "unmanaged-local" | "unresolved";

/// Families whose accounts are discovered from local CLI / desktop credential
/// files Pane does not own. Archive records a tombstone in the shared external
/// archive store; the credential stays in place so restore only drops it.
const TOMBSTONE_ONLY_FAMILIES = new Set(["claude"]);

const ARCHIVE_BLOCK_REASONS: Readonly<Record<ArchiveBlockReason, string>> = {
  "codex-cli": "the bare codex row is the official CLI login managed outside Pane",
  "unmanaged-local": "this card is a local tool login, not a Pane-managed account",
  "unresolved": "no Pane-managed account matches this card",
};

export function archiveBlockReasonText(reason: ArchiveBlockReason): string {
  return ARCHIVE_BLOCK_REASONS[reason];
}

/// Families whose first account is published under the bare family id (the
/// merged card's default tab/account). Mirrors the backend snapshot ids: for
/// these families account index 0 renders as `<family>`, the rest as
/// `<family>@<hash>`.
export function foldsDefaultAccountIntoFamily(family: string): boolean {
  return supportsApiKey(family) || isWebSessionFamily(family);
}

function belongsToFamily(family: string, id: string): boolean {
  return id === family || id.startsWith(`${family}@`);
}

function snapshotLabel(snapshot: MenuSnapshot | undefined): string {
  return snapshot?.name?.trim() ?? "";
}

type TargetAnchor = { dataset?: { cardAccount?: string; cardPin?: string } };

/// Right-click resolving entry for a card-account pill or the head pin. The
/// dataset value is `family|accountId`; a target belonging to another family
/// or a non-pill element yields undefined.
export function menuAccountContext(family: string, target: MenuTargetLike | null | undefined): string | undefined {
  const anchor = target?.closest("[data-card-account], [data-card-pin]") as TargetAnchor | null | undefined;
  const raw = anchor?.dataset?.cardAccount ?? anchor?.dataset?.cardPin;
  if (!raw) return undefined;
  const split = raw.indexOf("|");
  if (split <= 0) return undefined;
  if (raw.slice(0, split) !== family) return undefined;
  return raw.slice(split + 1);
}

/// Resolve which account a right-clicked pill/pin/card stands for from every
/// source the dashboard already has: the Pane account list, the snapshot's
/// stable account link, and the selected snapshot itself (discovered cards).
export function resolveMenuAccount(
  family: string,
  requestedId: string | undefined,
  accounts: readonly MenuAccount[],
  snapshot: MenuSnapshot | undefined,
): MenuAccount | undefined {
  if (!requestedId) return undefined;
  const exact = accounts.find((entry) => entry.id === requestedId);
  if (exact) return exact;
  const linked = snapshot?.account_card_id?.trim();
  if (linked && requestedId === family && belongsToFamily(family, linked)) {
    return accounts.find((entry) => entry.id === linked)
      ?? { id: linked, label: snapshotLabel(snapshot) };
  }
  if (requestedId === family && foldsDefaultAccountIntoFamily(family)) {
    const first = accounts[0];
    if (first?.id) return first;
  }
  if (requestedId === family) {
    if (TOMBSTONE_ONLY_FAMILIES.has(family) && snapshot) {
      return { id: family, label: snapshotLabel(snapshot) };
    }
    return undefined;
  }
  if (linked && belongsToFamily(family, linked) && (linked === requestedId || snapshot?.id === requestedId)) {
    return accounts.find((entry) => entry.id === linked)
      ?? { id: linked, label: snapshotLabel(snapshot) };
  }
  if (!belongsToFamily(family, requestedId)) return undefined;
  const ownsSnapshot = snapshot?.id === requestedId || snapshot?.account_card_id === requestedId;
  if (ownsSnapshot || foldsDefaultAccountIntoFamily(family) || TOMBSTONE_ONLY_FAMILIES.has(family)) {
    return { id: requestedId, label: ownsSnapshot ? snapshotLabel(snapshot) : "" };
  }
  return undefined;
}

export function archiveBlockReason(family: string, cardId: string | undefined): ArchiveBlockReason | undefined {
  if (!cardId) return "unresolved";
  if (!belongsToFamily(family, cardId)) return "unresolved";
  // Bare `codex` is the official CLI's own local login; the backend refuses to
  // archive it, so the menu must not offer it.
  if (cardId === "codex") return "codex-cli";
  if (!providerDefinition(family)?.supportsExtraAccounts && !TOMBSTONE_ONLY_FAMILIES.has(family)) {
    return "unmanaged-local";
  }
  return undefined;
}

/// The archive menu decision for one card context. `contextAccount` is the
/// right-clicked pill/pin account (when present); `shownId` is the card's
/// selected account otherwise.
export function cardMenuArchiveTarget(
  family: string,
  contextAccount: string | undefined,
  shownId: string,
  accounts: readonly MenuAccount[],
  snapshot: MenuSnapshot | undefined,
): MenuArchiveTarget | undefined {
  const account = resolveMenuAccount(family, contextAccount ?? shownId, accounts, snapshot);
  if (!account?.id || archiveBlockReason(family, account.id)) return undefined;
  return { id: account.id, label: account.label?.trim() ?? "" };
}
