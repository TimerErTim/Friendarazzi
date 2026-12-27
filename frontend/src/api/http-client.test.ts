import { afterEach, describe, expect, it, vi } from "vitest";

import { HttpFriendarazziApi } from "./http-client";

describe("HttpFriendarazziApi", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("does not clear an authenticated session when an in-flight restore() fails with 401 after oidcExchange", async () => {
    let rejectRenew: (() => void) | undefined;
    const fetchMock = vi
      .spyOn(globalThis, "fetch")
      .mockImplementation((input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof Request
              ? input.url
              : input.toString();
        if (url.endsWith("/session/erneuern")) {
          return new Promise<Response>((resolve) => {
            rejectRenew = () =>
              resolve(
                new Response(
                  JSON.stringify({
                    message: "unauthorized",
                    attachments: [],
                    sources: [],
                  }),
                  {
                    status: 401,
                    headers: { "Content-Type": "application/json" },
                  },
                ),
              );
          });
        }
        if (url.endsWith("/auth/oidc/exchange")) {
          return Promise.resolve(
            new Response(JSON.stringify({ accessToken: "tok-oidc-1" }), {
              status: 200,
              headers: { "Content-Type": "application/json" },
            }),
          );
        }
        return Promise.reject(new Error(`Unexpected fetch: ${url}`));
      });

    const api = new HttpFriendarazziApi("https://api.example.test");
    const restorePromise = api.restore();
    await api.oidcExchange("code-123");
    expect(api.getSnapshot().status).toBe("authenticated");

    rejectRenew?.();
    await restorePromise;
    expect(api.getSnapshot().status).toBe("authenticated");
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it("calls POST /auth/oidc/{provider}/start and returns authorizationUrl", async () => {
    const fetchMock = vi
      .spyOn(globalThis, "fetch")
      .mockImplementation((input) => {
        const req = input instanceof Request ? input : null;
        expect(req?.method).toBe("POST");
        expect(req?.url).toBe(
          "https://api.example.test/auth/oidc/google/start",
        );
        return Promise.resolve(
          new Response(
            JSON.stringify({
              authorizationUrl: "https://accounts.google.com/o/oauth2/auth?s=1",
            }),
            {
              status: 200,
              headers: { "Content-Type": "application/json" },
            },
          ),
        );
      });

    const api = new HttpFriendarazziApi("https://api.example.test");
    const url = await api.oidcStartLogin("google", "/games");
    expect(url).toBe("https://accounts.google.com/o/oauth2/auth?s=1");
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});
