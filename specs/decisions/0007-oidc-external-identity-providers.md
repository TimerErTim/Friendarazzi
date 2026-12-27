---
id: ADR-0007
title: OIDC external identity providers (Google, Apple, and generic OIDC)
status: Accepted
owner: TimerErTim
---

# ADR-0007 — OIDC external identity providers

## Context

Players asked for fast one-click sign-in via Google, Apple, or self-hosted OpenID Connect providers (`#41`, `#43`) without losing account isolation or exposing client secrets in the static Next.js frontend.

## Decision

1. **Separate `external_identity`, `oidc_auth_state`, `oidc_exchange_code` tables + `benutzer` FKs (Migration v7)**:
   - `external_identity` enforces both `UNIQUE (provider_id, subject)` and `UNIQUE (benutzer_id, provider_id)`.
   - `benutzer` holds nullable FKs `google_oidc_id` and `apple_oidc_id` (`REFERENCES external_identity(id) ON DELETE SET NULL`, partial unique indexes). A `Benutzer` is verified (`is_user_verified`) when its `google_oidc_id` or `apple_oidc_id` is set, its linked `Konto` is verified, or any generic external identity is linked.
   - `oidc_auth_state` stores `browser_binding_hash` (no `spent_at`) and `oidc_exchange_code` drops `spent_at`; both tables carry `expires_at` indexes and are deleted on spend.
2. **Hexagonal port `OidcProviderClient` + `openidconnect` v4 adapter (`crates/friendarazzi-oidc`)**:
   - `friendarazzi-core` defines `OidcProviderClient`, keeping HTTP, Discovery/JWKS caching, and JOSE verification out of core. Core returns typed `OidcCallbackOutcome` values with zero hardcoded frontend URLs.
   - `friendarazzi-oidc` delegates Discovery, JWKS caching/validation, PKCE, nonce, and ID-token verification to `openidconnect` v4 (`accept-string-booleans` for Apple's string `"email_verified": "true"`), and signs Apple ES256 client-secret JWTs via `jsonwebtoken` v9 with startup `.p8` PEM validation.
   - Discovery metadata/JWKS are cached for 1 hour with a 30-second forced-refresh cooldown on verification failure; HTTP uses `redirect::Policy::none()` and explicit timeouts.
3. **Browser-bound Login CSRF protection & zero tokens in redirect URLs**:
   - Unauthenticated login starts via `POST /api/auth/oidc/{provider}/start` (and authenticated flows via `POST /api/konto/anmeldemethoden/{provider}/start`), returning `200 { authorizationUrl }` and setting `__Host-friendarazzi_oidc_state` (`HttpOnly; Secure; SameSite=None; Path=/; Max-Age=600`).
   - Provider callbacks (`GET` and Apple `POST /api/auth/oidc/{provider}/callback`, throttled `30/15min` per IP) verify expiry and the cookie's binding hash *before* deleting the state row, verify the ID token outside SQLite write locks, clear the state cookie, and `302`-redirect to trailing-slash frontend routes with only a 120-second single-use opaque code (or structured error param).
   - The frontend exchanges the code via `POST /api/auth/oidc/exchange` for a normal `Session` + `HttpOnly` refresh cookie (`ADR-0004`).
4. **No silent account linking & safe lifecycle rules**:
   - If an unknown `(provider_id, subject)` resolves to an email already owned by an existing `Benutzer`, login redirects with `error=email_conflict` instructing explicit linking in `/optionen`.
   - New OIDC signups require `email` + `email_verified = true`, while repeat logins by existing `(provider_id, subject)` succeed even when Apple omits `email`.
   - Unlinking updates `Versioned<Benutzer>` to serialize concurrent unlinks and refuses `409 Conflict` when removing the last remaining login method.
   - `PasswortErstmaligSetzen` marks the newly created `Konto` verified when the user is already OIDC-verified so unlinking OIDC later preserves verified status.
   - `POST /api/benutzer/loeschung` rejects mutually present `passwort` + `reauthCode` (`400`) and clears the refresh cookie only on `200 OK`.
   - Multiple generic providers are configured via `oidcProviders` / `FRIENDARAZZI_OIDC_PROVIDERS` JSON array with duplicate/reserved-ID and partial-config rejection.
