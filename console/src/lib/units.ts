/**
 * Amounts of units typed into a form: minted, transferred, burned, offered
 * or asked for in a swap.
 *
 * A ZSA amount is a whole number of units. The transaction builder holds
 * every value to MAX_MONEY (21,000,000 x 10^8): a note past it could be
 * minted, but the change of a later transfer or burn of it could not be
 * built by this engine, so the units would be stuck. The limit is checked
 * here, before anything is proved, signed or moved.
 */

/** The builder's MAX_MONEY, in units. Below 2^53: a Number holds it exactly. */
export const MAX_UNITS = 2_100_000_000_000_000;

const WHOLE = /^[1-9]\d*$/;

/** What is wrong with `text` as an amount of units, or null when nothing is. */
export function unitsProblem(text: string): string | null {
  const trimmed = text.trim();
  if (trimmed === "") return "Enter a number of units.";
  if (!WHOLE.test(trimmed)) {
    return "Whole units only: a number from 1 up, without sign, decimals or exponent.";
  }
  if (Number(trimmed) > MAX_UNITS) {
    return `At most ${MAX_UNITS.toLocaleString("en-US")} units: past that, the change of a transfer or a burn cannot be built, and the units would be stuck.`;
  }
  return null;
}

/** `text` as a number of units, or null when it is not a valid amount. */
export function parseUnits(text: string): number | null {
  return unitsProblem(text) === null ? Number(text.trim()) : null;
}
