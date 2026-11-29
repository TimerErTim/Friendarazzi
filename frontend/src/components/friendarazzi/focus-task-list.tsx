"use client";

import { ArrowRight, Pin, X } from "lucide-react";

import type { BoardTileView } from "@/api/friendarazzi-api";
import { Button } from "@/components/ui/button";

export type FocusTaskEntry = {
  key: string;
  tile: BoardTileView;
  gameTitle?: string;
  onCapture: () => void;
  onUnpin: () => void;
};

/**
 * Concise, visually highlighted list of pinned hunt tasks shared across Home
 * and ActivePlayPhase under the dedicated "Fokus" tab.
 */
export function FocusTaskList({
  entries,
  hasAnyPinned = entries.length > 0,
  searchQuery = "",
  onSwitchToTargets,
}: {
  entries: readonly FocusTaskEntry[];
  hasAnyPinned?: boolean;
  searchQuery?: string;
  onSwitchToTargets?: () => void;
}) {
  const trimmedQuery = searchQuery.trim();

  if (entries.length === 0) {
    if (hasAnyPinned && trimmedQuery) {
      return (
        <div className="brutal-shadow-sm rounded-md border-2 border-info bg-surface p-5 text-center">
          <p className="text-sm font-bold text-ink">
            Keine angehefteten Aufträge für „{trimmedQuery}“ gefunden.
          </p>
          <p className="mt-1 text-xs font-medium text-secondary">
            Passe den Suchbegriff an oder wechsle zu „Brett“ oder „Nach Ziel“.
          </p>
        </div>
      );
    }

    return (
      <div className="brutal-shadow-sm rounded-md border-2 border-info bg-surface p-5 text-center">
        <p className="inline-flex items-center gap-1.5 font-display text-sm tracking-tight text-ink">
          <Pin
            className="size-4 rotate-45 fill-info text-info"
            aria-hidden="true"
          />
          <span>Noch keine Aufträge im Fokus</span>
        </p>
        <p className="mx-auto mt-1 max-w-sm text-xs font-medium text-secondary">
          Hefte Aufträge über „Nach Ziel“ oder beim Antippen einer Kachel an.
        </p>
        {onSwitchToTargets ? (
          <div className="mt-3 flex justify-center">
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={onSwitchToTargets}
            >
              <span>Zu „Nach Ziel“ wechseln</span>
              <ArrowRight className="size-4" aria-hidden="true" />
            </Button>
          </div>
        ) : null}
      </div>
    );
  }

  return (
    <div className="brutal-shadow overflow-hidden rounded-md border-[2.5px] border-info bg-surface">
      <div className="flex items-center justify-between gap-2 border-b-2 border-info bg-info/15 px-3.5 py-2">
        <span className="inline-flex items-center gap-1.5 font-display text-xs tracking-wider text-ink uppercase">
          <Pin
            className="size-3.5 rotate-45 fill-info text-info"
            aria-hidden="true"
          />
          <span>Fokus-Liste</span>
        </span>
        <span className="font-mono text-xs font-bold text-info tabular-nums">
          {entries.length}
        </span>
      </div>

      <ul className="divide-y divide-info/25 bg-info/5">
        {entries.map((entry) => (
          <li
            key={entry.key}
            className="flex items-center gap-1 pr-1.5 transition-colors hover:bg-info/10"
          >
            <button
              type="button"
              aria-label={`${entry.tile.targetUser.displayName}: ${entry.tile.promptText} (Foto aufnehmen)`}
              onClick={entry.onCapture}
              className="flex min-h-11 min-w-0 flex-1 cursor-pointer items-baseline gap-2.5 py-2 pr-1 pl-3.5 text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-focus"
            >
              <span
                className="mt-1.5 size-1.5 shrink-0 self-start rounded-full bg-info"
                aria-hidden="true"
              />
              <span className="min-w-0 flex-1 text-sm leading-snug text-ink">
                <span className="font-mono text-xs font-bold text-info uppercase">
                  {entry.tile.targetUser.displayName}
                </span>
                <span className="mx-1.5 text-secondary" aria-hidden="true">
                  ·
                </span>
                <span className="font-semibold">{entry.tile.promptText}</span>
                {entry.gameTitle ? (
                  <span className="ml-1.5 font-mono text-[11px] font-medium text-secondary">
                    ({entry.gameTitle})
                  </span>
                ) : null}
              </span>
            </button>

            <button
              type="button"
              aria-label={`Auftrag „${entry.tile.promptText}“ aus Fokus entfernen`}
              title="Aus Fokus entfernen"
              onClick={entry.onUnpin}
              className="relative inline-flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-sm text-secondary transition-colors before:absolute before:-inset-1.5 before:content-[''] hover:bg-info/15 hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
            >
              <X className="size-3.5" aria-hidden="true" />
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
