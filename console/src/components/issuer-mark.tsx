import { issuerFingerprint, issuerKeyHex } from "@/lib/issuer";

/**
 * Which 5 x 5 cells the glyph fills, mirrored left to right: 15 bits hashed
 * (FNV-1a) from the key digits the fingerprint leaves out, so two keys
 * sharing their first and last digits still draw differently.
 */
function cells(issuer: string): [number, number][] {
  const middle = issuerKeyHex(issuer).slice(4, -4);
  let hash = 0x811c9dc5;
  for (let index = 0; index < middle.length; index++) {
    hash ^= middle.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  const filled: [number, number][] = [];
  for (let row = 0; row < 5; row++) {
    for (let column = 0; column < 3; column++) {
      if ((hash >>> (row * 3 + column)) & 1) {
        filled.push([column, row]);
        if (column < 2) filled.push([4 - column, row]);
      }
    }
  }
  return filled;
}

/**
 * The issuer of an asset, beside its name: a small glyph drawn from the key
 * and the key's fingerprint. Two assets can carry the same name (ZIP 227
 * binds a name to an asset id, not to an issuer); this is how a reader
 * tells them apart at a glance. Plain text, never a link, so it can sit
 * inside a row that is one. The whole key is in the tooltip.
 */
export function IssuerMark({
  issuer,
  label = true,
  tone = "text-neutral-400",
  className = "",
}: {
  issuer: string | null | undefined;
  /** Say "issuer" before the fingerprint, where an asset id sits close by. */
  label?: boolean;
  /** The fingerprint's colour classes. */
  tone?: string;
  className?: string;
}) {
  if (!issuer) {
    return (
      <span
        className={`font-data whitespace-nowrap italic text-neutral-600 ${className}`}
        title="This registry does not say which key issued this asset"
      >
        issuer unknown
      </span>
    );
  }
  return (
    <span
      data-testid="issuer-mark"
      className={`font-data inline-flex items-center gap-1.5 whitespace-nowrap ${tone} ${className}`}
      title={`Issuer key ${issuer}`}
    >
      <svg
        viewBox="0 0 5 5"
        aria-hidden
        shapeRendering="crispEdges"
        className="h-[15px] w-[15px] shrink-0 rounded-[2px] bg-ink/[0.07] text-accent"
      >
        {cells(issuer).map(([x, y]) => (
          <rect key={`${x}-${y}`} x={x} y={y} width="1" height="1" fill="currentColor" />
        ))}
      </svg>
      {label && <span className="text-neutral-500">issuer</span>}
      <span>{issuerFingerprint(issuer)}</span>
    </span>
  );
}
