"use client";

import Link from "next/link";
import { useCallback, useEffect, useRef, useState } from "react";

import { CopyButton } from "@/components/copy-button";
import { IssuerMark } from "@/components/issuer-mark";
import { api, problemMessage } from "@/lib/api";
import { card, cardTitle, ghostButton, input, label, primaryButton, stamp } from "@/lib/ui";
import { parseUnits, unitsProblem } from "@/lib/units";
import { scanToTip, type WalletState } from "@/lib/wallet-scan";

type SpendForm = {
  asset_id: string;
  mode: "transfer" | "burn";
  recipient: string;
  amount: string;
};

/** A held asset as the registry lists it. */
type Listed = { name: string | null; source: string | null; issuer: string | null };

/**
 * The browser wallet: scan the public chain locally (raw blocks are the
 * same for every caller — the server never learns which notes are ours),
 * then transfer or burn what the seed holds. Proofs and signatures are
 * computed in the same Web Worker as minting.
 */
export function HoldingsPanel({
  call,
  seed,
  enabled,
  engineThreads,
  provingReady,
  mintCount,
}: {
  call: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  seed: string;
  enabled: boolean;
  engineThreads: number;
  provingReady: boolean;
  /** Bumped by the mint studio after each successful mint, so the fresh
   *  asset shows up here without a manual rescan. */
  mintCount: number;
}) {
  const [wallet, setWallet] = useState<WalletState | null>(null);
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<{ height: number; tip: number } | null>(null);
  const [form, setForm] = useState<SpendForm | null>(null);
  const [stage, setStage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<{ txid: string; kind: string } | null>(null);
  // What the registry's listing says of each held asset: its name, where
  // the name comes from, and the key that issued it.
  const [names, setNames] = useState<Record<string, Listed | null>>({});
  // Synchronous re-entrancy guard: the button, the post-mint refresh and
  // the post-spend refresh can all ask for a scan; the wallet feed is
  // order-sensitive, so exactly one runs at a time.
  const scanInFlight = useRef(false);

  // A different seed is a different wallet: drop the scanned state.
  useEffect(() => {
    setWallet(null);
    setProgress(null);
    setForm(null);
    setReceipt(null);
    setError(null);
  }, [seed]);

  // The registry knows most assets by name: label the holdings instead
  // of showing raw ids. Crucially this reads the WHOLE registry with one
  // request identical for every caller — never a per-held-id lookup, which
  // would tell the operator exactly which assets this browser holds and
  // undo the local-scan privacy the whole panel is built on.
  useEffect(() => {
    const held = wallet?.holdings ?? [];
    if (held.length === 0 || held.every((h) => h.asset_id in names)) return;
    let cancelled = false;
    api.GET("/api/v1/assets").then(({ data }) => {
      if (cancelled || !data) return;
      const byId = new Map(
        data.map((a) => [
          a.asset_id,
          { name: a.display_name ?? null, source: a.name_source ?? null, issuer: a.issuer ?? null },
        ]),
      );
      setNames((known) => {
        const next = { ...known };
        for (const h of held)
          if (!(h.asset_id in next)) next[h.asset_id] = byId.get(h.asset_id) ?? null;
        return next;
      });
    });
    return () => {
      cancelled = true;
    };
  }, [wallet, names]);

  const scan = useCallback(async () => {
    if (scanInFlight.current) return;
    scanInFlight.current = true;
    setError(null);
    setScanning(true);
    try {
      // Resumes from where the engine's wallet really is: the swap panel
      // scans the same wallet. Holdings show as each page lands.
      const state = await scanToTip(call, seed.trim(), (page, tip) => {
        setWallet(page);
        setProgress({ height: page.scanned_height, tip });
      });
      setWallet(state);
    } catch (scanError) {
      setError(scanError instanceof Error ? scanError.message : String(scanError));
    } finally {
      scanInFlight.current = false;
      setScanning(false);
    }
  }, [call, seed]);

  // A fresh mint advanced the chain: pick it up so the new asset appears
  // here without a manual rescan.
  useEffect(() => {
    if (mintCount === 0 || scanning || !wallet) return;
    void scan();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mintCount]);

  const spend = useCallback(async () => {
    if (!form) return;
    setError(null);
    setReceipt(null);
    try {
      const amount = parseUnits(form.amount);
      if (amount === null) throw new Error(unitsProblem(form.amount) ?? "Invalid amount.");
      const trimmedSeed = seed.trim();
      setStage("Reading the chain…");
      const fetchChain = () => api.GET("/api/v1/chain");
      let chain: Awaited<ReturnType<typeof fetchChain>> | null = null;
      for (let attempt = 1; attempt <= 4; attempt += 1) {
        chain = await fetchChain().catch(() => null);
        if (chain && !chain.error) break;
        if (attempt === 4)
          throw new Error(chain?.error ? problemMessage(chain.error) : "chain fetch failed");
        await new Promise((resolve) => setTimeout(resolve, 800 * attempt));
      }
      if (!chain?.data) throw new Error("chain fetch failed");

      setStage(
        engineThreads > 1
          ? `Proving in your browser on ${engineThreads} threads… ${provingReady ? "about ten seconds" : "about 15 seconds"}`
          : `Proving in your browser… ${provingReady ? "about half a minute" : "about a minute"}`,
      );
      const built = await call<{ tx_hex: string; txid: string }>("build_spend", {
        seed: trimmedSeed,
        asset_id: form.asset_id,
        amount,
        recipient: form.mode === "transfer" ? form.recipient.trim() : null,
        target_height: chain.data.tip_height + 1,
      });

      setStage("Relaying the signed transaction…");
      const relayed = await api.POST("/api/v1/relay", { body: { tx_hex: built.tx_hex } });
      if (relayed.error) throw new Error(problemMessage(relayed.error));

      // Show the locally computed txid, not the relay's word.
      if (relayed.data.txid !== built.txid) {
        setError(
          `Relay reported a different txid (${relayed.data.txid}) than your browser computed. Showing yours.`,
        );
      }
      setReceipt({ txid: built.txid, kind: form.mode });
      setForm(null);

      // Our own spend advanced the chain: rescan the new blocks so the
      // change note is spendable and the spent notes disappear.
      setStage("Updating your holdings…");
      await scan();
    } catch (spendError) {
      setError(spendError instanceof Error ? spendError.message : String(spendError));
    } finally {
      setStage(null);
    }
  }, [call, form, seed, scan, engineThreads, provingReady]);

  if (!enabled) return null;

  // Whole units, within what the engine can build change for.
  const amountProblem = form && form.amount.trim() !== "" ? unitsProblem(form.amount) : null;
  const canSpend =
    form !== null &&
    parseUnits(form.amount) !== null &&
    (form.mode === "burn" || form.recipient.trim() !== "") &&
    !stage &&
    !scanning;

  return (
    <section className={`${card} rise`}>
      <h2 className={`${cardTitle} mb-3`}>Your holdings: transfer &amp; burn</h2>
      <p className="text-[13px] leading-relaxed text-neutral-500">
        The chain is scanned locally: raw blocks are public data, identical for every visitor, and
        the trial decryption happens in this page. The server never learns which notes are yours.
      </p>

      <div className="mt-3 flex flex-wrap items-center gap-3">
        <button
          type="button"
          data-testid="holdings-scan"
          className={ghostButton}
          onClick={scan}
          disabled={scanning || !!stage}
        >
          {wallet && wallet.scanned_height > 0 ? "Rescan the chain" : "Scan my holdings"}
        </button>
        {scanning && progress && (
          <span className="flex items-center gap-2 text-[13px] text-accent/90">
            <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-accent" />
            scanning block {progress.height} / {progress.tip}
          </span>
        )}
        {!scanning && wallet && progress && (
          <span className="font-data text-[13px] text-neutral-500">
            synced to block {wallet.scanned_height}
          </span>
        )}
      </div>

      {wallet && (
        <p className="font-data mt-3 flex items-center gap-2 break-all text-[13px] text-neutral-500">
          <span className="shrink-0 whitespace-nowrap">your address</span>{" "}
          <span data-testid="wallet-address" className="text-neutral-300">
            {wallet.address}
          </span>
          <CopyButton value={wallet.address} />
        </p>
      )}

      {wallet && wallet.scanned_height > 0 && wallet.holdings.length === 0 && (
        <p className="mt-3 text-[13px] text-neutral-500">
          Nothing spendable under this seed yet. Mint an asset above, or receive one at the address
          shown.
        </p>
      )}

      {wallet && wallet.holdings.length > 0 && (
        <ul className="mt-4 flex flex-col gap-2">
          {wallet.holdings.map((holding) => (
            <li
              key={holding.asset_id}
              className="rounded-md border border-ink/10 px-3.5 py-2.5"
              data-testid={`holding-${holding.asset_id.slice(0, 8)}`}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                {/* The name with its provenance, and beside it the issuer:
                    another key can seal the same name. */}
                <span className="flex min-w-0 flex-wrap items-baseline gap-x-2.5 gap-y-0.5 text-[13px]">
                  <Link
                    className="min-w-0 text-accent underline decoration-accent/30"
                    href={`/assets/${holding.asset_id}`}
                  >
                    {names[holding.asset_id]?.name ? (
                      <span
                        className={`break-words ${names[holding.asset_id]?.source === "envelope" ? "" : "italic"}`}
                        title={
                          names[holding.asset_id]?.source === "envelope"
                            ? undefined
                            : "Free-text label, not a sealed name"
                        }
                      >
                        {names[holding.asset_id]?.name}
                      </span>
                    ) : (
                      <span className="font-data break-all">{holding.asset_id.slice(0, 16)}…</span>
                    )}
                  </Link>
                  {holding.asset_id in names && (
                    <IssuerMark issuer={names[holding.asset_id]?.issuer} />
                  )}
                </span>
                <span className="font-data text-[13px] text-neutral-300">× {holding.amount}</span>
                <span className="flex gap-2">
                  <button
                    type="button"
                    data-testid="holding-transfer"
                    className={ghostButton}
                    onClick={() =>
                      setForm({
                        asset_id: holding.asset_id,
                        mode: "transfer",
                        recipient: "",
                        amount: "1",
                      })
                    }
                    disabled={!!stage || scanning}
                  >
                    Transfer
                  </button>
                  <button
                    type="button"
                    data-testid="holding-burn"
                    className={ghostButton}
                    onClick={() =>
                      setForm({
                        asset_id: holding.asset_id,
                        mode: "burn",
                        recipient: "",
                        amount: "1",
                      })
                    }
                    disabled={!!stage || scanning}
                  >
                    Burn
                  </button>
                </span>
              </div>

              {form && form.asset_id === holding.asset_id && (
                <div className="mt-3 flex flex-col gap-2.5 border-t border-ink/[0.06] pt-3">
                  {form.mode === "transfer" && (
                    <div className="flex flex-col gap-1.5">
                      <label className={label} htmlFor="spend-recipient">
                        Recipient (unified address)
                      </label>
                      <input
                        id="spend-recipient"
                        data-testid="spend-recipient"
                        className={input}
                        value={form.recipient}
                        onChange={(event) => setForm({ ...form, recipient: event.target.value })}
                        placeholder="u1…"
                        spellCheck={false}
                      />
                    </div>
                  )}
                  <div className="flex flex-wrap items-end gap-3">
                    <div className="flex flex-col gap-1.5">
                      <label className={label} htmlFor="spend-amount">
                        Amount
                      </label>
                      <input
                        id="spend-amount"
                        data-testid="spend-amount"
                        className={`${input} w-28`}
                        value={form.amount}
                        onChange={(event) => setForm({ ...form, amount: event.target.value })}
                        type="number"
                        inputMode="numeric"
                        min={1}
                        step={1}
                        aria-invalid={amountProblem !== null}
                      />
                    </div>
                    <button
                      type="button"
                      data-testid="spend-submit"
                      className={primaryButton}
                      onClick={spend}
                      disabled={!canSpend}
                    >
                      {form.mode === "transfer" ? "Transfer in my browser" : "Burn in my browser"}
                    </button>
                    <button
                      type="button"
                      className={ghostButton}
                      onClick={() => setForm(null)}
                      disabled={!!stage}
                    >
                      Cancel
                    </button>
                  </div>
                  {amountProblem && (
                    <p data-testid="spend-amount-problem" className="text-[13px] text-red-400">
                      {amountProblem}
                    </p>
                  )}
                  {form.mode === "burn" && (
                    <p className="text-[13px] leading-snug text-neutral-500">
                      Burning destroys the units permanently: the public supply decreases, on chain,
                      forever.
                    </p>
                  )}
                </div>
              )}
            </li>
          ))}
        </ul>
      )}

      {stage && (
        <p className="mt-3 flex items-center gap-2 text-[13px] text-accent/90">
          <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-accent" />
          {stage}
        </p>
      )}
      {receipt && (
        <div
          data-testid="spend-receipt"
          className="mt-4 rounded-md border border-emerald-400/25 p-3.5 text-[13px]"
        >
          <p className="flex flex-wrap items-center gap-2">
            <span className={stamp}>
              {receipt.kind === "transfer" ? "transferred" : "burned"} from your key
            </span>
            <span className="text-neutral-400">proof built on your machine, relayed as-is</span>
          </p>
          <p className="font-data mt-2 break-all text-neutral-400">
            txid <span className="text-emerald-300">{receipt.txid}</span>
          </p>
        </div>
      )}
      {error && <p className="mt-3 text-sm text-red-400">{error}</p>}
    </section>
  );
}
