import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ApiError } from "@/api/errors";
import {
  type LoginMethodsResponse,
  OidcAccountActionMode,
  OidcProviderKindSchema,
} from "@/api/friendarazzi-api";

import OptionsPage from "./page";

const mockReplace = vi.fn();
const mockMelden = vi.fn();
let mockEmailVerified = false;
let mockSearchQuery = "";
let mockLoginMethods: LoginMethodsResponse | undefined;
let mockLoginMethodsLoading = false;
const mockDeleteMutate = vi.fn();
let mockDeleteError: unknown = null;
const mockUnlinkMutate = vi.fn();
const mockSetPasswordMutate = vi.fn();
const mockStartOidcActionMutate = vi.fn();

vi.mock("next/navigation", () => ({
  useRouter: () => ({ replace: mockReplace, push: vi.fn() }),
  useSearchParams: () => new URLSearchParams(mockSearchQuery),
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
  useErfolgsmeldung: () => ({
    melden: mockMelden,
    verwerfen: vi.fn(),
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
  useLoginMethodsQuery: () => ({
    isLoading: mockLoginMethodsLoading,
    isError: false,
    data: mockLoginMethods,
  }),
  useFriendarazziMutations: () => ({
    updateNotificationPreferences: {
      mutate: vi.fn(),
      isPending: false,
      isError: false,
      error: null,
    },
  }),
  useAuthMutations: () => ({
    deleteAccount: {
      mutate: mockDeleteMutate,
      isPending: false,
      error: mockDeleteError,
      reset: vi.fn(),
    },
    resendVerificationEmail: { mutate: vi.fn(), isPending: false },
    unlinkExternalIdentity: {
      mutate: mockUnlinkMutate,
      isPending: false,
      error: null,
    },
    setInitialPassword: {
      mutate: mockSetPasswordMutate,
      isPending: false,
      error: null,
      reset: vi.fn(),
    },
    startOidcAccountAction: {
      mutate: mockStartOidcActionMutate,
      isPending: false,
      error: null,
    },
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

describe("OptionsPage verification hint, Anmeldemethoden & passwordless deletion", () => {
  beforeEach(() => {
    mockEmailVerified = false;
    mockSearchQuery = "";
    mockLoginMethodsLoading = false;
    mockReplace.mockReset();
    mockMelden.mockReset();
    mockDeleteMutate.mockReset();
    mockDeleteError = null;
    mockUnlinkMutate.mockReset();
    mockSetPasswordMutate.mockReset();
    mockStartOidcActionMutate.mockReset();
    mockLoginMethods = {
      hasPassword: false,
      externalIdentities: [
        {
          id: "id-apple-1",
          providerId: "apple",
          providerDisplayName: "Apple",
          providerEmail: "relay@privaterelay.appleid.com",
          createdAt: "2026-11-28T12:00:00Z",
        },
      ],
      availableProviders: [
        {
          id: "apple",
          kind: OidcProviderKindSchema.apple,
          displayName: "Apple",
        },
        {
          id: "google",
          kind: OidcProviderKindSchema.google,
          displayName: "Google",
        },
        {
          id: "keycloak",
          kind: OidcProviderKindSchema.generic,
          displayName: "Mein SSO",
        },
      ],
    };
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

  it("disables unlinking the final login method and offers linking + setting initial password", () => {
    renderOptions();

    expect(screen.getByText("Kein Passwort gesetzt")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Trennen" })).toBeDisabled();

    fireEvent.click(
      screen.getByRole("button", { name: /Mit Google verknüpfen/i }),
    );
    expect(mockStartOidcActionMutate).toHaveBeenCalledWith(
      { providerId: "google", mode: OidcAccountActionMode.link },
      expect.any(Object),
    );

    fireEvent.click(
      screen.getByRole("button", { name: /Passwort festlegen/i }),
    );
    const pwInput = screen.getByLabelText("Neues Passwort", {
      selector: "input",
    });
    const confirmInput = screen.getByLabelText("Passwort bestätigen", {
      selector: "input",
    });
    fireEvent.change(pwInput, { target: { value: "korrekt-pferd-batterie" } });
    fireEvent.change(confirmInput, {
      target: { value: "korrekt-pferd-batterie" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: /Passwort speichern/i }),
    );
    expect(mockSetPasswordMutate).toHaveBeenCalledWith(
      "korrekt-pferd-batterie",
      expect.any(Object),
    );
  });

  it("supports passwordless account deletion via OIDC re-authentication code", () => {
    mockSearchQuery = "delete_reauth_code=reauth-tok-123";
    renderOptions();

    expect(mockReplace).toHaveBeenCalledWith("/optionen");
    expect(screen.getByText(/Identität bestätigt/i)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Endgültig löschen/i }));
    expect(mockDeleteMutate).toHaveBeenCalledWith(
      { reauthCode: "reauth-tok-123", bestaetigt: true },
      expect.any(Object),
    );
  });

  it("hides confirmed alert and offers re-auth when deleteAccount fails", () => {
    mockSearchQuery = "delete_reauth_code=reauth-tok-expired";
    mockDeleteError = new ApiError("Invalid reauth code", undefined, 401);
    renderOptions();

    expect(screen.queryByText(/Identität bestätigt/i)).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Erneut mit Apple bestätigen/i }),
    ).toBeInTheDocument();
    expect(
      screen.getAllByText(
        /Die Bestätigung ist ungültig oder das Passwort ist falsch\./i,
      ).length,
    ).toBeGreaterThanOrEqual(1);
  });

  it("shows provider displayName for oidc_linked feedback", () => {
    mockSearchQuery = "oidc_linked=keycloak";
    renderOptions();

    expect(mockMelden).toHaveBeenCalledWith(
      "Anbieter „Mein SSO“ erfolgreich verknüpft.",
    );
    expect(mockReplace).toHaveBeenCalledWith("/optionen");
  });

  it("renders loading placeholder and disables confirm delete while loginMethods are loading", () => {
    mockLoginMethodsLoading = true;
    mockLoginMethods = undefined;
    renderOptions();

    fireEvent.click(screen.getByRole("button", { name: /Konto löschen/i }));
    expect(
      screen.getByText(/Prüfe deine Anmeldemethoden/i),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Endgültig löschen/i }),
    ).toBeDisabled();
  });
});
