import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import OptionsPage from "./page";

let mockEmailVerified = false;

vi.mock("next/navigation", () => ({
  useRouter: () => ({ replace: vi.fn() }),
}));

vi.mock("@/api/auth-provider", () => ({
  useAuth: () => ({ status: "authenticated" }),
}));

vi.mock("@/components/feedback/toast-provider", () => ({
  useToast: () => ({ success: vi.fn(), error: vi.fn() }),
}));

vi.mock("@/api/hooks", () => ({
  useBenutzerQuery: () => ({
    data: {
      id: "u1",
      eMailAdresse: "lena@example.at",
      displayName: "Lena",
      avatarStorageKey: null,
      goldMedalCount: 0,
      effectiveTitle: "Neuling",
      emailVerified: mockEmailVerified,
    },
  }),
  useNotificationPreferencesQuery: () => ({
    isLoading: false,
    isError: false,
    data: {
      defaultWatchGames: true,
      emailGameStarted: true,
      emailCapturePosted: true,
      emailGameCompleted: true,
    },
  }),
  useFriendarazziMutations: () => ({
    updateNotificationPreferences: {
      mutate: vi.fn(),
      isPending: false,
      isError: false,
      error: null,
    },
  }),
  useErfolgsmeldung: () => ({ melden: vi.fn(), verwerfen: vi.fn() }),
  useAuthMutations: () => ({
    deleteAccount: {
      mutate: vi.fn(),
      reset: vi.fn(),
      isPending: false,
      error: null,
    },
    resendVerificationEmail: { mutate: vi.fn(), isPending: false },
  }),
}));

function renderOptions() {
  const queryClient = new QueryClient();
  return render(
    <QueryClientProvider client={queryClient}>
      <OptionsPage />
    </QueryClientProvider>,
  );
}

describe("OptionsPage unverified notification hint", () => {
  beforeEach(() => {
    mockEmailVerified = false;
  });

  it("shows paused email hint and resend button when email is unverified", () => {
    renderOptions();
    expect(
      screen.getByText(/E-Mail-Benachrichtigungen sind pausiert/i),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Bestätigungs-Mail senden/i }),
    ).toBeInTheDocument();
  });

  it("hides paused email hint when email is verified", () => {
    mockEmailVerified = true;
    renderOptions();
    expect(
      screen.queryByText(/E-Mail-Benachrichtigungen sind pausiert/i),
    ).not.toBeInTheDocument();
  });
});
