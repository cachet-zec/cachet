"use client";

import { createContext, useContext, useEffect, useRef, useState } from "react";

import { api, problemMessage } from "@/lib/api";
import { useBrowserWallet } from "@/lib/browser-wallet";
import { scanToTip } from "@/lib/wallet-scan";

/** An offer made by this page: the swap slot it parks units in, and the message. */
export type MadeOffer = { slot: number; json: string };
/** Where it is listed on the board, and the token that manages it. */
export type Listing = { id: string; token: string };

type SwapMaker = {
  madeOffer: MadeOffer | null;
  setMadeOffer: (offer: MadeOffer | null) => void;
  listing: Listing | null;
  setListing: (listing: Listing | null) => void;
  status: string | null;
  setStatus: (status: string | null) => void;
  /** The chain holds the swap: a block, not the board, said so. */
  done: boolean;
  /**
   * The offer can no longer fill (expired, or countersigned and never
   * relayed in time): only cancelling it brings the units back.
   */
  stalled: boolean;
  /** The transaction this page countersigned, read from the take itself. */
  txid: string | null;
  /** The block holding it, once the chain shows it. */
  height: number | null;
  /** Forget the offer, after it was filled or cancelled. */
  clear: () => void;
  /** Bumped when the answering loop moved funds: wallets read the chain again. */
  fundsVersion: number;
  /** Takes answered or swaps filled since the swaps page was last looked at. */
  unseen: number;
  markSeen: () => void;
};

const SwapMakerContext = createContext<SwapMaker | null>(null);

/** Tell the maker through the system when the tab is not in view. */
function notify(body: string) {
  if (typeof document === "undefined" || document.visibilityState === "visible") return;
  if (typeof Notification === "undefined" || Notification.permission !== "granted") return;
  try {
    new Notification("Cachet swap", { body, tag: "cachet-swap" });
  } catch {
    // Some browsers allow notifications only from a service worker.
  }
}

/** How often the maker's page asks the board and the chain. */
const TICK_MS = 4_000;

/**
 * Blocks past the tip it was countersigned at that a swap can still land:
 * the swap engine signs nothing that expires later than the tip plus its
 * EXPIRY_DELTA (40) and EXPIRY_MARGIN (4), see server/crates/swap. Past
 * that, the chain refuses it for good.
 */
const SWAP_EXPIRY_BLOCKS = 44;

/** The block holding `txid`, or null while the chain does not show it in one. */
export async function blockHeightOf(txid: string): Promise<number | null> {
  const { data } = await api
    .GET("/api/v1/transactions/{txid}", { params: { path: { txid } } })
    .catch(() => ({ data: undefined }));
  return typeof data?.height === "number" ? data.height : null;
}

/** Ask once, from the click that posts an offer (a user gesture). */
export function askToNotify() {
  if (typeof Notification === "undefined" || Notification.permission !== "default") return;
  void Notification.requestPermission().catch(() => undefined);
}

/**
 * The maker's side of a listed offer, kept above the pages: the page that
 * answers takes with the maker's keys is any page of this tab, not only
 * the swaps page. The keys stay where they are, in the browser wallet's
 * memory; nothing is stored, and a reload still forgets the offer (it
 * comes down from the board a minute later; the units stay in their slot).
 */
