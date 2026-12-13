import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { CaptureFeedItem } from "@/api/friendarazzi-api";
import { useBenutzerQuery, useMediaObjectUrl } from "@/api/hooks";

import { PhotoLightbox } from "./photo-lightbox";

vi.mock("@/api/hooks", () => ({
  useMediaObjectUrl: vi.fn(),
  useBenutzerQuery: vi.fn(),
}));

const mockUseMediaObjectUrl = vi.mocked(useMediaObjectUrl);
const mockUseBenutzerQuery = vi.mocked(useBenutzerQuery);

const sampleCapture: CaptureFeedItem = {
  id: "cap-1",
  tileId: "tile-1",
  catcher: {
    id: "u-1",
    displayName: "Alice",
    goldMedalCount: 1,
    effectiveTitle: "Paparazza",
    draftLocked: true,
    isHost: true,
  },
  target: {
    id: "u-2",
    displayName: "Bob",
    goldMedalCount: 0,
    effectiveTitle: "Neuling",
    draftLocked: true,
    isHost: false,
  },
  promptText: "Trinkt heimlich aus der Flasche",
  imageStorageKey: "captures/1.webp",
  thumbnailStorageKey: "thumbs/1.webp",
  isBlurred: false,
  capturedAt: "2026-12-10T18:00:00Z",
};

describe("PhotoLightbox", () => {
  beforeEach(() => {
    mockUseBenutzerQuery.mockReturnValue({
      data: undefined,
    } as ReturnType<typeof useBenutzerQuery>);
  });

  it("renders a non-collapsed labeled loading placeholder while fetching and decoding", () => {
    mockUseMediaObjectUrl.mockReturnValue({
      url: null,
      isLoading: true,
      isError: false,
    });

    const { rerender } = render(
      <PhotoLightbox capture={sampleCapture} open onOpenChange={vi.fn()} />,
    );

    const placeholder = screen.getByTestId("image-loading-placeholder");
    expect(placeholder).toHaveAttribute("data-variant", "labeled");
    expect(placeholder.className).toContain("min-h-64");
    expect(screen.getByText("Foto wird geladen …")).toBeInTheDocument();

    mockUseMediaObjectUrl.mockReturnValue({
      url: "blob:lightbox-1",
      isLoading: false,
      isError: false,
    });

    rerender(
      <PhotoLightbox capture={sampleCapture} open onOpenChange={vi.fn()} />,
    );

    const img = screen.getByRole("img", {
      name: "Trinkt heimlich aus der Flasche",
    });
    expect(img.className).toContain("opacity-0");
    expect(screen.getByTestId("image-loading-placeholder")).toBeInTheDocument();

    fireEvent.load(img);

    expect(img.className).toContain("opacity-100");
    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();
  });
});
