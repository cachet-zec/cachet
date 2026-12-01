"use client";

import { useId, useMemo, useRef, useState } from "react";

import { AssetThumb, AssetTitle, type ListedAsset, shortId } from "@/components/asset-chip";
import { IssuerMark } from "@/components/issuer-mark";
import { nameCounts, sameNameCount } from "@/lib/homonyms";
import { input } from "@/lib/ui";

/** What the picker knows of an asset, from the registry's listing. */
export type PickableAsset = ListedAsset;

const MAX_SHOWN = 8;
const isAssetId = (text: string) => /^[0-9a-f]{64}$/.test(text);

/** Same height as the plain inputs beside it, so a row lines up. */
export const FIELD_HEIGHT = "h-12";

/**
 * Choose an asset by name from a list, or paste its id. The registry's
 * listing is the one the page already holds (the same request for every
 * visitor), so searching tells the registry nothing.
 *
 * `assets` comes in chain order, oldest first: among names of the same
 * standing, the first minted is offered first, so a newer asset taking an
 * older one's name never pushes it down. Every option shows its issuer, and
 * a name more than one asset carries says so.
 */
export function AssetPicker({
  id,
  testId,
  value,
  onChange,
  assets,
  exclude,
  loading = false,
  detail,
  placeholder = "search a name, or paste an asset id",
  showAll = false,
  empty = "No asset by that name here. Paste its 64-character id instead.",
}: {
  id: string;
  testId: string;
  /** The chosen asset id, or "" for none. */
  value: string;
  onChange: (assetId: string) => void;
  assets: PickableAsset[];
  /** An asset not to offer (the one being given). */
  exclude?: string;
  /** The listing has not arrived yet. */
  loading?: boolean;
  /** The second line under a name; the asset id by default. */
  detail?: (asset: PickableAsset) => string;
  placeholder?: string;
  /** Before anything is typed, list every asset instead of sealed names only. */
  showAll?: boolean;
  /** Said when a search finds nothing. */
  empty?: string;
}) {
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listId = useId();
  const counts = useMemo(() => nameCounts(assets), [assets]);
  const second = (asset: PickableAsset) =>
    detail ? detail(asset) : `${shortId(asset.asset_id)}${asset.finalized ? ", sealed" : ""}`;
  // The name, and how many assets carry it when it is not the only one.
  const firstLine = (asset: PickableAsset | undefined) => {
    const shared = sameNameCount(asset, counts);
    return (
      <span className="flex min-w-0 items-baseline gap-2">
        <span className="truncate text-sm">
          <AssetTitle asset={asset} />
        </span>
        {shared > 1 && (
          <span className="font-data shrink-0 text-[12px] text-accent">
            {shared} with this name
          </span>
        )}
      </span>
    );
  };
  // The issuer, then the detail.
  const secondLine = (asset: PickableAsset) => (
    <span className="font-data flex min-w-0 items-center gap-2.5 text-[12px] text-neutral-500">
      <IssuerMark issuer={asset.issuer} className="shrink-0" />
      <span className="truncate">{second(asset)}</span>
    </span>
  );

  const chosen = value.trim().toLowerCase();
  if (isAssetId(chosen)) {
    const asset = assets.find((candidate) => candidate.asset_id === chosen);
    return (
      <div
        data-testid={`${testId}-chosen`}
        className={`${FIELD_HEIGHT} flex items-center gap-3 rounded-md border border-ink/10 bg-shade/30 px-2.5 shadow-field`}
        title={chosen}
      >
        <AssetThumb asset={asset} id={chosen} />
        <span className="flex min-w-0 flex-1 flex-col leading-tight">
          {firstLine(asset)}
          {asset ? (
            secondLine(asset)
          ) : (
            <span className="font-data truncate text-[12px] text-neutral-500">
              {shortId(chosen)}
            </span>
          )}
        </span>
        <button
          type="button"
          className="shrink-0 rounded-sm px-1.5 py-1 text-[13px] text-neutral-400 transition hover:text-accent"
          onClick={() => {
            onChange("");
            setQuery("");
            setOpen(true);
            setTimeout(() => inputRef.current?.focus(), 0);
          }}
        >
          change
        </button>
      </div>
    );
  }

  const needle = query.trim().toLowerCase();
  const matches = assets
    .filter((asset) => asset.asset_id !== exclude)
    .filter((asset) =>
      needle === ""
        ? showAll || asset.name_source === "envelope"
        : asset.display_name?.toLowerCase().includes(needle) || asset.asset_id.startsWith(needle),
    )
    // Sealed names first, then labels, then the rest; chain order inside,
    // oldest first (the order `assets` comes in), never newest first.
    .map((asset, order) => ({ asset, order }))
    .sort((a, b) => rank(a.asset.name_source) - rank(b.asset.name_source) || a.order - b.order)
    .slice(0, MAX_SHOWN)
    .map(({ asset }) => asset);
  const shown = open && matches.length > 0;

  const choose = (assetId: string) => {
    onChange(assetId);
    setQuery("");
    setOpen(false);
  };

  return (
    <div className="relative">
      <input
        ref={inputRef}
        id={id}
        data-testid={testId}
        className={`${input} ${FIELD_HEIGHT} font-data`}
        role="combobox"
        aria-expanded={shown}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={shown ? `${listId}-${active}` : undefined}
        value={query}
        placeholder={placeholder}
        spellCheck={false}
        autoComplete="off"
        onFocus={() => setOpen(true)}
        onBlur={() => setTimeout(() => setOpen(false), 120)}
        onChange={(event) => {
          const text = event.target.value;
          // A whole id, pasted or typed: that is the choice.
          if (isAssetId(text.trim().toLowerCase())) {
            choose(text.trim().toLowerCase());
            return;
          }
          setQuery(text);
          setActive(0);
          setOpen(true);
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" && matches.length > 0) {
            event.preventDefault();
            setOpen(true);
            setActive((current) => (current + 1) % matches.length);
          } else if (event.key === "ArrowUp" && matches.length > 0) {
            event.preventDefault();
            setActive((current) => (current - 1 + matches.length) % matches.length);
          } else if (event.key === "Enter" && shown) {
            event.preventDefault();
            const pick = matches[active];
            if (pick) choose(pick.asset_id);
          } else if (event.key === "Escape") {
            setOpen(false);
          }
        }}
      />
      {shown && (
        <ul
          id={listId}
          role="listbox"
          className="absolute inset-x-0 top-full z-20 mt-1 max-h-80 overflow-y-auto rounded-md border border-line-strong bg-surface py-1 shadow-popover"
        >
          {matches.map((asset, index) => (
            <li
              key={asset.asset_id}
              id={`${listId}-${index}`}
              role="option"
              aria-selected={index === active}
              data-testid={`${testId}-option`}
              className={`flex cursor-pointer items-center gap-3 px-2.5 py-1.5 ${
                index === active ? "bg-accent/[0.08]" : "hover:bg-ink/[0.03]"
              }`}
              onMouseEnter={() => setActive(index)}
              // mousedown, before the input's blur closes the list
              onMouseDown={(event) => {
                event.preventDefault();
                choose(asset.asset_id);
              }}
            >
              <AssetThumb asset={asset} id={asset.asset_id} />
              <span className="flex min-w-0 flex-1 flex-col leading-tight">
                {firstLine(asset)}
                {secondLine(asset)}
              </span>
            </li>
          ))}
        </ul>
      )}
      {open && needle !== "" && matches.length === 0 && (
        <p className="mt-1.5 text-[13px] text-neutral-500">
          {loading ? "Loading the registry's names…" : empty}
        </p>
      )}
    </div>
  );
}

const RANK: Record<string, number> = { envelope: 0, free_text: 1 };
function rank(source: string | null | undefined): number {
  return source ? (RANK[source] ?? 2) : 2;
}
