import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { AppShell } from "./app-shell";

const mockResend = vi.fn();
let mockEmailVerified = false;

vi.mock("next/navigation", () => ({
  usePathname: () => "/games",
}));

vi.mock("@/api/auth-provider", () => ({
  useAuth: () => ({ status: "authenticated" }),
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
  useNotificationsQuery: () => ({ data: { unreadCount: 0 } }),
  useAuthMutations: () => ({
    logout: { mutate: vi.fn(), isPending: false },
    deleteAccount: { isPending: false },
    resendVerificationEmail: { mutate: mockResend, isPending: false },
  }),
}));

vi.mock("@/components/feedback/toast-provider", () => ({
  useToast: () => ({ success: vi.fn(), error: vi.fn() }),
}));

vi.mock("@/components/friendarazzi/player-avatar", () => ({
  PlayerAvatar: () => <span data-testid="avatar">L</span>,
}));

function renderShell() {
  const queryClient = new QueryClient();
  return render(
    <QueryClientProvider client={queryClient}>
      <AppShell>
        <div>Page content</div>
      </AppShell>
    </QueryClientProvider>,
  );
}

describe("AppShell unverified indicator", () => {
  beforeEach(() => {
    mockEmailVerified = false;
    mockResend.mockReset();
  });

  it("shows subtle exclamation mark badge on profile menu without an Alert banner", () => {
    renderShell();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", {
        name: /Profilmenü öffnen – E-Mail-Adresse noch nicht bestätigt/i,
      }),
    ).toBeInTheDocument();
    expect(screen.getByText("!")).toBeInTheDocument();
  });

  it("hides exclamation mark badge once verified", () => {
    mockEmailVerified = true;
    renderShell();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByText("!")).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Profilmenü öffnen" }),
    ).toBeInTheDocument();
  });
});
