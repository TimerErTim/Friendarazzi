import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ApiError } from "@/api/errors";
import {
  type OidcProviderItem,
  OidcProviderKindSchema,
} from "@/api/friendarazzi-api";

import {
  EmailVerificationPage,
  LoginPage,
  OidcCallbackPage,
  RegistrationPage,
} from "./auth-pages";

const mockReplace = vi.fn();
let mockSearchQuery = "";
let mockRegisterError: unknown = null;
let mockProviders: OidcProviderItem[] = [];
const mockRegisterMutate = vi.fn();
const mockConfirmEmailMutate = vi.fn();
const mockExchangeOidcMutate = vi.fn();
const mockStartOidcLoginMutate = vi.fn();
let mockConfirmSuccess = false;

vi.mock("next/navigation", () => ({
  useRouter: () => ({ replace: mockReplace, push: vi.fn() }),
  useSearchParams: () => new URLSearchParams(mockSearchQuery),
}));

vi.mock("@/api/hooks", () => ({
  useAuthProvidersQuery: () => ({
    data: { providers: mockProviders },
  }),
  useAuthMutations: () => ({
    login: { mutate: vi.fn(), isPending: false, error: null },
    exchangeOidc: {
      mutate: mockExchangeOidcMutate,
      isPending: false,
      isError: false,
      error: null,
    },
    startOidcLogin: {
      mutate: mockStartOidcLoginMutate,
      isPending: false,
      error: null,
    },
    register: {
      mutate: mockRegisterMutate,
      isPending: false,
      error: mockRegisterError,
    },
    confirmEmail: {
      mutate: mockConfirmEmailMutate,
      isPending: false,
      isSuccess: mockConfirmSuccess,
      isError: false,
      error: null,
    },
    resendVerificationEmail: { mutate: vi.fn(), isPending: false },
    forgotPassword: { mutate: vi.fn(), isPending: false, error: null },
    resetPassword: { mutate: vi.fn(), isPending: false, error: null },
  }),
}));

describe("Auth pages & OIDC flows", () => {
  beforeEach(() => {
    mockSearchQuery = "";
    mockRegisterError = null;
    mockConfirmSuccess = false;
    mockProviders = [];
    mockReplace.mockReset();
    mockRegisterMutate.mockReset();
    mockConfirmEmailMutate.mockReset();
    mockExchangeOidcMutate.mockReset();
    mockStartOidcLoginMutate.mockReset();
    window.history.replaceState(null, "", "/registrierung/bestaetigen");
  });

  it("submits single-step registration with optional display name and shows 409 conflict message", () => {
    mockRegisterError = new ApiError(
      "Diese E-Mail-Adresse ist bereits vergeben",
      {
        message: "Diese E-Mail-Adresse ist bereits vergeben",
        attachments: [],
        sources: [],
      },
      409,
    );

    render(<RegistrationPage />);

    fireEvent.change(screen.getByLabelText(/E-Mail-Adresse/i), {
      target: { value: "lena@example.at" },
    });
    fireEvent.change(screen.getByLabelText(/Anzeigename/i), {
      target: { value: "Lena" },
    });
    const [pwInput, confirmInput] = screen.getAllByLabelText(/Passwort/i);
    fireEvent.change(pwInput, {
      target: { value: "korrekt-pferd-batterie" },
    });
    fireEvent.change(confirmInput, {
      target: { value: "korrekt-pferd-batterie" },
    });

    fireEvent.click(screen.getByRole("button", { name: /Konto erstellen/i }));
    expect(mockRegisterMutate).toHaveBeenCalledWith(
      {
        eMailAdresse: "lena@example.at",
        passwort: "korrekt-pferd-batterie",
        displayName: "Lena",
      },
      expect.any(Object),
    );
    expect(
      screen.getByText("Diese E-Mail-Adresse ist bereits vergeben."),
    ).toBeInTheDocument();
  });

  it("does not hijack token query params on /registrierung", () => {
    mockSearchQuery = "token=tok-123";
    render(<RegistrationPage />);
    expect(mockConfirmEmailMutate).not.toHaveBeenCalled();
    expect(
      screen.getByRole("heading", { name: /Konto erstellen/i }),
    ).toBeInTheDocument();
  });

  it("auto-POSTs email verification token on mount and strips only token from URL bar", () => {
    mockSearchQuery = "token=tok-123";
    mockConfirmSuccess = true;
    window.history.replaceState(
      null,
      "",
      "/registrierung/bestaetigen?token=tok-123&redirect=%2Fgames",
    );
    const replaceSpy = vi.spyOn(window.history, "replaceState");

    render(<EmailVerificationPage />);
    expect(mockConfirmEmailMutate).toHaveBeenCalledWith("tok-123");
    expect(replaceSpy).toHaveBeenCalledWith(
      null,
      "",
      "/registrierung/bestaetigen?redirect=%2Fgames",
    );
    expect(
      screen.getByText(/Deine E-Mail-Adresse ist bestätigt/i),
    ).toBeInTheDocument();
    replaceSpy.mockRestore();
  });

  it("renders dynamic OIDC provider buttons and starts login via POST mutation", () => {
    mockSearchQuery = "redirect=%2Fjoin%3Fcode%3DABCD23";
    const { rerender } = render(<LoginPage />);
    expect(
      screen.queryByRole("button", { name: /Mit Google anmelden/i }),
    ).not.toBeInTheDocument();

    mockProviders = [
      {
        id: "google",
        kind: OidcProviderKindSchema.google,
        displayName: "Google",
      },
      {
        id: "apple",
        kind: OidcProviderKindSchema.apple,
        displayName: "Apple",
      },
    ];
    rerender(<LoginPage />);

    fireEvent.click(
      screen.getByRole("button", { name: /Mit Google anmelden/i }),
    );
    expect(mockStartOidcLoginMutate).toHaveBeenCalledWith(
      { providerId: "google", nextPath: "/join?code=ABCD23" },
      expect.any(Object),
    );
    expect(
      screen.getByRole("button", { name: /Mit Apple anmelden/i }),
    ).toBeInTheDocument();
  });

  it("shows loading state immediately on callback mount, exchanges code once, and renders email_conflict", () => {
    mockSearchQuery = "code=oidc-code-1&next=%2Fgames";
    const { unmount } = render(<OidcCallbackPage />);
    expect(screen.getByText(/Sitzung wird gestartet/i)).toBeInTheDocument();
    expect(mockExchangeOidcMutate).toHaveBeenCalledWith(
      "oidc-code-1",
      expect.any(Object),
    );
    unmount();

    mockExchangeOidcMutate.mockReset();
    mockProviders = [
      {
        id: "google",
        kind: OidcProviderKindSchema.google,
        displayName: "Google",
      },
    ];
    mockSearchQuery = "error=email_conflict&provider=google";
    render(<OidcCallbackPage />);
    expect(mockExchangeOidcMutate).not.toHaveBeenCalled();
    expect(
      screen.getByText(/existiert bereits ein Konto.*\(Google\)/i),
    ).toBeInTheDocument();
  });
});
