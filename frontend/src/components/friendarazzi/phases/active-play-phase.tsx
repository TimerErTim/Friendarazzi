"use client";

import {
  Camera,
  ChevronDown,
  ChevronUp,
  Clock,
  Download,
  RefreshCw,
  Search,
  Shield,
  Trash2,
  Users,
  WifiOff,
  XCircle,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { apiErrorMessage } from "@/api/errors";
import {
  type BoardTileView,
  type CaptureFeedItem,
  type GameDetail,
  GameStatus,
  type PlayerBadge,
  VisibilityMode,
} from "@/api/friendarazzi-api";
import { useBenutzerQuery, useFriendarazziMutations } from "@/api/hooks";
import { BingoBoard } from "@/components/friendarazzi/bingo-board";
import { CaptureTileDialog } from "@/components/friendarazzi/capture-tile-dialog";
import { formatDeadlineShort } from "@/components/friendarazzi/draft-deadline-picker";
import { FocusTaskList } from "@/components/friendarazzi/focus-task-list";
import { HuntViewToggle } from "@/components/friendarazzi/hunt-view-toggle";
import { AuthenticatedImage } from "@/components/friendarazzi/media-image";
import { PhotoLightbox } from "@/components/friendarazzi/photo-lightbox";
import { PlayerBadgeLink } from "@/components/friendarazzi/player-avatar";
import { QuickCaptureSheet } from "@/components/friendarazzi/quick-capture-sheet";
import { TargetGroupedBoard } from "@/components/friendarazzi/target-grouped-board";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { CalloutNote, CodeTag } from "@/components/ui/brutal-elements";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { SearchInput } from "@/components/ui/search-input";
import { Skeleton } from "@/components/ui/skeleton";
import {
  dismissCaptureCoachMark,
  filterTileMatches,
  type HuntViewMode,
  hasDismissedCaptureCoachMark,
  loadHuntViewMode,
  loadPinnedTiles,
  saveHuntViewMode,
  savePinnedTiles,
  togglePinnedTile,
} from "@/lib/board-grouping";
import { newestCapturesFirst } from "@/lib/capture-feed";
import { cn } from "@/lib/cn";
import type { CachedBoardTile } from "@/lib/offline-capture-queue";
import { useGameCountdown } from "@/lib/use-game-countdown";
import { useOfflineCaptureQueue } from "@/lib/use-offline-capture-queue";

function formatEndRemaining(seconds: number): string {
  if (seconds < 60) return `${seconds} Sek.`;
  const mins = Math.ceil(seconds / 60);
  if (mins < 60) return `${mins} Min.`;
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  return remMins > 0 ? `${hrs} Std. ${remMins} Min.` : `${hrs} Std.`;
}

const INITIAL_FEED_ITEMS = 3;

export function ActivePlayPhase({
  game,
  initialCaptureId = null,
  onConsumeInitialCapture,
  initialTileId = null,
  onConsumeInitialTile,
}: {
  game: GameDetail;
  initialCaptureId?: string | null;
  onConsumeInitialCapture?: () => void;
  initialTileId?: string | null;
  onConsumeInitialTile?: () => void;
}) {
  const me = useBenutzerQuery();
  const mutations = useFriendarazziMutations();
  const queue = useOfflineCaptureQueue(game);
  const [selectedTile, setSelectedTile] = useState<BoardTileView | null>(null);
  const [quickSheetOpen, setQuickSheetOpen] = useState(false);
  const [initialTrayId, setInitialTrayId] = useState<string | null>(null);
  const [lightboxCapture, setLightboxCapture] =
    useState<CaptureFeedItem | null>(null);
  const [mobileFeedOpen, setMobileFeedOpen] = useState(false);
  const [showAllFeed, setShowAllFeed] = useState(false);
  const [viewMode, setViewMode] = useState<HuntViewMode>(() =>
    loadHuntViewMode(),
  );
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [pinnedTileIds, setPinnedTileIds] = useState<string[]>(() =>
    loadPinnedTiles(game.id),
  );
  const [coachDismissed, setCoachDismissed] = useState(() =>
    hasDismissedCaptureCoachMark(),
  );
  const [abandonConfirmOpen, setAbandonConfirmOpen] = useState(false);
  const [transferTarget, setTransferTarget] = useState<PlayerBadge | null>(
    null,
  );
  const [syncedAtMs, setSyncedAtMs] = useState(() => Date.now());
  const openedCaptureRef = useRef<string | null>(null);
  const openedTileRef = useRef<string | null>(null);
  const isHost = me.data?.id === game.hostUserId;

  useEffect(() => {
    if (game.serverNow) {
      setSyncedAtMs(Date.now());
    }
  }, [game.serverNow]);

  const endsInSeconds = useGameCountdown(
    game.endsAt,
    game.serverNow,
    syncedAtMs,
  );

  useEffect(() => {
    setPinnedTileIds(loadPinnedTiles(game.id));
  }, [game.id]);

  useEffect(() => {
    if (!initialCaptureId || openedCaptureRef.current === initialCaptureId) {
      return;
    }
    const found = game.feed.find((item) => item.id === initialCaptureId);
    if (found) {
      openedCaptureRef.current = initialCaptureId;
      setLightboxCapture(found);
    }
  }, [initialCaptureId, game.feed]);

  const board = game.myBoard;

  useEffect(() => {
    if (!initialTileId || openedTileRef.current === initialTileId || !board) {
      return;
    }
    const found = board.tiles.find(
      (tile) => tile.id === initialTileId && !tile.isCaptured,
    );
    if (found) {
      openedTileRef.current = initialTileId;
      setSelectedTile(found);
    }
  }, [initialTileId, board]);

  const hasActiveFilter = searchQuery.trim().length > 0;

  const matchingTileIds = useMemo(() => {
    if (!board || !hasActiveFilter) return undefined;
    return new Set(
      board.tiles
        .filter((tile) => filterTileMatches(tile, { query: searchQuery }))
        .map((tile) => tile.id),
    );
  }, [board, hasActiveFilter, searchQuery]);

  const pinnedTiles = useMemo(() => {
    if (!board) return [];
    const tileById = new Map(board.tiles.map((tile) => [tile.id, tile]));
    return pinnedTileIds
      .map((id) => tileById.get(id))
      .filter((tile): tile is BoardTileView =>
        Boolean(tile && !tile.isCaptured),
      );
  }, [board, pinnedTileIds]);

  const pinnedTileSet = useMemo(
    () => new Set(pinnedTiles.map((tile) => tile.id)),
    [pinnedTiles],
  );

  const filteredPinnedTiles = useMemo(
    () =>
      pinnedTiles.filter((tile) =>
        filterTileMatches(tile, { query: searchQuery }),
      ),
    [pinnedTiles, searchQuery],
  );

  function handleViewModeChange(next: string) {
    if (next !== "grid" && next !== "list" && next !== "focus") return;
    setViewMode(next);
    saveHuntViewMode(next);
  }

  function handleTogglePinTile(tileId: string) {
    setPinnedTileIds((prev) => {
      const next = togglePinnedTile(prev, tileId);
      savePinnedTiles(game.id, next);
      return next;
    });
  }

  function handleTileCaptured(tileId: string) {
    if (pinnedTileSet.has(tileId)) {
      setPinnedTileIds((prev) => {
        const next = prev.filter((id) => id !== tileId);
        savePinnedTiles(game.id, next);
        return next;
      });
    }
    if (initialTileId) {
      onConsumeInitialTile?.();
    }
  }

  if (!board) {
    return (
      <div aria-busy="true" className="space-y-3">
        <Skeleton className="h-10 w-full" />
        <Skeleton className="h-80 w-full" />
      </div>
    );
  }

  const capturedCount = board.tiles.filter((t) => t.isCaptured).length;
  const newestFirstFeed = newestCapturesFirst(game.feed);
  const visibleFeed = showAllFeed
    ? newestFirstFeed
    : newestFirstFeed.slice(0, INITIAL_FEED_ITEMS);
  const hiddenFeedCount = Math.max(0, game.feed.length - visibleFeed.length);

  const openTilesForQuickSheet: CachedBoardTile[] = (
    board?.tiles.map((t) => ({
      id: t.id,
      promptText: t.promptText,
      targetUserId: t.targetUser.id,
      targetDisplayName: t.targetUser.displayName,
      isCaptured: t.isCaptured,
    })) ??
    queue.cachedSnapshot?.tiles ??
    []
  ).filter((tile) => !tile.isCaptured);
  const trayItems = queue.items.filter((item) => item.status === "tray");

  return (
    <div className="grid items-start gap-4 lg:grid-cols-[1.5fr_0.75fr] lg:gap-5">
      {/* Left: Single compact control bar directly above Brett / Nach Ziel / Fokus */}
      <div className="space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <HuntViewToggle
              value={viewMode}
              onValueChange={handleViewModeChange}
              pinnedCount={pinnedTiles.length}
              ariaLabel="Brett-Ansicht wählen"
            />
            {game.endsAt && endsInSeconds !== null ? (
              <span
                className="brutal-shadow-sm inline-flex shrink-0 items-center gap-1 rounded-sm border-2 border-strong bg-cyan-subtle px-2 py-0.5 font-mono text-[11px] font-bold text-ink tabular-nums"
                title={`Spiel endet spätestens am ${formatDeadlineShort(game.endsAt)}`}
              >
                <Clock className="size-3.5" aria-hidden="true" />
                {endsInSeconds === 0
                  ? "Zeit abgelaufen"
                  : `Noch ${formatEndRemaining(endsInSeconds)}`}
              </span>
            ) : null}
          </div>

          <div className="flex items-center gap-1.5">
            <Button
              type="button"
              variant="primary"
              size="sm"
              className="gap-1.5"
              onClick={() => {
                setInitialTrayId(null);
                setQuickSheetOpen(true);
              }}
            >
              <Camera className="size-4" aria-hidden="true" />
              <span>
                Schnellfoto
                {trayItems.length > 0 ? ` (${trayItems.length})` : ""}
              </span>
            </Button>

            <Popover>
              <PopoverTrigger asChild>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  aria-label={`Crew (${game.players.length})`}
                  className="gap-1.5"
                >
                  <Users className="size-4" aria-hidden="true" />
                  <span className="hidden sm:inline">Crew</span>
                  <span className="font-mono tabular-nums">
                    ({game.players.length})
                  </span>
                </Button>
              </PopoverTrigger>
              <PopoverContent align="end" className="w-72 p-3">
                <p className="mb-2 font-mono text-[11px] font-bold tracking-wider text-secondary uppercase">
                  Mitspieler ({game.players.length})
                </p>
                <ul className="divide-y divide-subtle">
                  {game.players.map((p) => (
                    <li
                      key={p.id}
                      className="flex items-center justify-between gap-2 py-1.5 first:pt-0 last:pb-0"
                    >
                      <div className="min-w-0 flex-1">
                        <PlayerBadgeLink user={p} compact />
                      </div>
                      {isHost && p.id !== me.data?.id ? (
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={`${p.displayName} zum Host machen`}
                          title="Host übergeben"
                          onClick={() => setTransferTarget(p)}
                        >
                          <Shield className="size-4" aria-hidden="true" />
                        </Button>
                      ) : null}
                    </li>
                  ))}
                </ul>
                {isHost ? (
                  <div className="mt-2 border-t-2 border-subtle pt-2">
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="w-full text-error hover:bg-error-subtle"
                      onClick={() => setAbandonConfirmOpen(true)}
                    >
                      <XCircle className="size-4" aria-hidden="true" />
                      Spiel abbrechen
                    </Button>
                  </div>
                ) : null}
              </PopoverContent>
            </Popover>

            <Button
              type="button"
              variant={searchOpen || hasActiveFilter ? "primary" : "secondary"}
              size="icon"
              aria-expanded={searchOpen || hasActiveFilter}
              aria-label="Aufträge oder Ziele durchsuchen"
              title="Aufträge durchsuchen"
              onClick={() => {
                if (searchOpen && !hasActiveFilter) {
                  setSearchOpen(false);
                } else if (hasActiveFilter) {
                  setSearchQuery("");
                  setSearchOpen(false);
                } else {
                  setSearchOpen(true);
                }
              }}
            >
              <Search className="size-4" aria-hidden="true" />
            </Button>
          </div>
        </div>

        {!queue.isOnline || queue.items.length > 0 ? (
          <section
            aria-label="Offline-Warteschlange und Foto-Ablage"
            className="brutal-shadow-sm space-y-2 rounded-md border-2 border-strong bg-surface p-3"
          >
            {!queue.isOnline ? (
              <p className="flex items-center gap-2 font-mono text-xs font-bold text-ink">
                <WifiOff className="size-4 shrink-0" aria-hidden="true" />
                Offline – Fotos bleiben lokal gespeichert und werden bei Netz
                automatisch hochgeladen.
              </p>
            ) : null}

            {queue.items.map((item) => {
              const targetTile = board.tiles.find((t) => t.id === item.tileId);
              return (
                <div
                  key={item.id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-sm border-2 border-subtle bg-surface-muted px-2.5 py-2 text-xs"
                >
                  <div className="min-w-0 flex-1">
                    <p className="truncate font-bold text-ink">
                      {item.status === "tray"
                        ? "Schnappschuss in Ablage (noch keinem Feld zugeordnet)"
                        : (targetTile?.promptText ?? item.fileName)}
                    </p>
                    <p className="font-mono text-[11px] text-secondary">
                      {item.status === "tray"
                        ? "Bereit zum Zuordnen"
                        : item.status === "pending"
                          ? "Wartet auf Upload …"
                          : item.status === "uploading"
                            ? "Wird hochgeladen …"
                            : (item.errorMessage ?? "Upload fehlgeschlagen")}
                    </p>
                  </div>
                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                    {item.status === "tray" ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        onClick={() => {
                          setInitialTrayId(item.id);
                          setQuickSheetOpen(true);
                        }}
                      >
                        Zuordnen
                      </Button>
                    ) : null}
                    {item.status === "conflict_ended" ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        onClick={() => queue.downloadItem(item)}
                      >
                        <Download className="size-3.5" aria-hidden="true" />
                        Lokal speichern
                      </Button>
                    ) : null}
                    {item.status === "error" ||
                    (item.status === "pending" && queue.isOnline) ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        onClick={() => void queue.retryItem(item.id)}
                      >
                        <RefreshCw className="size-3.5" aria-hidden="true" />
                        Senden
                      </Button>
                    ) : null}
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      aria-label="Lokales Foto entfernen"
                      onClick={() => void queue.removeItem(item.id)}
                    >
                      <Trash2 className="size-4" aria-hidden="true" />
                    </Button>
                  </div>
                </div>
              );
            })}
          </section>
        ) : null}

        {searchOpen || hasActiveFilter ? (
          <SearchInput
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            placeholder="Ziel oder Auftrag suchen …"
            aria-label="Suchfeld für Aufträge oder Ziele"
            autoFocus
          />
        ) : null}

        {viewMode === "focus" ? (
          <FocusTaskList
            entries={filteredPinnedTiles.map((tile) => ({
              key: tile.id,
              tile,
              onCapture: () => setSelectedTile(tile),
              onUnpin: () => handleTogglePinTile(tile.id),
            }))}
            hasAnyPinned={pinnedTiles.length > 0}
            searchQuery={searchQuery}
            onSwitchToTargets={() => handleViewModeChange("list")}
          />
        ) : viewMode === "list" ? (
          <TargetGroupedBoard
            board={board}
            feed={game.feed}
            pinnedTileIds={pinnedTileSet}
            onTogglePinTile={handleTogglePinTile}
            hideCaptured
            searchQuery={searchQuery}
            onEmptyTileSelect={(tile) => setSelectedTile(tile)}
            onViewCapture={(cap) => setLightboxCapture(cap)}
          />
        ) : (
          <BingoBoard
            board={board}
            gridSize={game.gridSize}
            feed={game.feed}
            matchingTileIds={matchingTileIds}
            pinnedTileIds={pinnedTileSet}
            onEmptyTileSelect={(tile) => setSelectedTile(tile)}
            onViewCapture={(cap) => setLightboxCapture(cap)}
          />
        )}

        {capturedCount === 0 && !coachDismissed ? (
          <Alert variant="info">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p>
                <strong>Tipp für die Jagd:</strong> Wechsle zwischen „Brett“,
                „Nach Ziel“ und „Fokus“ – hefte Aufträge an, um sie im Fokus-Tab
                hier und direkt auf Home griffbereit zu haben.
              </p>
              <Button
                type="button"
                variant="secondary"
                size="sm"
                onClick={() => {
                  dismissCaptureCoachMark();
                  setCoachDismissed(true);
                }}
              >
                Verstanden
              </Button>
            </div>
          </Alert>
        ) : null}
      </div>

      {/* Right: Activity Stream (collapsed on mobile so the board stays first) */}
      <Card>
        <CardHeader className="bg-pink-subtle py-3.5">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <CardTitle>Live-Aktivität</CardTitle>
              {game.visibilityMode !== VisibilityMode.Undercover ? (
                <CodeTag tone="cyan">{game.feed.length}</CodeTag>
              ) : null}
            </div>
            <button
              type="button"
              aria-expanded={mobileFeedOpen}
              onClick={() => setMobileFeedOpen((prev) => !prev)}
              className="inline-flex min-h-11 items-center gap-1 rounded-sm px-2 text-xs font-bold text-ink hover:bg-surface/60 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus lg:hidden"
            >
              {mobileFeedOpen ? (
                <>
                  <span>Ausblenden</span>
                  <ChevronUp className="size-4" aria-hidden="true" />
                </>
              ) : (
                <>
                  <span>Anzeigen</span>
                  <ChevronDown className="size-4" aria-hidden="true" />
                </>
              )}
            </button>
          </div>
        </CardHeader>
        <CardContent
          className={cn(
            "space-y-3 pt-4",
            mobileFeedOpen ? "block" : "hidden lg:block",
          )}
        >
          {game.visibilityMode === VisibilityMode.Undercover ? (
            <CalloutNote label="Undercover aktiv" tone="pink">
              Alle Beweisfotos bleiben bis zum Bingo geheim.
            </CalloutNote>
          ) : game.feed.length === 0 ? (
            <p className="text-sm font-medium text-secondary">
              Noch keine Beweisfotos hochgeladen.
            </p>
          ) : (
            <div className="space-y-2.5">
              {visibleFeed.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => setLightboxCapture(item)}
                  className="brutal-press flex w-full cursor-pointer items-center gap-3 rounded-md border-2 border-strong bg-surface p-2 text-left focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
                >
                  <div className="size-14 shrink-0 overflow-hidden rounded-sm border-2 border-strong bg-surface-muted">
                    <AuthenticatedImage
                      storageKey={
                        item.isBlurred
                          ? item.thumbnailStorageKey
                          : (item.imageStorageKey ?? item.thumbnailStorageKey)
                      }
                      alt={item.promptText ?? "Teaser"}
                      blurred={item.isBlurred}
                      className="h-full w-full"
                    />
                  </div>
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex items-center justify-between gap-2 text-xs">
                      <span className="truncate font-bold text-ink">
                        {item.catcher.displayName}
                      </span>
                      <span className="font-mono text-secondary tabular-nums">
                        {new Date(item.capturedAt).toLocaleString("de-AT", {
                          day: "2-digit",
                          month: "2-digit",
                          year: "numeric",
                          hour: "2-digit",
                          minute: "2-digit",
                        })}
                      </span>
                    </div>
                    {item.isBlurred ? (
                      <Badge variant="warning">Teaser verpixelt</Badge>
                    ) : (
                      <p className="line-clamp-2 text-xs font-medium text-ink">
                        {item.target ? (
                          <span className="mr-1.5 inline-block rounded-[2px] border border-strong bg-primary px-1 py-0.5 font-mono text-[10px] leading-none font-bold text-primary-foreground">
                            {item.target.displayName}
                          </span>
                        ) : null}
                        {item.promptText}
                      </p>
                    )}
                  </div>
                </button>
              ))}
              {hiddenFeedCount > 0 ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="w-full"
                  onClick={() => setShowAllFeed(true)}
                >
                  Alle anzeigen ({game.feed.length})
                </Button>
              ) : null}
            </div>
          )}
        </CardContent>
      </Card>

      <CaptureTileDialog
        gameId={game.id}
        tile={selectedTile}
        isPinned={selectedTile ? pinnedTileSet.has(selectedTile.id) : false}
        onTogglePin={handleTogglePinTile}
        onClose={() => {
          setSelectedTile(null);
          if (initialTileId) {
            onConsumeInitialTile?.();
          }
        }}
        onCaptured={handleTileCaptured}
        onSubmitOffline={
          queue.isOnline
            ? undefined
            : (tileId, file) => queue.enqueueForTile(tileId, file)
        }
      />

      <PhotoLightbox
        capture={lightboxCapture}
        open={Boolean(lightboxCapture)}
        canRetract={Boolean(
          lightboxCapture &&
            lightboxCapture.catcher.id === me.data?.id &&
            game.status === GameStatus.Active,
        )}
        isRetracting={mutations.retractCapture.isPending}
        retractError={mutations.retractCapture.error}
        onRetract={async (cap) => {
          await mutations.retractCapture.mutateAsync({
            gameId: game.id,
            captureId: cap.id,
          });
          setLightboxCapture(null);
        }}
        onOpenChange={(open) => {
          if (!open) {
            setLightboxCapture(null);
            if (initialCaptureId) {
              onConsumeInitialCapture?.();
            }
          }
        }}
      />

      <QuickCaptureSheet
        open={quickSheetOpen}
        onOpenChange={setQuickSheetOpen}
        openTiles={openTilesForQuickSheet}
        trayItems={trayItems}
        initialSelectedTrayId={initialTrayId}
        onAddTrayPhoto={(file) => queue.enqueueTrayPhoto(file)}
        onAssignTrayItem={(itemId, tileId) =>
          queue.assignAndEnqueue(itemId, tileId)
        }
        onDiscardTrayItem={(itemId) => queue.removeItem(itemId)}
      />

      <Dialog
        open={Boolean(transferTarget)}
        onOpenChange={(open) => {
          if (!open) setTransferTarget(null);
        }}
      >
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>
              Host-Rolle an {transferTarget?.displayName} übergeben?
            </DialogTitle>
            <DialogDescription>
              {transferTarget?.displayName} übernimmt die Host-Rechte für dieses
              laufende Spiel.
            </DialogDescription>
          </DialogHeader>
          {mutations.transferHost.isError ? (
            <Alert variant="error">
              {apiErrorMessage(mutations.transferHost.error, {
                fallback: "Host-Rolle konnte nicht übergeben werden.",
              })}
            </Alert>
          ) : null}
          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              disabled={mutations.transferHost.isPending}
              onClick={() => setTransferTarget(null)}
            >
              Abbrechen
            </Button>
            <Button
              type="button"
              variant="primary"
              disabled={!transferTarget || mutations.transferHost.isPending}
              onClick={() => {
                if (!transferTarget) return;
                void mutations.transferHost
                  .mutateAsync({
                    gameId: game.id,
                    newHostUserId: transferTarget.id,
                  })
                  .then(() => setTransferTarget(null));
              }}
            >
              {mutations.transferHost.isPending ? "Übergibt …" : "Übergeben"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={abandonConfirmOpen} onOpenChange={setAbandonConfirmOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>Spiel abbrechen?</DialogTitle>
            <DialogDescription>
              Die Runde wird sofort beendet und im Rückblick ohne Goldmedaille
              abgelegt. Bisherige Fotos bleiben sichtbar.
            </DialogDescription>
          </DialogHeader>
          {mutations.abandonGame.isError ? (
            <Alert variant="error">
              {apiErrorMessage(mutations.abandonGame.error, {
                fallback: "Spiel konnte nicht abgebrochen werden.",
              })}
            </Alert>
          ) : null}
          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              disabled={mutations.abandonGame.isPending}
              onClick={() => setAbandonConfirmOpen(false)}
            >
              Abbrechen
            </Button>
            <Button
              type="button"
              variant="primary"
              disabled={mutations.abandonGame.isPending}
              onClick={() => {
                void mutations.abandonGame.mutateAsync(game.id).then(() => {
                  setAbandonConfirmOpen(false);
                });
              }}
            >
              {mutations.abandonGame.isPending
                ? "Bricht ab …"
                : "Spiel abbrechen"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
