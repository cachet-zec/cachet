"use client";

import { useQuery } from "@tanstack/react-query";
import Link from "next/link";

import { CopyButton } from "@/components/copy-button";
import { SealedText } from "@/components/sealed-text";
import { envelopeHash, fetchKept, loadSealedContent } from "@/lib/kept";
import { safeImageDataUri, sealedName } from "@/lib/sealed-name";
import { primaryButton, stampNotable } from "@/lib/ui";

/**
 * Shown where an asset used to be. The chain this registry follows does
 * not carry it, but the registry kept what was sealed into its id, so the
 * issuer can bring the same asset id back.
 *
 * When the registry keeps nothing for this id, the page's own "not found"
 * (`fallback`) says all there is to say. What is shown was hashed in this
 * browser against the kept description first, but the kept description is
 * not derived back to the asset id (no issuer key on chain to do it with):
 * the page says so.
 */
export function KeptAsset({
  assetId,
  fallback,
}: {
  assetId: string;
  /** What the page says when nothing is kept for this id. */
  fallback: React.ReactNode;
}) {
  const kept = useQuery({
    queryKey: ["kept", assetId],
    queryFn: () => fetchKept(assetId),
    retry: false,
  });
  const remintable = kept.data ? envelopeHash(kept.data.description) !== null : false;
  const sealed = useQuery({
    queryKey: ["kept", assetId, "sealed"],
    enabled: remintable,
    queryFn: () => loadSealedContent(kept.data!.description),
    retry: false,
  });

  if (kept.isPending) return null;
  if (kept.isError) {
    return (
      <p className="mt-6 text-sm text-red-400">
        The registry did not answer. This says nothing about the asset: try again in a moment.
      </p>
    );
  }
  if (!kept.data) return fallback;
  const image = sealed.data?.imageDataUri ? safeImageDataUri(sealed.data.imageDataUri) : null;

  return (
    <article data-testid="kept-asset" className="mt-6">
      <p className="font-data text-sm text-accent">No longer on this chain</p>
      <h1 className="font-display mt-2 text-4xl font-medium leading-[1.08] text-neutral-50 [overflow-wrap:anywhere] sm:text-5xl">
        {/* read here from the kept description, cleaned; never the registry's own field */}
        {sealedName(kept.data.description).name}
      </h1>
      {/* Nothing on chain, so no issuer key to derive the asset id from:
          unlike an asset page, this one cannot tie what it shows to the id. */}
      <div className="mt-4 flex flex-wrap items-center gap-2">
        <span
          data-testid="kept-not-derived"
          className={stampNotable}
          title="The asset id was not recomputed from this content: there is no issuer key on this chain to recompute it with."
        >
          as kept by this registry; not re-derived
        </span>
      </div>
      <p className="mt-3 max-w-prose text-sm leading-relaxed text-neutral-400">
        Name, text and image are the registry&apos;s word. Any text and image do hash to the kept
        description, but nothing here derives that description back to this asset id: there is no
        issuer key on this chain to do it with.
      </p>
      <p className="mt-4 max-w-prose text-base leading-relaxed text-neutral-300">
        The test network was reset, and a reset takes every asset with it. This registry kept what
        was sealed into this asset&apos;s id. Minted again with the same seed, this content gives
        the same asset id.
      </p>

      <div className="mt-8 grid gap-8 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)] md:gap-10">
        {image && (
          // eslint-disable-next-line @next/next/no-img-element
          <img
            src={image}
            alt=""
            className="aspect-square w-full border border-line-strong bg-ground object-cover"
          />
        )}
        <div className="min-w-0">
          {sealed.data?.description && <SealedText text={sealed.data.description} />}
          {sealed.isError && (
            <p className="text-sm text-red-400">{(sealed.error as Error).message}</p>
          )}
          {!remintable && (
            <p className="max-w-prose text-sm leading-relaxed text-neutral-400">
              Its description was free text, not a Cachet seal: it is kept, but the mint page cannot
              sign it as it is.
            </p>
          )}

          <div className="mt-6 flex items-start gap-3">
            <span className="font-data break-all text-sm leading-relaxed text-neutral-400">
              {assetId}
            </span>
            <CopyButton value={assetId} />
          </div>

          {sealed.data && (
            <Link
              href={`/mint?remint=${assetId}`}
              data-testid="kept-remint"
              className={`${primaryButton} mt-6 inline-block`}
            >
              Mint it again
            </Link>
          )}
        </div>
      </div>
    </article>
  );
}
