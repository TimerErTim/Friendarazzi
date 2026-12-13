"use client";

import { CameraOff, Loader2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMediaObjectUrl } from "@/api/hooks";
import { cn } from "@/lib/cn";

type AuthenticatedImageProps = {
  storageKey: string | null | undefined;
  alt: string;
  className?: string;
  blurred?: boolean;
  fit?: "cover" | "contain-blurred";
};

function LoadingPlaceholder({ className }: { className?: string }) {
  return (
    <span
      aria-busy="true"
      className={cn(
        "relative flex h-full w-full items-center justify-center overflow-hidden bg-surface-muted text-ink",
        className,
      )}
    >
      <span
        aria-hidden="true"
        className="brutal-hatch pointer-events-none absolute inset-0 animate-pulse"
      />
      <Loader2
        aria-hidden="true"
        className="relative z-10 size-5 max-h-1/2 max-w-1/2 animate-spin"
      />
      <span className="sr-only">Bild wird geladen …</span>
    </span>
  );
}

/**
 * Renders an authenticated backend media object via `fetch` + Bearer token,
 * keeping a visible loading placeholder until the image finishes decoding.
 */
export function AuthenticatedImage({
  storageKey,
  alt,
  className,
  blurred = false,
  fit = "cover",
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

  if (!storageKey) {
    return (
      <span
        className={cn(
          "flex h-full w-full items-center justify-center bg-surface-muted text-secondary",
          className,
        )}
      >
        <CameraOff className="size-5" aria-hidden="true" />
      </span>
    );
  }

  if (isLoading && !url) {
    return <LoadingPlaceholder className={className} />;
  }

  if (isError || !url || hasDecodeError) {
    return (
      <span
        className={cn(
          "flex h-full w-full items-center justify-center bg-surface-muted text-secondary",
          className,
        )}
      >
        <CameraOff className="size-5" aria-hidden="true" />
      </span>
    );
  }

  if (fit === "contain-blurred") {
    return (
      <span
        className={cn(
          "relative block overflow-hidden bg-surface-muted",
          className,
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
            blurred && "blur-sm",
            isDecoded ? "opacity-100" : "opacity-0",
          )}
        />
        {!isDecoded && <LoadingPlaceholder className="absolute inset-0 z-10" />}
      </span>
    );
  }

  return (
    <span
      className={cn(
        "relative block overflow-hidden bg-surface-muted",
        className,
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
          "block h-full w-full object-cover transition-opacity duration-150",
          blurred && "scale-110 blur-sm",
          className,
          isDecoded ? "opacity-100" : "opacity-0",
        )}
      />
      {!isDecoded && <LoadingPlaceholder className="absolute inset-0 z-10" />}
    </span>
  );
}
