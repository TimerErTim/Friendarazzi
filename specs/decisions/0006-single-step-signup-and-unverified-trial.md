---
id: ADR-0006
title: Single-step signup, async email verification, and 1-game unverified trial
status: Accepted
owner: TimerErTim
---

# ADR-0006 — Single-step signup, async verification, and 1-game trial

## Context

Previously, `RegistrierungStarten` → email link → `RegistrierungAbschließen` required every guest following an invite link to leave the browser, open their mail app, click a confirmation link, and only then choose a password before joining a lobby. Additionally, `GET /api/games/by-code/:invite_code` required authentication, leaving invited guests on an opaque login/register wall without seeing what game they were invited to.

## Decision

1. **No accountless play, single-step registration**: Keep mandatory user accounts, but collapse registration into one step (`POST /api/registrierung`: email, password, optional display name, max 60 characters). Registration creates both the `Benutzer` and an unverified password `Konto` (`konto.verified_at = NULL`, linked via `benutzer.konto_id`), immediately issues an active `Session`, and sends an async confirmation mail linking to `/registrierung/bestaetigen?token=...`. Duplicate email addresses fail early (before Argon2 hashing) with `409 Conflict` (`"Diese E-Mail-Adresse ist bereits vergeben"`).
2. **Konto-owned verification & 1-game limit**: Email verification lives on `Konto.verified_at` (fail-closed default `None` in `NeuesKonto::neu`). A `Benutzer` is considered verified when at least one associated credential (`Konto`) is verified. Unverified users may create or join **at most one game lifetime** (`CreateGame` and `JoinGame` validate game state before checking quota, serialize concurrent mutations by bumping `Versioned<Benutzer>`, and reject a second game with `403 Forbidden`). Unverified users receive in-app notifications normally, can upload avatars, request password resets, and edit notification preferences (with a subtle hint in `/optionen` noting emails stay paused until verified).
3. **Verification, password reset & resend endpoints**: Public `POST /api/konto/email/bestaetigen` deletes the confirmation token on spend, maps double-clicks to `400`, and sets `konto.verified_at`. `PasswortWiederherstellen` deletes the recovery token on spend and also verifies `konto.verified_at` (since it proves inbox ownership). Authenticated `POST /api/konto/email/bestaetigung-erneut` is throttled per `BenutzerId` (3/hr), keeps previous links intact if SMTP fails (returning `503`), and removes old tokens only after delivery succeeds.
4. **Throttling & UI indicator**: Unauthenticated routes throttle by IP only (dropping spoofable `User-Agent`/`Accept-Language` headers), raising `Registrierung` to `20/hr` per IP and adding `InvitePreview` (`60/15min` per IP). Rather than a layout-shifting banner, `AppShell` shows a subtle `!` indicator next to the profile avatar with a resend action inside the profile dropdown.
5. **Public invite preview**: `GET /api/games/by-code/:invite_code` is readable anonymously (IP-throttled) and returns `GameInvitePreview` (invite code, title, grid size, visibility mode, status, player count) without internal game IDs or player PII. `/join` hides the join/register CTAs when a game is no longer in `Lobby`.
