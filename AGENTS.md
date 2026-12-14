# AGENTS.md — embryooptions-cli

`embryooptions` is a read-only CLI for a member's storage bills on
Embryo Options, the portal IVF clinics use to bill for keeping embryos,
eggs, sperm or testicular tissue frozen: the account, the billing history
and the payments made. Each clinic has its own web app on
`<clinic>.embryooptions.com`; all of them call one member API,
`member-api.prod.embryooptions.com`, with the member's access token.
`embryooptions` signs in per profile through the clinic's web app, reads
that API, and emits FHIR for a personal medical-records store
(`records-stream/v1`, `medrec import --from embryooptions`). It conforms to
piekstra-cli/1 and the `health-records/v1` profile, on the `pk-cli-*` crates
from [cli-common](https://github.com/piekstra/cli-common) and
`pk-med-records` from [medical-common](https://github.com/own-your-health/medical-common).
Every `pk-cli-*` stays on the cli-common tag medical-common pins.

Status: the sign-in, sessions, the token refresh, `api` and the readers
are built, tested offline against synthetic answers and work against the
site. `docs/api.md` marks a field seen on the site *observed* and one read
from the JavaScript alone *bundle*, and lists what is not confirmed (Open
questions).

## Layout

| File | Owns |
|---|---|
| `src/cli.rs` | the clap tree |
| `src/app.rs` | dispatch, argument checks, `Host` (what `profiles` removes and lists), config, info, output |
| `src/auth.rs` | `auth login` (`--clinic`, `--browser`, `--stdin`), `status`, `logout` of one `--profile`, `auth reset` (`reset_done`, `auth-reset/v1`'s shared fields): the browser-profile seams. `auth key` is in `src/app.rs`; it and `auth reset` refuse `--profile` |
| `src/session.rs` | `SessionStore`: get, put and delete a profile's session (clinic, tokens, user agent) in the vault; the only code that knows where it lives |
| `src/site.rs` | `Clinic`, the sign-in's browser capture (`TOKENS_JS`) and the token check (`SESSION_CHECK`, `judge`) |
| `src/token.rs` | the access token's claims, read locally (member id, clinic id, expiry), and what `--stdin` accepts |
| `src/client.rs` | the reads: the token headers (`token_headers`), the token refresh (`refresh`), pacing, `refuse` (answers to exit codes), and `api_path` / `ApiPath::resolve`, which check an `api` path is the member's own read before it is sent |
| `src/bill.rs` | the bill model (accounts, bills and their charge lines, payments, statements, receipts) and its FHIR mapping (`docs/fhir.md`). The same file is in flywire-cli, peryourhealth-cli and embryooptions-cli, differing only in the CLI's name in two doc comments: a change to it is made in all three. It needs serde_json's `arbitrary_precision` (Cargo.toml) to keep money's decimal spelling; its unit test fails without it |
| `src/portal.rs` | the signed-in commands (`Env`: where sessions are kept and which API is read; `Site`, which renews a token due to expire and refuses one it cannot renew before a request, and `Site::read`, a reader's JSON read through the same path check as `api`) |
| `src/reads.rs` | what the API's answers say: the account, the clinic, the billing history's rows and their kind (`kind_of`), the upcoming bill, and the bill model's account, bills and payments from them |
| `src/readers.rs` | the reader commands' documents and the `records export` stream: `book` reads the account, the clinic and every page of the history once per command |
| `docs/api.md` | the site as observed or read from its code, and the traps |

## Medical data rules

These are not negotiable.

- The repository carries no personal data, in code, fixtures, docs, commits,
  pull requests or issues: no user names, member ids, tokens, a real
  person's clinic, names, amounts, freeze dates or dates of service. Test
  data is synthetic (`exampleclinic`, member 4242); `tests/no_personal_data.rs`
  scans every tracked file for the shapes personal data takes.
- Records and their contents are never sent to an outside service: no
  health-data aggregator, cloud OCR or other company's API. A Claude session
  is not one of these (the project owner's decision, 2026-11-17). A session
  may read, print and summarize the real bills its user's own profiles
  reach, when the work needs it: debugging a real export, mapping the API
  with real answers, checking a pull. Real data stays out of tracked files,
  commits, pull requests and issues. A raw capture is deleted from `/tmp`
  once it has served.
- No FHIR or SMART libraries, no aggregators. The FHIR here is mapped by
  hand in `src/bill.rs`; general-purpose crates are fine.
- Read-only. Nothing writes to Embryo Options: every request is a `GET` of
  the member's own path, and `api` refuses by name the paths that act,
  because the API takes some actions as `GET`s (`docs/api.md`, Traps). It
  never pays, schedules or cancels a payment, stores or changes a payment
  method, chooses or changes a disposition, signs or renews a consent,
  books or cancels a collection appointment, or reads the matching site. A
  write would need SPEC §1.3's confirmation gate and a change to this
  paragraph in the same commit; a step on the site that would do any of
  these is the owner's decision, never the CLI's.

## Profiles, the clinic and the session

Every command that reads the site or uses its sign-in takes `--profile <NAME>`
(medical-common DESIGN.md §1.1), which must be configured (`profiles add`); a
missing or unknown one is exit 2 listing the configured ones, and a lone
profile is never picked. `profiles` is cli-common's.

What is kept for a profile is named by `StoredProfile::storage()`, never by the
profile's name, which a rename changes. The patient's id is hashed from the
name the profile was added with (`Site::added_as`), so a rename does not give a
member a second record. Every write and removal of a session goes through
`SessionStore::lock`, which is not re-entrant. A renewal goes on only with the
same member at the same clinic (`Session::same_account`). Only `Held::Lost` may
be replaced or removed unread: an error is a keychain that did not give the key,
and stops a command with nothing changed. A key read without a terminal ends after 60 seconds
(exit 3, `key_not_read`): stop calling the command and tell the owner, since
each run raises another dialog.

A profile is one Embryo Options login, and a login belongs to one clinic.
`auth login --clinic <SLUG>` names it (a DNS label, `site::Clinic`); it is
stored with the session, so the profile's later sign-ins reuse it, and
`auth logout` forgets it. The config holds the profile
names and their storage names.

A session is the vault entry `<storage name>/session`
(`pk_cli_auth::vault::Vault::for_binary("embryooptions")`: one keychain item,
`vault-key` in `piekstra.embryooptions`, and an encrypted file per entry
under `~/.config/embryooptions/vault/`): the clinic, the access token, the
refresh token, the browser's user agent and the capture time. A `--browser`
sign-in runs in the profile's own kept Chrome profile
(`Launch::profile_name`). `profiles remove` removes that
browser profile, the session, then the profile; `auth reset` is `Vault::clear`
under the lock.

The sign-in is the clinic web app's own: user name, password and an
invisible reCAPTCHA. Never work around the reCAPTCHA or drive the sign-in
headless. The window `auth login --browser` opens is a plain Chrome with
`--remote-debugging-port=0`; a session filling the sign-in for the owner
drives it through the port in `DevToolsActivePort` in the profile directory
(the `browser-explore` harness, `--port`). The capture reads `localStorage`
`accessToken` and `refreshToken` with an expression, and confirms the token
with one read of `/api/Members/{memberId}/MemberAccount/Member`.

The member id is the token's `user.UserId`, read locally (`token::claims`).
Tokens, the member id and the user name never reach argv or output; errors
name paths with `{memberId}` in the member's place.

The web app sends no `Authorization` header and no cookies; the API
answers `Authorization: Bearer` with 401. Every read sends the access token
as `X-XSRF-TOKEN: Bearer <token>` and the clinic's id as `IvfCenterId`
(`client::token_headers`), as the app does.

An access token lasts about 10 minutes, and the API answers an expired one
with 403. The app renews on a 403 with `GET /api/Auth/RefreshToken`, the
refresh token in the same header, and gets a new pair. `Site::open` renews
instead before the first read, when the access token expires within
`portal::REFRESH_MARGIN` (60 s), under `SessionStore::renew`: cli-common's
`RefreshLock` (DESIGN.md §1.7) is held from the read of the stored session
to the write of the new pair, and nothing is sent if another process
renewed or signed in meanwhile. That trigger is the local clock, so
`Site::api` also renews once per command when a read is answered 403
(`Reason::Forbidden`) and sends the read again. A sign-in calls
`before_signin` before the browser opens or stdin is read, and stores through
cli-common's `browser_signin` or `store_signin`. `SessionStore::delete` takes
no lock itself: `auth logout` runs it under `RefreshLock::forget_settling` and
`profiles remove` under `remove_with_browser`. `clear` and `remove_leftover` go
through `RefreshLock::forget`. A refresh that fails otherwise than refused
leaves a token not yet expired to be read with, with a warning. A refresh
answered 401 or 403, or an expired token with no refresh token, is exit 3
with the remedy
`auth login --browser --clinic <SLUG> --profile <NAME> --overwrite`, the
clinic filled in from the session. How long a refresh token lasts is not
published, and it can be refused after days without use.

`client::Client` sends one `GET` at a time, at least `client::PACE` apart,
follows no redirect, and maps answers to exit codes: a 401 is 3; a 404 is
4; a redirect, a 403, a 429 and a 5xx are 5.

## Tests are offline, always

`cargo test` reads no real keychain item or browser profile, stores no
session in the real vault, and contacts nothing beyond loopback. Every test
that runs a credential-reading command sets
`EMBRYOOPTIONS_KEYCHAIN_SERVICE=piekstra.embryooptions.hermetic-tests`, a
service that holds nothing, with a temp `XDG_CONFIG_HOME`. Tokens in tests
are built by `token::test_token` from synthetic claims.

- `tests/cli_surface.rs`: every `--help`, exit codes, JSON errors, argument
  checks before a session is read (the clinic included), `profiles`,
  `NO_COLOR`.
- `tests/site_e2e.rs`: the reads in-process against a loopback server, the
  session in an in-memory vault: the token headers, the member's id filled
  in, another member's path, the token refresh (renewed and stored once,
  refused, failed with the token still valid, no refresh token, a sign-in
  stored meanwhile or during the renewal, a pair that cannot be stored, a
  read's 403), and the refusals. `Env::warnings` keeps a test's warnings.
- `tests/profile_required.rs`: every command, with whether it needs a login
  (pk-med-records' `command_tests!`). A new command is added to its table.
- `tests/no_personal_data.rs`.

`make verify` = fmt-check, clippy, test, smoke.

`EMBRYOOPTIONS_BASE_URL` points every read at a test's server instead of the
member API. It is honored only for a plain `http` origin on a loopback
address, and only over a test's own store: an
`EMBRYOOPTIONS_KEYCHAIN_SERVICE` of `piekstra.embryooptions.<suffix>` and an
`XDG_CONFIG_HOME` away from `~/.config` (`session::is_test_store`), so no
token the owner stored can be sent to it; `auth login --browser` refuses
it. Under `EMBRYOOPTIONS_KEYCHAIN_SERVICE` (`session::hermetic`) the override
is required: with no `EMBRYOOPTIONS_BASE_URL`, every command that would send a
request is exit 2 before sending it (`client::base_from`), so a test run that
forgets the server never reaches the member API.
