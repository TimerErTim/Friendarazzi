import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useAuth } from "@/api/auth-provider";
import { useMediaObjectUrl } from "@/api/hooks";
import { useFriendarazziApi } from "@/api/provider";

import { AuthenticatedImage } from "./media-image";

vi.mock("@/api/auth-provider", () => ({
  useAuth: vi.fn(),
}));

vi.mock("@/api/provider", () => ({
  useFriendarazziApi: vi.fn(),
}));

const mockUseAuth = vi.mocked(useAuth);
const mockUseFriendarazziApi = vi.mocked(useFriendarazziApi);

function createWrapper() {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: {
        retry: false,
      },
    },
  });
  return function Wrapper({ children }: { children: ReactNode }) {
    return (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("AuthenticatedImage and useMediaObjectUrl", () => {
  const origCreateObjectUrl = URL.createObjectURL;
  const origRevokeObjectUrl = URL.revokeObjectURL;
  let createObjectUrlMock: ReturnType<typeof vi.fn<(obj: Blob) => string>>;
  let revokeObjectUrlMock: ReturnType<typeof vi.fn<(url: string) => void>>;
  let fetchMediaBlobMock: ReturnType<
    typeof vi.fn<(key: string) => Promise<Blob>>
  >;
  let urlCounter = 0;

  beforeEach(() => {
    urlCounter = 0;
    createObjectUrlMock = vi.fn(() => {
      urlCounter += 1;
      return `blob:mock-${urlCounter}`;
    });
    revokeObjectUrlMock = vi.fn();
    URL.createObjectURL = createObjectUrlMock as typeof URL.createObjectURL;
    URL.revokeObjectURL = revokeObjectUrlMock as typeof URL.revokeObjectURL;

    fetchMediaBlobMock = vi.fn();
    mockUseAuth.mockReturnValue({ status: "authenticated" } as ReturnType<
      typeof useAuth
    >);
    mockUseFriendarazziApi.mockReturnValue({
      api: { fetchMediaBlob: fetchMediaBlobMock },
    } as unknown as ReturnType<typeof useFriendarazziApi>);
  });

  afterEach(() => {
    URL.createObjectURL = origCreateObjectUrl;
    URL.revokeObjectURL = origRevokeObjectUrl;
    vi.clearAllMocks();
  });

  it("shows loading placeholders for default, compact, and labeled variants while fetching", () => {
    fetchMediaBlobMock.mockReturnValue(new Promise(() => {}));
    const Wrapper = createWrapper();

    const { rerender } = render(
      <Wrapper>
        <AuthenticatedImage
          storageKey="captures/1.webp"
          alt="Beweis"
          placeholderVariant="default"
          loadingClassName="min-h-40"
        />
      </Wrapper>,
    );

    const defaultPlaceholder = screen.getByTestId("image-loading-placeholder");
    expect(defaultPlaceholder).toHaveAttribute("aria-busy", "true");
    expect(defaultPlaceholder).toHaveAttribute("data-variant", "default");
    expect(defaultPlaceholder.className).toContain("min-h-40");
    expect(screen.getByText("Foto wird geladen …")).toBeInTheDocument();

    rerender(
      <Wrapper>
        <AuthenticatedImage
          storageKey="captures/1.webp"
          alt="Avatar"
          placeholderVariant="compact"
          loadingLabel="Avatar lädt …"
        />
      </Wrapper>,
    );
    const compactPlaceholder = screen.getByTestId("image-loading-placeholder");
    expect(compactPlaceholder).toHaveAttribute("data-variant", "compact");
    expect(screen.getByText("Avatar lädt …")).toBeInTheDocument();

    rerender(
      <Wrapper>
        <AuthenticatedImage
          storageKey="captures/1.webp"
          alt="Lightbox"
          placeholderVariant="labeled"
          loadingLabel="Foto wird geladen …"
        />
      </Wrapper>,
    );
    const labeledPlaceholder = screen.getByTestId("image-loading-placeholder");
    expect(labeledPlaceholder).toHaveAttribute("data-variant", "labeled");
    expect(screen.getByText("Foto wird geladen …")).toBeInTheDocument();
  });

  it("keeps placeholder visible during WebP decode and reveals image on onLoad", async () => {
    const blobDeferred = deferred<Blob>();
    fetchMediaBlobMock.mockReturnValue(blobDeferred.promise);
    const Wrapper = createWrapper();

    render(
      <Wrapper>
        <AuthenticatedImage storageKey="captures/1.webp" alt="Beweis" />
      </Wrapper>,
    );

    expect(screen.getByTestId("image-loading-placeholder")).toBeInTheDocument();

    await act(async () => {
      blobDeferred.resolve(new Blob(["webp"], { type: "image/webp" }));
      await blobDeferred.promise;
    });

    const img = await screen.findByRole("img", { name: "Beweis" });
    expect(img).toHaveAttribute("src", "blob:mock-1");
    expect(img.className).toContain("opacity-0");
    expect(screen.getByTestId("image-loading-placeholder")).toBeInTheDocument();

    fireEvent.load(img);

    expect(img.className).toContain("opacity-100");
    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();
  });

  it("hides both backdrop and foreground images until onLoad in contain-blurred mode", async () => {
    fetchMediaBlobMock.mockResolvedValue(
      new Blob(["webp"], { type: "image/webp" }),
    );
    const Wrapper = createWrapper();

    const { container } = render(
      <Wrapper>
        <AuthenticatedImage
          storageKey="captures/blurred.webp"
          alt="Geheim"
          fit="contain-blurred"
        />
      </Wrapper>,
    );

    const foreground = await screen.findByRole("img", { name: "Geheim" });
    const allImgs = container.querySelectorAll("img");
    expect(allImgs).toHaveLength(2);
    expect(allImgs[0]?.className).toContain("opacity-0");
    expect(foreground.className).toContain("opacity-0");
    expect(screen.getByTestId("image-loading-placeholder")).toBeInTheDocument();

    fireEvent.load(foreground);

    expect(allImgs[0]?.className).toContain("opacity-80");
    expect(foreground.className).toContain("opacity-100");
    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();
  });

  it("re-shows loading placeholder when storageKey switches to a new image", async () => {
    fetchMediaBlobMock.mockResolvedValueOnce(
      new Blob(["one"], { type: "image/webp" }),
    );
    const secondDeferred = deferred<Blob>();
    fetchMediaBlobMock.mockReturnValueOnce(secondDeferred.promise);
    const Wrapper = createWrapper();

    const { rerender } = render(
      <Wrapper>
        <AuthenticatedImage storageKey="captures/one.webp" alt="Foto" />
      </Wrapper>,
    );

    const firstImg = await screen.findByRole("img", { name: "Foto" });
    fireEvent.load(firstImg);
    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();

    rerender(
      <Wrapper>
        <AuthenticatedImage storageKey="captures/two.webp" alt="Foto" />
      </Wrapper>,
    );

    expect(screen.getByTestId("image-loading-placeholder")).toBeInTheDocument();
    expect(screen.queryByRole("img", { name: "Foto" })).not.toBeInTheDocument();

    await act(async () => {
      secondDeferred.resolve(new Blob(["two"], { type: "image/webp" }));
      await secondDeferred.promise;
    });

    const secondImg = await screen.findByRole("img", { name: "Foto" });
    expect(secondImg).toHaveAttribute("src", "blob:mock-2");
    expect(secondImg.className).toContain("opacity-0");
    expect(screen.getByTestId("image-loading-placeholder")).toBeInTheDocument();

    fireEvent.load(secondImg);
    expect(secondImg.className).toContain("opacity-100");
    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();
  });

  it("renders fallback on fetch error, decode error, or missing storageKey", async () => {
    const Wrapper = createWrapper();

    const { rerender } = render(
      <Wrapper>
        <AuthenticatedImage
          storageKey={null}
          alt="Avatar"
          fallback={<span>AB</span>}
        />
      </Wrapper>,
    );
    expect(screen.getByText("AB")).toBeInTheDocument();
    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();

    fetchMediaBlobMock.mockRejectedValueOnce(new Error("Network error"));
    rerender(
      <Wrapper>
        <AuthenticatedImage
          storageKey="captures/fail.webp"
          alt="Fehler"
          fallback={<span>FB</span>}
        />
      </Wrapper>,
    );

    await waitFor(() => {
      expect(screen.getByText("FB")).toBeInTheDocument();
    });
    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();

    fetchMediaBlobMock.mockResolvedValueOnce(
      new Blob(["corrupt"], { type: "image/webp" }),
    );
    const { container } = render(
      <Wrapper>
        <AuthenticatedImage storageKey="captures/corrupt.webp" alt="Kaputt" />
      </Wrapper>,
    );

    const img = await screen.findByRole("img", { name: "Kaputt" });
    fireEvent.error(img);

    expect(
      screen.queryByTestId("image-loading-placeholder"),
    ).not.toBeInTheDocument();
    expect(container.querySelector("svg")).toBeInTheDocument();
  });

  it("useMediaObjectUrl tracks checking auth, pending fetch, cleanup, and key changes", async () => {
    mockUseAuth.mockReturnValue({ status: "checking" } as ReturnType<
      typeof useAuth
    >);
    const Wrapper = createWrapper();

    const { result, rerender, unmount } = renderHook(
      ({ storageKey }: { storageKey: string | null }) =>
        useMediaObjectUrl(storageKey),
      {
        wrapper: Wrapper,
        initialProps: { storageKey: "captures/1.webp" },
      },
    );

    expect(result.current.isLoading).toBe(true);
    expect(result.current.url).toBeNull();
    expect(fetchMediaBlobMock).not.toHaveBeenCalled();

    const firstBlob = new Blob(["1"], { type: "image/webp" });
    const firstPending = deferred<Blob>();
    fetchMediaBlobMock.mockReturnValueOnce(firstPending.promise);

    mockUseAuth.mockReturnValue({ status: "authenticated" } as ReturnType<
      typeof useAuth
    >);
    rerender({ storageKey: "captures/1.webp" });

    expect(result.current.isLoading).toBe(true);
    expect(result.current.url).toBeNull();

    await act(async () => {
      firstPending.resolve(firstBlob);
      await firstPending.promise;
    });

    await waitFor(() => {
      expect(result.current.url).toBe("blob:mock-1");
      expect(result.current.isLoading).toBe(false);
    });

    const secondPending = deferred<Blob>();
    fetchMediaBlobMock.mockReturnValueOnce(secondPending.promise);
    rerender({ storageKey: "captures/2.webp" });

    expect(result.current.url).toBeNull();
    expect(result.current.isLoading).toBe(true);

    unmount();
    expect(revokeObjectUrlMock).toHaveBeenCalledWith("blob:mock-1");
  });
});
