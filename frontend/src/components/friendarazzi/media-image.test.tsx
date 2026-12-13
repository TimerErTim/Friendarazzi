import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { useMediaObjectUrl } from "@/api/hooks";

import { AuthenticatedImage } from "./media-image";

vi.mock("@/api/hooks", () => ({
  useMediaObjectUrl: vi.fn(),
}));

const mockUseMediaObjectUrl = vi.mocked(useMediaObjectUrl);

describe("AuthenticatedImage", () => {
  it("shows loading placeholder while fetching", () => {
    mockUseMediaObjectUrl.mockReturnValue({
      url: null,
      isLoading: true,
      isError: false,
    });

    const { container } = render(
      <AuthenticatedImage storageKey="captures/1.webp" alt="Beweis" />,
    );

    expect(container.querySelector("[aria-busy='true']")).toBeInTheDocument();
    expect(screen.getByText("Bild wird geladen …")).toBeInTheDocument();
  });

  it("keeps placeholder visible while decoding and reveals image on load", () => {
    mockUseMediaObjectUrl.mockReturnValue({
      url: "blob:one",
      isLoading: false,
      isError: false,
    });

    const { container } = render(
      <AuthenticatedImage storageKey="captures/1.webp" alt="Beweis" />,
    );

    const img = screen.getByRole("img", { name: "Beweis" });
    expect(img.className).toContain("opacity-0");
    expect(container.querySelector("[aria-busy='true']")).toBeInTheDocument();

    fireEvent.load(img);
    expect(img.className).toContain("opacity-100");
    expect(container.querySelector("[aria-busy='true']")).toBeNull();
  });

  it("reveals backdrop and foreground images on load in contain-blurred mode", () => {
    mockUseMediaObjectUrl.mockReturnValue({
      url: "blob:blurred",
      isLoading: false,
      isError: false,
    });

    const { container } = render(
      <AuthenticatedImage
        storageKey="captures/b.webp"
        alt="Geheim"
        fit="contain-blurred"
      />,
    );

    const imgs = container.querySelectorAll("img");
    expect(imgs).toHaveLength(2);
    expect(imgs[0]?.className).toContain("opacity-0");
    expect(imgs[1]?.className).toContain("opacity-0");

    fireEvent.load(imgs[1] as HTMLImageElement);
    expect(imgs[0]?.className).toContain("opacity-80");
    expect(imgs[1]?.className).toContain("opacity-100");
    expect(container.querySelector("[aria-busy='true']")).toBeNull();
  });

  it("renders fallback icon on missing key, fetch error, or decode error", () => {
    mockUseMediaObjectUrl.mockReturnValue({
      url: null,
      isLoading: false,
      isError: false,
    });

    const { container, rerender } = render(
      <AuthenticatedImage storageKey={null} alt="Leer" />,
    );
    expect(container.querySelector("[aria-busy='true']")).toBeNull();
    expect(container.querySelector("svg")).toBeInTheDocument();

    mockUseMediaObjectUrl.mockReturnValue({
      url: null,
      isLoading: false,
      isError: true,
    });
    rerender(<AuthenticatedImage storageKey="captures/err.webp" alt="Err" />);
    expect(container.querySelector("[aria-busy='true']")).toBeNull();
    expect(container.querySelector("svg")).toBeInTheDocument();

    mockUseMediaObjectUrl.mockReturnValue({
      url: "blob:bad",
      isLoading: false,
      isError: false,
    });
    rerender(<AuthenticatedImage storageKey="captures/bad.webp" alt="Bad" />);
    fireEvent.error(screen.getByRole("img", { name: "Bad" }));
    expect(container.querySelector("[aria-busy='true']")).toBeNull();
    expect(container.querySelector("svg")).toBeInTheDocument();
  });
});
