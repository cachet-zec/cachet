import { homonymKey } from "@/lib/sealed-name";

type Named = { asset_id: string; display_name?: string | null };

/**
 * How many assets of a listing carry each name, compared the way a reader
 * would compare them (see `homonymKey`). Built from the listing a page
 * already holds: asking the registry per name would tell it what this
 * browser trades.
 */
export function nameCounts(assets: Iterable<Named>): Map<string, number> {
  const counts = new Map<string, number>();
  for (const asset of assets) {
    if (!asset.display_name) continue;
    const key = homonymKey(asset.display_name);
    if (key !== "") counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  return counts;
}

/** How many listed assets read like `asset`, itself included; 0 when it has no name. */
export function sameNameCount(asset: Named | undefined, counts: Map<string, number>): number {
  if (!asset?.display_name) return 0;
  return counts.get(homonymKey(asset.display_name)) ?? 0;
}

/** The warning shown beside an asset whose name others carry too. */
export function homonymWarning(count: number): string {
  return `${count} assets carry this name: check the issuer`;
}
