"use client";

import { ArrowRight, Camera, Ticket, Users } from "lucide-react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useEffect, useState } from "react";

import { useAuth } from "@/api/auth-provider";
import { apiErrorMessage } from "@/api/errors";
import { GameStatus } from "@/api/friendarazzi-api";
import { useFriendarazziMutations, useGameByCodeQuery } from "@/api/hooks";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import {
  authHrefWithRedirect,
  gameHref,
  joinHref,
  paths,
} from "@/lib/navigation";
import { useQueryParam } from "@/lib/use-query-param";

function joinStatusLabel(status: GameStatus): string {
  switch (status) {
    case GameStatus.Lobby:
      return "Lobby";
    case GameStatus.Drafting:
      return "Entwurf";
    case GameStatus.Active:
      return "Läuft";
    case GameStatus.Completed:
      return "Beendet";
  }
}

export default function JoinPage() {
  const phase = useAuth();
  const router = useRouter();
  const codeParam = useQueryParam("code");
  const [manualCode, setManualCode] = useState("");
  const [debouncedCode, setDebouncedCode] = useState("");

  useEffect(() => {
    if (codeParam) {
      const normalized = codeParam.toUpperCase();
      setManualCode(normalized);
      setDebouncedCode(normalized);
    }
  }, [codeParam]);

  useEffect(() => {
    const normalized = manualCode.trim().toUpperCase();
    const timer = window.setTimeout(() => {
      setDebouncedCode(normalized);
    }, 250);
    return () => window.clearTimeout(timer);
  }, [manualCode]);

  const activeCode = manualCode.trim().toUpperCase();
  const queryCode = debouncedCode.length >= 4 ? debouncedCode : null;
  const preview = useGameByCodeQuery(queryCode);
  const mutations = useFriendarazziMutations();
  const redirectTarget = activeCode ? joinHref(activeCode) : paths.join;
  const isJoinable =
    !preview.isLoading &&
    (preview.data ? preview.data.status === GameStatus.Lobby : !queryCode);

  function handleJoin() {
    if (!activeCode || !isJoinable) return;
    mutations.joinGame.mutate(activeCode, {
      onSuccess: (game) => {
        router.replace(gameHref(game.id));
      },
    });
  }

  return (
    <div className="mx-auto flex w-full max-w-xl flex-col justify-center px-4 py-10 sm:px-6 lg:py-16">
      {/* Match Ticket Container */}
      <div className="brutal-shadow-lg overflow-hidden rounded-md border-[2.5px] border-strong bg-surface">
        {/* Ticket Header Stub */}
        <div className="border-b-[2.5px] border-strong bg-primary p-6 text-primary-foreground">
          <h1 className="font-display text-2xl tracking-tight sm:text-3xl">
            Spiel beitreten
          </h1>
          <p className="mt-1 text-sm font-bold">
            Einladungscode eingeben und direkt in die Lobby springen.
          </p>
        </div>

        {/* Ticket Body */}
        <div className="space-y-5 p-6">
          <div className="space-y-2">
            <label
              htmlFor="join-ticket-code"
              className="block font-mono text-xs font-bold tracking-wider text-secondary uppercase"
            >
              Einladungscode
            </label>
            <Input
              id="join-ticket-code"
              value={manualCode}
              onChange={(e) => {
                mutations.joinGame.reset();
                setManualCode(e.target.value.toUpperCase());
              }}
              placeholder="A7K9P2"
              className="h-14 text-center font-mono text-2xl font-bold tracking-[0.25em] uppercase"
              maxLength={16}
            />
          </div>

          {preview.isLoading && queryCode ? (
            <Skeleton className="h-32 w-full" />
          ) : preview.isError && queryCode ? (
            <Alert variant="error">
              {apiErrorMessage(preview.error, {
                tooManyRequests:
                  "Zu viele Abfragen. Bitte warte kurz und versuche es erneut.",
                fallback: "Keine Lobby mit diesem Code gefunden.",
              })}
            </Alert>
          ) : preview.data ? (
            <div className="space-y-4 border-t-2 border-dashed border-strong pt-5">
              <div className="brutal-shadow-sm rounded-md border-2 border-strong bg-cyan-subtle p-4">
                <div className="flex items-start justify-between gap-3">
                  <div className="space-y-1">
                    <h2 className="font-display text-xl text-ink">
                      {preview.data.title}
                    </h2>
                    <div className="flex flex-wrap items-center gap-3 font-mono text-xs font-bold text-ink">
                      <span className="inline-flex items-center gap-1">
                        <Camera className="size-3.5" aria-hidden="true" />
                        {preview.data.gridSize}×{preview.data.gridSize}
                      </span>
                      <span className="inline-flex items-center gap-1">
                        <Users className="size-3.5" aria-hidden="true" />
                        {preview.data.playerCount} Spieler
                      </span>
                    </div>
                  </div>
                  <Badge variant="info">
                    {joinStatusLabel(preview.data.status)}
                  </Badge>
                </div>
              </div>

              {!isJoinable ? (
                <Alert variant="info">
                  Dieses Spiel läuft bereits oder ist beendet – ein Beitritt ist
                  nicht mehr möglich.
                </Alert>
              ) : null}

              {phase.status === "authenticated" && isJoinable ? (
                <>
                  {mutations.joinGame.isError ? (
                    <Alert variant="error">
                      {apiErrorMessage(mutations.joinGame.error, {
                        forbidden:
                          "Bitte bestätige zuerst deine E-Mail-Adresse, um einem weiteren Spiel beizutreten.",
                        conflict:
                          "Ein Beitritt zu diesem Spiel ist nicht möglich.",
                        fallback: "Beitritt fehlgeschlagen.",
                      })}
                    </Alert>
                  ) : null}

                  <Button
                    className="w-full"
                    size="lg"
                    disabled={mutations.joinGame.isPending}
                    onClick={handleJoin}
                  >
                    <Ticket aria-hidden="true" />
                    {mutations.joinGame.isPending
                      ? "Tritt bei …"
                      : "Jetzt mitspielen!"}
                  </Button>
                </>
              ) : null}
            </div>
          ) : (
            <p className="text-center font-mono text-xs font-medium text-secondary">
              Code eingeben, um die Match-Vorschau zu laden.
            </p>
          )}

          {phase.status === "anonymous" ? (
            <div className="space-y-3 border-t-2 border-subtle pt-4">
              {isJoinable ? (
                <p className="text-sm font-medium text-secondary">
                  Erstelle in einem Schritt dein Konto oder melde dich an –
                  deine erste Runde startet sofort, E-Mail bestätigen kannst du
                  später.
                </p>
              ) : (
                <p className="text-sm font-medium text-secondary">
                  Melde dich an, falls du bereits Teil dieser Runde bist.
                </p>
              )}
              <div className="flex flex-wrap gap-3">
                {isJoinable ? (
                  <Button size="lg" className="flex-1" asChild>
                    <Link
                      href={authHrefWithRedirect(
                        "/registrierung",
                        redirectTarget,
                      )}
                    >
                      Konto erstellen &amp; mitspielen
                      <ArrowRight aria-hidden="true" />
                    </Link>
                  </Button>
                ) : null}
                <Button
                  variant="secondary"
                  size="lg"
                  className="flex-1"
                  asChild
                >
                  <Link
                    href={authHrefWithRedirect("/anmeldung", redirectTarget)}
                  >
                    Anmelden
                  </Link>
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      </div>
    </div>
  );
}