export function SwapMakerProvider({ children }: { children: React.ReactNode }) {
  const { call, seed } = useBrowserWallet();
  const [madeOffer, setMadeOffer] = useState<MadeOffer | null>(null);
  const [listing, setListingState] = useState<Listing | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const [stalled, setStalled] = useState(false);
  const [txid, setTxid] = useState<string | null>(null);
  const [height, setHeight] = useState<number | null>(null);
  const [fundsVersion, setFundsVersion] = useState(0);
  const [unseen, setUnseen] = useState(0);
  const answeredTake = useRef<number | null>(null);
  // Posting the offer again on a newer root (the board said it went stale).
  const reposting = useRef(false);
  // The swap this page countersigned, and the tip it signed at: from then
  // on only the chain says how the offer ended. Kept outside the answering
  // loop, so a restart of the loop does not forget it.
  const countersigned = useRef<{ txid: string | null; tip: number } | null>(null);

  // A new listing, or none, starts with nothing stalled.
  const setListing = (next: Listing | null) => {
    setStalled(false);
    setListingState(next);
  };

  const clear = () => {
    setMadeOffer(null);
    setListing(null);
    setStatus(null);
    setDone(false);
    setTxid(null);
    setHeight(null);
    answeredTake.current = null;
    countersigned.current = null;
  };

  // Another seed is another wallet: its offer is not this one.
  useEffect(clear, [seed]);

  // Answer takes as they arrive: the engine checks each against the offer
  // before signing, so answering is safe unattended.
  useEffect(() => {
    if (!listing || !madeOffer) return;
    answeredTake.current = null;
    const headers = { "x-swap-token": listing.token };
    const path = { id: listing.id };
    let stopped = false;
    // Nothing more can happen to the offer without the maker: say what,
    // and point at the Cancel that brings the units back.
    const stall = (message: string) => {
      stopped = true;
      setStalled(true);
      setStatus(message);
      notify(message);
    };
    // Once countersigned, the board is no witness: `closed` is the taker's
    // word, and a taker can close without ever relaying. The chain says
    // whether the swap landed, and its tip says when it no longer can.
    const follow = async (signed: { txid: string | null; tip: number }) => {
      // The tip first: a block at or below it that holds the swap is then
      // seen by the lookup that follows.
      const chain = await api.GET("/api/v1/chain");
      if (chain.error) throw new Error(problemMessage(chain.error));
      const landedAt = signed.txid ? await blockHeightOf(signed.txid) : null;
      if (landedAt !== null) {
        stopped = true;
        setHeight(landedAt);
        setStatus("Swapped in one transaction.");
        setDone(true);
        setUnseen((count) => count + 1);
        setFundsVersion((version) => version + 1);
        notify(`Your offer was filled: the swap is in block ${landedAt.toLocaleString("en-US")}.`);
        return;
      }
      if (chain.data.tip_height > signed.tip + SWAP_EXPIRY_BLOCKS) {
        stall(
          signed.txid
            ? "The taker never relayed the countersigned swap, and it has expired: nothing moved. Cancel the offer to get the units back."
            : "The countersigned swap has expired, and this page could not read its transaction id to see whether it landed first. Scan your holdings: units still in the swap slot mean it did not, and Cancel brings them back.",
        );
        return;
      }
      const board = await api.GET("/api/v1/swaps/{id}", { params: { path } });
      setStatus(
        board.data?.status === "closed"
          ? "Countersigned; waiting for the swap on chain…"
          : "Countersigned. Waiting for the taker to relay the swap…",
      );
    };
    const tick = async () => {
      const signed = countersigned.current;
      if (signed) {
        await follow(signed);
        return;
      }
      const board = await api.GET("/api/v1/swaps/{id}", { params: { path } });
      // Closed or expired before this page countersigned anything: no swap
      // can have happened, and nobody can take the offer any more.
      if (board.data?.status === "closed") {
        stall(
          "The board closed this offer before this page countersigned anything: nothing was swapped. Cancel it to get the units back.",
        );
        return;
      }
      if (board.data?.status === "expired" || board.response.status === 404) {
        stall(
          "Your offer expired on the board before anyone took it: nothing was swapped. Cancel it to get the units back.",
        );
        return;
      }
      // Takers' wallets build on the roots of their last 100 blocks: an
      // offer older than that cannot be taken. The board takes it down a
      // little before; this page puts the same units up again on the
      // chain's current root, and withdraws the old listing.
      if (board.data?.status === "stale") {
        if (reposting.current) return;
        reposting.current = true;
        setStatus(
          "Your offer got too old for takers' wallets: posting it again on a recent block…",
        );
        try {
          const trimmed = seed.trim();
          await scanToTip(call, trimmed);
          const asked = JSON.parse(madeOffer.json) as { want_asset: string; want_amount: number };
          const json = await call<string>("swap_make_offer", {
            seed: trimmed,
            slot: madeOffer.slot,
            want_asset: asked.want_asset,
            want_amount: asked.want_amount,
          });
          const posted = await api.POST("/api/v1/swaps", { body: { offer: json } });
          if (posted.error) throw new Error(problemMessage(posted.error));
          await api
            .DELETE("/api/v1/swaps/{id}", { params: { path }, headers })
            .catch(() => undefined);
          stopped = true;
          answeredTake.current = null;
          setMadeOffer({ slot: madeOffer.slot, json });
          setStalled(false);
          setListingState({ id: posted.data.id, token: posted.data.maker_token });
          setStatus("Listed again on a recent block. Takers are answered from this tab.");
        } catch (failure) {
          stall(
            `Your offer got too old for takers, and posting it again failed (${failure instanceof Error ? failure.message : String(failure)}). Cancel it to get the units back.`,
          );
        } finally {
          reposting.current = false;
        }
        return;
      }
      const take = await api.GET("/api/v1/swaps/{id}/take", { params: { path }, headers });
      const takenAt = take.data?.taken_at;
      if (!take.data?.take || takenAt === null || takenAt === undefined) return;
      if (answeredTake.current === takenAt) return;
      // The engine signs only a swap that expires as soon as one built at
      // this tip would: signed, it is the taker's to relay until then. Read
      // before the take counts as answered, so a chain that does not answer
      // leaves it for the next pass instead of refusing it.
      const chain = await api.GET("/api/v1/chain");
      if (chain.error) throw new Error(problemMessage(chain.error));
      answeredTake.current = takenAt;
      setStatus("A taker answered: checking their transaction against your offer…");
      notify("A taker answered your offer: checking it and countersigning.");
      try {
        const signed = await call<string>("swap_countersign", {
          seed: seed.trim(),
          slot: madeOffer.slot,
          offer: madeOffer.json,
          take: take.data.take,
          tip_height: chain.data.tip_height,
        });
        const posted = await api.POST("/api/v1/swaps/{id}/countersignature", {
          params: { path },
          headers,
          body: { countersignature: signed, taken_at: takenAt },
        });
        if (posted.error) throw new Error(problemMessage(posted.error));
        // The id the swap will have: a v6 txid leaves proofs and
        // signatures out, so the take already fixes it.
        const signedTxid = await call<string>("swap_take_txid", { take: take.data.take }).catch(
          () => null,
        );
        countersigned.current = { txid: signedTxid, tip: chain.data.tip_height };
        setTxid(signedTxid);
        setStatus("Countersigned. Waiting for the taker to relay the swap…");
      } catch (refusal) {
        // Refused: release it, so the offer reopens now rather than after
        // the hold, for a taker whose swap does pay.
        await api
          .DELETE("/api/v1/swaps/{id}/take", { params: { path }, headers })
          .catch(() => undefined);
        setStatus(
          `Refused a take: ${refusal instanceof Error ? refusal.message : String(refusal)}. Still listed.`,
        );
      }
    };
    // One pass at a time: the next is scheduled when this one is over, so a
    // slow countersignature or chain answer never runs beside another.
    let timer: ReturnType<typeof setTimeout> | undefined;
    const next = () => {
      timer = setTimeout(async () => {
        try {
          await tick();
        } catch (failure) {
          if (!stopped) {
            const reason = failure instanceof Error ? failure.message : String(failure);
            setStatus(
              countersigned.current
                ? `Countersigned, but the registry is unreachable right now (${reason}). Retrying…`
                : `Listed, but the board is unreachable right now (${reason}). Retrying…`,
            );
          }
        }
        if (!stopped) next();
      }, TICK_MS);
    };
    next();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [listing, madeOffer, call, seed]);

  // Leaving with an offer up takes it off the board: say so before.
  useEffect(() => {
    if (!listing || done) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
    };
    addEventListener("beforeunload", warn);
    return () => removeEventListener("beforeunload", warn);
  }, [listing, done]);

  return (
    <SwapMakerContext.Provider
      value={{
        madeOffer,
        setMadeOffer,
        listing,
        setListing,
        status,
        setStatus,
        done,
        stalled,
        txid,
        height,
        clear,
        fundsVersion,
        unseen,
        markSeen: () => setUnseen(0),
      }}
    >
      {children}
    </SwapMakerContext.Provider>
  );
}

export function useSwapMaker(): SwapMaker {
  const maker = useContext(SwapMakerContext);
  if (!maker) throw new Error("useSwapMaker outside SwapMakerProvider");
  return maker;
}
