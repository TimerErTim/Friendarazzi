import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { BoardTileView } from "@/api/friendarazzi-api";
import { useBenutzerQuery, useFriendarazziMutations } from "@/api/hooks";
import { useSupportsMobileCameraCapture } from "@/lib/media-capture";

import { CaptureTileDialog } from "./capture-tile-dialog";

vi.mock("@/api/hooks", () => ({
  useBenutzerQuery: vi.fn(),
  useFriendarazziMutations: vi.fn(),
  useMediaObjectUrl: vi.fn(() => ({
    url: null,
    isLoading: false,
    isError: false,
  })),
}));

vi.mock("@/lib/media-capture", () => ({
  normalizeImageForUpload: vi.fn(async (file: File) => file),
  useSupportsMobileCameraCapture: vi.fn(),
}));

const mockUseBenutzerQuery = vi.mocked(useBenutzerQuery);
const mockUseMutations = vi.mocked(useFriendarazziMutations);
const mockUseMobileCapture = vi.mocked(useSupportsMobileCameraCapture);

const sampleTile: BoardTileView = {
  id: "tile-1",
  row: 0,
  col: 0,
  promptText: "Bestellt noch ein Getränk",
  isCaptured: false,
  targetUser: {
    id: "u-2",
    displayName: "Bob",
    goldMedalCount: 0,
    effectiveTitle: "Neuling",
    draftLocked: true,
    isHost: false,
  },
};

describe("CaptureTileDialog", () => {
  const origCreateObjectUrl = URL.createObjectURL;
  const origRevokeObjectUrl = URL.revokeObjectURL;

  beforeEach(() => {
    URL.createObjectURL = vi.fn(() => "blob:preview-1");
    URL.revokeObjectURL = vi.fn();

    mockUseMobileCapture.mockReturnValue(false);
    mockUseBenutzerQuery.mockReturnValue({
      data: undefined,
    } as ReturnType<typeof useBenutzerQuery>);
    mockUseMutations.mockReturnValue({
      submitCapture: {
        mutateAsync: vi.fn(),
        reset: vi.fn(),
        isPending: false,
        isError: false,
        error: null,
      },
    } as unknown as ReturnType<typeof useFriendarazziMutations>);
  });

  afterEach(() => {
    URL.createObjectURL = origCreateObjectUrl;
    URL.revokeObjectURL = origRevokeObjectUrl;
    vi.clearAllMocks();
  });

  it("shows preview loading indicator until decoded and handles decode errors gracefully", () => {
    render(
      <CaptureTileDialog
        gameId="game-1"
        tile={sampleTile}
        isPinned={false}
        onTogglePin={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const fileInput = screen.getByLabelText(
      /Foto auswählen oder hierher ziehen/,
    );
    const file = new File(["webp"], "shot.webp", { type: "image/webp" });
    fireEvent.change(fileInput, { target: { files: [file] } });

    expect(screen.getByText("Vorschau wird geladen …")).toBeInTheDocument();
    const previewImg = screen.getByRole("img", { name: "Vorschau" });
    expect(previewImg.className).toContain("opacity-0");

    fireEvent.load(previewImg);
    expect(previewImg.className).toContain("opacity-100");
    expect(
      screen.queryByText("Vorschau wird geladen …"),
    ).not.toBeInTheDocument();

    fireEvent.error(previewImg);
    expect(
      screen.getByText(
        "Vorschau nicht verfügbar — Foto kann trotzdem hochgeladen werden.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Beweis einreichen/ }),
    ).toBeEnabled();
  });
});
