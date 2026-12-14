# Security

Report a vulnerability privately through GitHub's "Report a vulnerability"
(Security tab), not in an issue.

## What embryooptions touches

- Contacts no server except GitHub, for `self-update`, and Embryo Options:
  - for `auth login --browser`, a Chrome window on the clinic's web app,
    `https://<clinic>.embryooptions.com/`, where the member signs in;
  - the member API, `https://member-api.prod.embryooptions.com`: one read
    that checks a token before it is stored, and, for a command run with
    `--profile`, the member's own reads.
- Every API request is a `GET` of a path under
  `/api/Members/{memberId}/`, the signed-in member's own, one at a time and
  spaced apart, with a 30-second limit and no redirect followed. Every URL
  is built from that fixed origin. `EMBRYOOPTIONS_BASE_URL` replaces it for
  tests only: it is refused unless it is a plain `http` origin on
  127.0.0.1, localhost or `[::1]`, `EMBRYOOPTIONS_KEYCHAIN_SERVICE` names a
  test service (`piekstra.embryooptions.<suffix>`) and `XDG_CONFIG_HOME` is
  set away from `~/.config`, so a token the owner stored is never sent
  anywhere but Embryo Options. While `EMBRYOOPTIONS_KEYCHAIN_SERVICE` is set, `EMBRYOOPTIONS_BASE_URL` is
  required: without a loopback base, every command that would send a request
  exits 2 before sending anything.
- `embryooptions api` is held to the same, and refuses before anything is
  sent a path outside the member's own, another member's id, and any path
  that names a payment, a card or payment method, a charge, a disposition,
  a consent, a change, a sign-in or sign-out, or the matching site. The API
  takes some actions as `GET`s, so the method alone proves nothing
  (`docs/api.md`).
- Stores one credential per profile, its Embryo Options session: the
  clinic, the access token, the refresh token, the browser's user agent and
  the capture time, as the vault entry `<storage name>/session`. The vault
  (`pk_cli_auth::vault`) is encrypted owner-only files under
  `~/.config/embryooptions/vault/`, with one key in the keychain (service
  `piekstra.embryooptions`, account `vault-key`). A token never goes on a
  command line or into a log, and errors never print it or the member's id.
- Sends the access token only to the member API, as the web app does: in
  the `X-XSRF-TOKEN` header as `Bearer <token>`, with the clinic's id as
  `IvfCenterId`. It sends no `Authorization` header and no cookies, as the
  app sends none.
- Reads the token's claims (member id, clinic id, expiry) locally from its
  payload.
- Sends the refresh token only to the member API's
  `GET /api/Auth/RefreshToken`, in the same header, when the access token
  (about 10 minutes long) has expired or expires within 60 s, or once per
  command when the API answers a read 403. The new pair
  replaces the old one in the vault. How long a refresh token lasts is not
  published, and it can be refused after days without use.
- Each refresh answers a new refresh token, so the renewal holds an
  exclusive lock on the empty file `~/.config/embryooptions/token-refresh.lock`
  from the read of the stored session to the write of the new pair, and
  sends nothing if another process renewed or signed in meanwhile
  (cli-common's `RefreshLock`). When the sign-in stored meanwhile is another
  member's or another clinic's, the command stops (exit 3) with nothing sent
  for it. A sign-in's write and a logout's delete hold
  it too. The lock only excludes copies that take it: the protection starts
  once every embryooptions sharing the vault is a release that has it.
- Keeps one Chrome profile per embryooptions profile for `auth login --browser`:
  `~/Library/Application Support/piekstra.embryooptions/browser-profile-<storage name>`
  (under `$XDG_DATA_HOME` on Linux), owner-only (`0700`; a launch is refused
  otherwise). `--fresh-profile` signs in without it.
- `auth logout --profile <NAME>` removes the profile's session, then its
  Chrome profile. With Chrome open on it the session is gone, the Chrome
  profile stays, and the command is an error. `profiles remove <NAME>` starts
  with the Chrome profile and, with Chrome open on it, removes nothing. Neither
  needs the vault's key. With the keychain out of reach both stop with nothing
  removed. Embryo Options is not told: the access token ends after about 10
  minutes, and the refresh token when it has not been used for days.
- `profiles leftovers` lists what is kept under a storage name that no profile
  in the config has, and `--remove` deletes it after asking. `auth reset`
  removes every session and the vault key, for every `--config`, since all of
  them share the vault.
- A keychain dialog that is denied stops `auth login` before
  the window opens or stdin is read, with nothing changed.
  While it is open, the command waits at a terminal; without one, it ends after
  60 seconds with exit 3 (`key_not_read`), and `EMBRYOOPTIONS_KEYCHAIN_WAIT`
  sets another wait.
- The config file holds the profile names and their storage names. The first
  storage name written to it leaves a copy of the file as it was beside it,
  `config.json.before-storage-names` (owner-only), for going back to a release
  before.

## What embryooptions never does

- Writes to Embryo Options: no payment, payment method, autopay, charge,
  disposition, consent, appointment, profile or credential change, and no
  sign-out request.
- Signs in by itself, or works around the reCAPTCHA check: the member's
  user name and password are typed (or filled) on the clinic's own page in
  Chrome, never passed to embryooptions.
- Sends bills anywhere: the output goes to stdout or a file you name.
