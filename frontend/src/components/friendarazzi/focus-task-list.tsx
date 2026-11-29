"use client";

import { ArrowRight, Camera, Pin, X } from "lucide-react";

import type { BoardTileView } from "@/api/friendarazzi-api";
import { PlayerAvatar } from "@/components/friendarazzi/player-avatar";
import { Button } from "@/components/ui/button";

export type FocusTaskEntry = {
  key: string;
  tile: BoardTileView;
  gameTitle?: string;
  onCapture: () => void;
  onUnpin: () => void;
};

/**
 * Visually highlighted quick-draw list of pinned hunt tasks shared across Home
 * and single-match ActivePlayPhase under the dedicated "Fokus" tab.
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
        <div className="brutal-shadow-sm rounded-md border-2 border-info bg-info/10 p-6 text-center">
          <p className="text-sm font-bold text-ink">
            Keine angehefteten Aufträge für „{trimmedQuery}“ gefunden.
          </p>
          <p className="mt-1 text-xs font-medium text-secondary">
            Passe den Suchbegriff an oder wechsle zurück zu „Brett“ oder „Nach
            Ziel“.
          </p>
        </div>
      );
    }

    return (
      <div className="brutal-shadow-sm rounded-md border-[2.5px] border-info bg-info/10 p-6 text-center">
        <span className="brutal-shadow-sm mx-auto mb-3 inline-flex size-10 items-center justify-center rounded-sm border-2 border-info bg-surface">
          <Pin
            className="size-5 rotate-45 fill-info text-info"
            aria-hidden="true"
          />
        </span>
        <p className="font-display text-base tracking-tight text-ink">
          Noch keine Aufträge im Fokus
        </p>
        <p className="mx-auto mt-1 max-w-md text-xs leading-relaxed font-medium text-secondary sm:text-sm">
          Hefte Aufträge über „Nach Ziel“ oder direkt beim Öffnen einer Kachel
          an – dann stehen sie hier als griffbereite Merkliste bereit.
        </p>
        {onSwitchToTargets ? (
          <div className="mt-4 flex justify-center">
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
    <div className="brutal-shadow space-y-3 rounded-md border-[2.5px] border-info bg-info/10 p-3 sm:p-4">
      <div className="flex items-center justify-between gap-2 px-0.5">
        <div className="flex items-center gap-2">
          <span className="inline-flex size-7 items-center justify-center rounded-sm border-2 border-info bg-surface">
            <Pin
              className="size-3.5 rotate-45 fill-info text-info"
              aria-hidden="true"
            />
          </span>
          <div>
            <p className="font-display text-sm tracking-tight text-ink uppercase">
              Fokus-Liste
            </p>
            <p className="text-[11px] font-medium text-secondary">
              Tippen zum Fotografieren
            </p>
          </div>
        </div>
        <span className="rounded-sm border-2 border-info bg-surface px-2.5 py-0.5 font-mono text-xs font-bold text-info tabular-nums">
          {entries.length}
        </span>
      </div>

      <ul className="space-y-2.5">
        {entries.map((entry) => (
          <li
            key={entry.key}
            className="brutal-shadow-sm flex items-stretch overflow-hidden rounded-sm border-2 border-l-[6px] border-info bg-surface transition-transform"
          >
            <button
              type="button"
              aria-label={`${entry.tile.targetUser.displayName}: ${entry.tile.promptText} (Foto aufnehmen)`}
              onClick={entry.onCapture}
              className="flex min-h-14 min-w-0 flex-1 cursor-pointer items-center justify-between gap-3 px-3 py-2.5 text-left transition-colors hover:bg-primary-subtle/50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-focus"
            >
              <div className="flex min-w-0 flex-1 items-center gap-2.5">
                <PlayerAvatar user={entry.tile.targetUser} size="sm" />
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="rounded-[2px] border border-strong bg-primary px-1.5 py-0.5 font-mono text-[10px] leading-none font-bold text-primary-foreground uppercase">
                      {entry.tile.targetUser.displayName}
                    </span>
                    {entry.gameTitle ? (
                      <span className="truncate font-mono text-[11px] font-bold text-info">
                        {entry.gameTitle}
                      </span>
                    ) : null}
                  </div>
                  <p className="text-sm leading-snug font-bold text-ink">
                    {entry.tile.promptText}
                  </p>
                </div>
              </div>
              <span className="inline-flex size-9 shrink-0 items-center justify-center rounded-sm border-2 border-strong bg-primary text-primary-foreground">
                <Camera className="size-4" aria-hidden="true" />
              </span>
            </button>

            <button
              type="button"
              aria-label={`Auftrag „${entry.tile.promptText}“ aus Fokus entfernen`}
              title="Aus Fokus entfernen"
              onClick={entry.onUnpin}
              className="inline-flex min-h-11 min-w-11 shrink-0 cursor-pointer items-center justify-center border-l-2 border-info bg-info/10 px-2.5 text-ink transition-colors hover:bg-info/25 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-focus"
            >
              <X className="size-4" aria-hidden="true" />
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
