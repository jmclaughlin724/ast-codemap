export interface CodexMarketplaceList {
  marketplaces: JsonMarketplaceListEntry[];
}
export interface JsonMarketplaceListEntry {
  name: string;
  root: string;
  marketplaceSource?: JsonMarketplaceSource;
}
export interface JsonMarketplaceSource {
  sourceType: string;
  source: string;
}
