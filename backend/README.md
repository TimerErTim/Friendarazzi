# Backend

The backend is implemented using [libsql](https://libsql.org) (SQLite) with a hexagonal architecture in Rust.

## Architecture

The backend follows the Hexagonal Architecture (Ports and Adapters) pattern:

- **Core Domain**: Pure Rust business logic and repository traits.
- **Persistence Adapter**: Implementation of repository traits using `libsql`.
- **Standalone Server**: REST API using `poem-openapi`.

Every use case runs through `App::execute`, which takes an `AuthContext` naming the acting identity
(`Anonymous` or a logged-in `Benutzer`). The API layer extracts it from the bearer token; the core
decides authorisation inside the use case body.

## Standalone Server

To run the standalone webserver:

```bash
mise run dev:server
```

To populate a database with sample development data (4 users with password `friendarazzi`, games across every lifecycle stage, boards, captures, and notifications):

```bash
cargo run -p friendarazzi-server -- seed
# Or seed automatically before starting the server:
mise run dev:server -- --seed
```

### Configuration

Resolution order: **config path → file → env → CLI**.

Default file: `friendarazzi-server.json` in the current working directory. Override with `FRIENDARAZZI_CONFIG_PATH` or `--config-path`. Missing default file falls back to built-in defaults. An explicit path that is missing or malformed is an error.

mise sets environment variables for the server suitable for a dev environment automatically. `SUBPATH` (default `/`) sets the API mount prefix; routes are served below `<SUBPATH>/api`.

| Source | Keys |
|--------|------|
| File (camelCase JSON) | `bindAddress`, `bindPort`, `subpath`, `databaseUrl`, `objectStoreDir`, `logDir`, `signingKeyPath`, `tokenIssuer`, `tokenAudience`, `frontendBasisUrl`, `smtpHost`, `smtpPort`, `smtpVerschlüsselung`, `smtpBenutzername`, `smtpPasswort`, `smtpAbsender`, `otlpEndpoint`, `otlpUsername`, `otlpPassword`, `otlpStreamName`, `otelServiceName`, `oidcProviders` |
| Env / CLI | `FRIENDARAZZI_BIND_ADDRESS` / `--bind-address`, `FRIENDARAZZI_BIND_PORT` / `--bind-port`, `SUBPATH` / `--subpath`, `FRIENDARAZZI_DATABASE_URL` / `--database-url`, `FRIENDARAZZI_OBJECT_STORE_DIR` / `--object-store-dir`, `FRIENDARAZZI_LOG_DIR` / `--log-dir`, `FRIENDARAZZI_SIGNING_KEY_PATH` / `--signing-key-path`, `FRIENDARAZZI_TOKEN_ISSUER` / `--token-issuer`, `FRIENDARAZZI_TOKEN_AUDIENCE` / `--token-audience`, `FRIENDARAZZI_FRONTEND_BASIS_URL` / `--frontend-basis-url`, `FRIENDARAZZI_SMTP_HOST` / `--smtp-host`, `FRIENDARAZZI_SMTP_PORT` / `--smtp-port`, `FRIENDARAZZI_SMTP_VERSCHLUESSELUNG` / `--smtp-verschlüsselung`, `FRIENDARAZZI_SMTP_BENUTZERNAME` / `--smtp-benutzername`, `FRIENDARAZZI_SMTP_PASSWORT` / `--smtp-passwort`, `FRIENDARAZZI_SMTP_ABSENDER` / `--smtp-absender`, `FRIENDARAZZI_OTLP_ENDPOINT` / `--otlp-endpoint`, `FRIENDARAZZI_OTLP_USERNAME` / `--otlp-username`, `FRIENDARAZZI_OTLP_PASSWORD` / `--otlp-password`, `FRIENDARAZZI_OTLP_STREAM_NAME` / `--otlp-stream-name`, `FRIENDARAZZI_OTEL_SERVICE_NAME` / `--otel-service-name` |
| CORS (env only) | `FRIENDARAZZI_CORS_ORIGIN` — optional comma-separated extra allowed origins; the configured frontend origin and documented loopback dev origins are allowed by default |
| OIDC (optional env/CLI/file) | Google: `FRIENDARAZZI_OIDC_GOOGLE_CLIENT_ID`, `FRIENDARAZZI_OIDC_GOOGLE_CLIENT_SECRET`; Apple: `FRIENDARAZZI_OIDC_APPLE_CLIENT_ID`, `FRIENDARAZZI_OIDC_APPLE_TEAM_ID`, `FRIENDARAZZI_OIDC_APPLE_KEY_ID`, `FRIENDARAZZI_OIDC_APPLE_PRIVATE_KEY_PATH` (or `_PEM`); Generic (multi): `FRIENDARAZZI_OIDC_PROVIDERS` (JSON array of `{id, displayName?, issuerUrl, clientId, clientSecret, scopes?}`) or single-provider env vars `FRIENDARAZZI_OIDC_GENERIC_ID`, `FRIENDARAZZI_OIDC_GENERIC_DISPLAY_NAME`, `FRIENDARAZZI_OIDC_GENERIC_ISSUER`, `FRIENDARAZZI_OIDC_GENERIC_CLIENT_ID`, `FRIENDARAZZI_OIDC_GENERIC_CLIENT_SECRET`, `FRIENDARAZZI_OIDC_GENERIC_SCOPES` |
| Tracing | `FRIENDARAZZI_LOG_LEVEL` (default `info`); OTLP trace export activates when `FRIENDARAZZI_OTLP_ENDPOINT` (or `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` / `OTEL_EXPORTER_OTLP_ENDPOINT`) is set, using `FRIENDARAZZI_OTLP_USERNAME`/`PASSWORD` (or `ZO_ROOT_USER_EMAIL`/`PASSWORD`) for HTTP Basic auth |

Notes on the account keys:

- `signingKeyPath` is optional, and production leaves it unset. Absent, the server generates an
  Ed25519 key per process. That does **not** invalidate issued tokens on restart: each session row
  stores the public key its access token was signed under, so verification reads the row and a new
  process key only affects sessions it issues from then on (AC-17). Set a PKCS#8 PEM path only to
  pin one key across processes; there is no key id and no key table either way.
  The value matters in one place: a renewed session's successor row must carry the key that
  actually signs its token, which is what `Session::erneuern` takes as its `public_key_hex` argument.
- `tokenIssuer` and `tokenAudience` are the `iss` and `aud` claims, verified on every request.
- `frontendBasisUrl` is where the browser app is served (`http://localhost:3001` by default). Mailed
  links are this origin plus the product's own route — `/registrierung/bestaetigen` and `/passwort`
  — and OIDC callbacks redirect to `/anmeldung/oidc/` or `/optionen/` using the same origin.
  OIDC login starts via `POST /api/auth/oidc/:provider/start`, setting a `__Host-friendarazzi_oidc_state`
  (`HttpOnly; Secure; SameSite=None; Path=/`) browser-binding cookie cleared on callback redirect.
- `smtpHost` absent means "no relay": mails fail and are logged, never failing the request (NFR-5).
- `smtpVerschlüsselung` accepts `klar`, `start-tls`, or `implizit` (kebab-case, as `clap` spells a
  `ValueEnum`). `startTls` is rejected at startup, not silently ignored. Under `start-tls` or
  `implizit` the certificate is verified against `smtpHost`, so that value must be the name the
  certificate is issued for; there is no separate certified-name override.
- The trust store is the compiled-in Mozilla root set. A public CA certificate verifies; a
  self-signed or private-CA certificate cannot, and there is no configuration to add a root.
- `GET /api/health/mail` answers from the last recorded verdict. A read that finds no verdict, a
  failed one, or an `Ok` older than a minute starts one probe in the background, which logs in to
  the relay and records the result. The route never waits on it, so a broken relay never slows or
  fails a request (NFR-5). `GET /api/health` stays the literal `OK` and does
  not depend on mail; the Compose healthcheck requires both.

### Transactional mail in development

Development and tests use [Mailpit](https://mailpit.axllent.org), a local SMTP catcher with a web
UI, so no real address receives anything:

```bash
mise daemons start mailpit   # SMTP 127.0.0.1:1026, web UI http://127.0.0.1:8034
```

The e2e suite does the same through the mise `mailpit` daemon. Confirmation and recovery mails open
in the web UI, and the link in them is `frontendBasisUrl` plus `/registrierung/bestaetigen` or `/passwort`.

## Docker Compose deployment

The VPS Compose deployment, environment template, Caddy configuration, and operator runbook are in [`docs/deployment.md`](../docs/deployment.md). The deployed image contains the release binary CI built and tested; the VPS compiles nothing, so `mise` is not installed there.

## Spec Export

To export the OpenAPI spec:

```bash
mise run sync:openapi
```
