/**
 * An issuance validating key, as the registry serves it (`issuer`): the
 * ZIP 227 encoding, one algorithm byte (00, BIP 340 Schnorr) and the
 * 32-byte key, in hex.
 *
 * ZIP 227 binds a name to an asset id, not to an issuer: two keys can seal
 * the same name. The key is what tells them apart, so it is shown beside a
 * name, shortened to a fingerprint a reader can compare at a glance.
 */

/** The shape of a served issuer key: 33 bytes in hex. */
export const ISSUER_KEY = /^[0-9a-f]{66}$/i;

/** The 32-byte key without its algorithm byte, lowercase hex. */
export function issuerKeyHex(issuer: string): string {
  const key = issuer.trim().toLowerCase();
  return key.length === 66 && key.startsWith("00") ? key.slice(2) : key;
}

/**
 * The first and last four hex digits of the key: what a reader compares
 * between two listings. A fingerprint, not proof: anyone can grind a key
 * that shares eight digits with another, so a confirmation shows the whole
 * key.
 */
export function issuerFingerprint(issuer: string): string {
  const key = issuerKeyHex(issuer);
  return key.length > 8 ? `${key.slice(0, 4)}…${key.slice(-4)}` : key;
}
