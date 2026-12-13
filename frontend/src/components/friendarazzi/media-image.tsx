"use client";

import { CameraOff, Loader2 } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";

import { useMediaObjectUrl } from "@/api/hooks";
import { cn } from "@/lib/cn";

export type ImagePlaceholderVariant = "default" | "compact" | "labeled";

export function ImageLoadingPlaceholder({
  variant = "default",
  label = "Foto wird geladen …",
  className,
}: {
  variant?: ImagePlaceholderVariant;
  label?: string;
  className?: string;
}) {
  return (
    <span
      aria-busy="true"
      data-testid="image-loading-placeholder"
      data-variant={variant}
      className={cn(
        "relative flex h-full w-full items-center justify-center overflow-hidden bg-surface-muted text-ink",
        className,
      )}
    >
      <span
        aria-hidden="true"
        className="brutal-hatch pointer-events-none absolute inset-0 animate-pulse"
      />
      {variant === "labeled" ? (
        <span className="brutal-shadow-sm relative z-10 inline-flex items-center gap-2 rounded-sm border-2 border-strong bg-surface px-3 py-1.5 font-mono text-xs font-bold text-ink">
          <Loader2
            className="size-4 shrink-0 animate-spin"
            aria-hidden="true"
          />
          <span>{label}</span>
        </span>
      ) : variant === "compact" ? (
        <>
          <Loader2
            className="relative z-10 size-3.5 animate-spin text-ink"
            aria-hidden="true"
          />
          <span className="sr-only">{label}</span>
        </>
      ) : (
        <>
          <span
            aria-hidden="true"
            className="brutal-shadow-sm relative z-10 inline-flex size-8 items-center justify-center rounded-sm border-2 border-strong bg-surface text-ink"
          >
            <Loader2 className="size-4 animate-spin" />
          </span>
          <span className="sr-only">{label}</span>
        </>
      )}
    </span>
  );
}

type AuthenticatedImageProps = {
  storageKey: string | null | undefined;
  alt: string;
  className?: string;
  loadingClassName?: string;
  blurred?: boolean;
  fit?: "cover" | "contain" | "contain-blurred";
  placeholderVariant?: ImagePlaceholderVariant;
  loadingLabel?: string;
  fallback?: ReactNode;
};

/**
 * Renders an authenticated backend media object via `fetch` + Bearer token,
 * keeping a visible loading placeholder up until the browser finishes decoding
 * the WebP image.
 */
export function AuthenticatedImage({
  storageKey,
  alt,
  className,
  loadingClassName,
  blurred = false,
  fit = "cover",
  placeholderVariant = "default",
  loadingLabel = "Foto wird geladen …",
  fallback,
}: AuthenticatedImageProps) {
  const { url, isLoading, isError } = useMediaObjectUrl(storageKey);
  const [loadedUrl, setLoadedUrl] = useState<string | null>(null);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);

  const isDecoded = Boolean(url) && loadedUrl === url;
  const hasDecodeError = Boolean(url) && failedUrl === url;

  useEffect(() => {
    if (
      url &&
      imgRef.current &&
      imgRef.current.complete &&
      imgRef.current.naturalWidth > 0
    ) {
      setLoadedUrl(url);
    }
  }, [url]);

  const fallbackNode = (
    <span
      className={cn(
        "flex h-full w-full items-center justify-center bg-surface-muted text-secondary",
        className,
        loadingClassName,
      )}
    >
      {fallback ?? <CameraOff className="size-5" aria-hidden="true" />}
    </span>
  );

  if (!storageKey) {
    return fallbackNode;
  }

  if (isLoading && !url) {
    return (
      <ImageLoadingPlaceholder
        variant={placeholderVariant}
        label={loadingLabel}
        className={cn("h-full w-full", className, loadingClassName)}
      />
    );
  }

  if (isError || !url || hasDecodeError) {
    return fallbackNode;
  }

  if (fit === "contain-blurred") {
    return (
      <span
        className={cn(
          "relative block overflow-hidden bg-surface-muted",
          className,
          !isDecoded && loadingClassName,
        )}
      >
        {/* biome-ignore lint/performance/noImgElement: authenticated blob URL cannot use next/image */}
        <img
          src={url}
          alt=""
          aria-hidden="true"
          className={cn(
            "pointer-events-none absolute inset-0 h-full w-full scale-115 object-cover blur-md transition-opacity duration-150 select-none",
            isDecoded ? "opacity-80" : "opacity-0",
          )}
        />
        {/* biome-ignore lint/performance/noImgElement: authenticated blob URL cannot use next/image */}
        <img
          ref={imgRef}
          src={url}
          alt={alt}
          onLoad={() => setLoadedUrl(url)}
          onError={() => setFailedUrl(url)}
          className={cn(
            "relative z-10 block h-full w-full object-contain transition-opacity duration-150",
            blurred ? "blur-sm" : "",
            isDecoded ? "opacity-100" : "opacity-0",
          )}
        />
        {!isDecoded ? (
          <ImageLoadingPlaceholder
            variant={placeholderVariant}
            label={loadingLabel}
            className="absolute inset-0 z-10"
          />
        ) : null}
      </span>
    );
  }

  return (
    <span
      className={cn(
        "relative block overflow-hidden bg-surface-muted",
        className,
        !isDecoded && loadingClassName,
      )}
    >
      {/* biome-ignore lint/performance/noImgElement: authenticated blob URL cannot use next/image */}
      <img
        ref={imgRef}
        src={url}
        alt={alt}
        onLoad={() => setLoadedUrl(url)}
        onError={() => setFailedUrl(url)}
        className={cn(
          "block w-full transition-opacity duration-150",
          fit === "contain"
            ? cn("max-h-[inherit] object-contain", blurred ? "blur-sm" : "")
            : cn("h-full object-cover", blurred ? "scale-110 blur-sm" : ""),
          isDecoded ? "opacity-100" : "opacity-0",
        )}
      />
      {!isDecoded ? (
        <ImageLoadingPlaceholder
          variant={placeholderVariant}
          label={loadingLabel}
          className="absolute inset-0 z-10"
        />
      ) : null}
    </span>
  );
}
