/**
 * The name an asset page shows, read from the asset description in the
 * browser instead of taken from the registry's `display_name`.
 *
 * The page checks that the description derives the asset id, so a name
 * read out of that description is covered by the check; a name field sent
 * alongside it is not, and a registry could put anything there. Mirrors
 * `display_name_for` in server/crates/domain.
 */

const MAX_LABEL_CHARS = 120;

/** A sealed envelope's hash: 64 lowercase hex characters, as Cachet writes it. */
export const SHA256_HEX = /^[0-9a-f]{64}$/;

// Control characters, bidirectional overrides and zero-width characters
// (spaces, joiners, word joiner, byte order mark): attacker-authored text.
const UNSAFE = /[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u202a-\u202e\u2060\u2066-\u2069\ufeff]/g;

function clean(text: string): string {
  return [...text.trim().replace(UNSAFE, "")].slice(0, MAX_LABEL_CHARS).join("").trim();
}

export type SealedName =
  { name: string; source: "envelope" | "free_text" } | { name: null; source: null };

export function sealedName(description: string | null | undefined): SealedName {
  if (!description) return { name: null, source: null };
  try {
    const parsed: unknown = JSON.parse(description);
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      const fields = parsed as { v?: unknown; name?: unknown; sha256?: unknown };
      if (typeof fields.name === "string") {
        const name = clean(fields.name);
        if (name) {
          const sealed =
            fields.v === 1 && typeof fields.sha256 === "string" && SHA256_HEX.test(fields.sha256);
          return { name, source: sealed ? "envelope" : "free_text" };
        }
      }
    }
  } catch {
    // not JSON: a plain free-text label
  }
  // Nothing left once cleaned (only control or direction characters): say so
  // rather than render them.
  return { name: clean(description) || "(unnamed)", source: "free_text" };
}

// What a lookalike name can hide behind: spaces, and every character a
// reader does not see (format characters, default ignorables, controls).
const INVISIBLE = /[\p{White_Space}\p{Default_Ignorable_Code_Point}\p{Cc}\p{Cf}]/gu;

/**
 * The form two names share when a reader would take one for the other:
 * NFKC-normalized, lowercased, with spaces and invisible characters taken
 * out. ZIP 227 binds a name to an asset id, never to an issuer, so two
 * assets reading the same are a fact to show, not an error.
 */
export function homonymKey(name: string): string {
  return name.normalize("NFKC").toLowerCase().replace(INVISIBLE, "");
}

/** A sealed image is shown only in the four formats the registry accepts. */
export function safeImageDataUri(uri: string | null | undefined): string | null {
  return uri && /^data:image\/(png|jpeg|gif|webp);base64,[A-Za-z0-9+/=]+$/.test(uri) ? uri : null;
}
