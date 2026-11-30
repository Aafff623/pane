export interface OneNewApiKeyDto {
  id: string;
  label: string;
  has_api_key: boolean;
}

export interface OneNewApiSiteDto {
  id: string;
  name: string;
  base_url: string;
  has_access_token: boolean;
  user_id: string;
  keys: OneNewApiKeyDto[];
}

/** Match the cards that the provider can build from this site. */
export function oneNewApiCards(site: OneNewApiSiteDto): { id: string; name: string }[] {
  const cards = site.keys
    .filter((key) => key.has_api_key)
    .map((key) => ({ id: key.id, name: `${site.name} · ${key.label}` }));
  if (cards.length === 0 && site.has_access_token && site.user_id) {
    cards.push({ id: site.id, name: site.name });
  }
  return cards;
}
