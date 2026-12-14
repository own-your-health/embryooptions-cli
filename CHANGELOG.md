# Changelog

## 0.3.0

- **Breaking: a command that nobody watches no longer waits for ever for the
  keychain.** Without a terminal it ends after 60 seconds with exit 3
  (`key_not_read`). Do not run it again at once, since each run raises another
  dialog: answer the dialog, or run `embryooptions auth key` at the screen and
  choose Always Allow. `EMBRYOOPTIONS_KEYCHAIN_WAIT` sets another wait in
  seconds, `0` for none.
- **Breaking: a missing, unknown or malformed `--profile` has `error.reason`**
  `profile_required`, `profile_unknown` or `profile_invalid`. Exit 2, as before.
- `auth-reset/v1` is the family's document: `entries_removed`,
  `ended_at_provider: false` and a `remedy`. `sessions_removed`, the same count,
  is deprecated and goes at the next minor version.
- New: `auth key` reads the vault's key past every cache and says whether macOS
  asked (`auth-key/v1`). It takes no `--profile`.
- `records export --ndjson` without `--json` that fails before its stream begins
  prints its error document as stderr's last line, for medrec to read the
  reason.
- cli-common v0.57.0 and medical-common v0.6.21.

Upgrading and going back: README, "Upgrading to 0.3.0".

## 0.2.0

- **Breaking: every command that uses a sign-in names its profile with
  `--profile`.** `EMBRYOOPTIONS_PROFILE` is no longer read. Without the flag it is exit 2,
  listing the configured profiles, before the keychain is read or a request
  made.
- **Breaking: `profiles add` and `profiles remove` print `profile-change/v1`**
  (`action`, `name`), not `profile-add/v1` and `profile-remove/v1`. Adding a
  configured profile is exit 2 (was 0 with `added: false`), and removing one
  that is not is exit 2 (was 4).
- **Breaking: a keychain that is out of reach is exit 5 (was 1)**,
  `error.reason` `keychain_unreachable`: the process outlived its login session,
  or runs with another HOME. A vault key that was not given is exit 1 as before,
  now with `error.reason` `key_not_read`.
- `profiles rename <FROM> <TO>`: the profile stays signed in. `profiles
  leftovers` lists what is kept that no profile in the config has; `--remove
  <STORAGE_NAME>` deletes one after asking. A profile added from now on keeps
  what it has under a storage name of its own, so one removed and added again
  starts signed out.
- The member's id in exported records stays the same through a rename. `profiles
  remove` of a renamed profile prints how to get that id again.
- `auth login` reads the vault's key before the window opens or stdin is read,
  and stores nothing for a profile that was removed meanwhile.
- Fixed: when a profile was signed in as another member, or at another clinic,
  while a command ran, the command could spend that sign-in's refresh token or
  read on with it. It now stops with exit 3, `error.reason`
  `account_mismatch`, and sends nothing for the other account.
- `auth logout` leaves the browser profile in place when the session could not
  be deleted. `profiles remove` starts with the browser profile, and removes
  nothing while Chrome is open on it or the keychain is out of reach.
- `auth reset` says that it covers every `--config` and that Embryo Options is
  not told.
- Two embryooptions commands that change the config at once both land.
- cli-common v0.56.0 and medical-common v0.6.17. Building needs Rust 1.89.

Upgrading and going back: README, "Upgrading".

## 0.1.1

- A voided charge is not open and not owed, whatever `outstandingBalance`
  it gives, and only an exact `void`, `voided`, `cancelled` or `canceled`
  status voids one.
- A charge without `outstandingBalance` is owed 0 when the charges that
  give one account for the account's balance. Otherwise what is owed is not
  known: the listings warn and `records export` is exit 5, with a balance
  below 0 or not given too. It wrote such a charge as an open Invoice
  without a total.
- A payment whose status is `charged back`, however its words are joined,
  is `failed`; it was `unconfirmed`. A `PAY` row whose subtype says so is a
  refund.
- A row without an id that a later page repeats is read once, so it no
  longer stands in for a row the history lacks.
- `docs/api.md` states the forms of each field on its own, and the tests cover
  each form.

## 0.1.0

The first release. Licensed under AGPL-3.0-only.

- `embryooptions`: a member's storage bills from Embryo Options, read-only.
  It pays nothing and changes nothing.
- `profiles list|add|remove`; every command that reads the site takes
  `--profile`, with no default.
- `auth login --browser --clinic <SLUG>` signs in through a Chrome window
  on the clinic's web app, in the profile's own browser profile, and reads
  the app's access and refresh tokens; `--stdin` takes them copied from a
  signed-in browser. The clinic is kept with the session. `auth status`
  shows the clinic, the capture time and the token's expiry;
  `auth logout|reset`.
- An access token lasts about 10 minutes. One that has expired, or expires
  within 60 s, is renewed with the refresh token before a command's first
  read, and the new pair is stored. The renewal holds a lock
  (`~/.config/embryooptions/token-refresh.lock`), so two processes never
  present the same refresh token. A refused refresh, or an expired token
  with no refresh token, is exit 3. A read answered 403 renews once per
  command and is sent again.
- `patients list`, `accounts list` (the account, what is owed, the open
  bills, and the next bill for a member with embryos in storage),
  `bills list [--open]`, `bills show <ID>` and `payments list`
  (`payment-list/v2`: payments, refunds, discounts and credits). Every
  reader reads the account, the clinic and every page of the billing
  history first; a history whose pages hold fewer rows than its `total`, or
  an amount that is not a decimal of at most two places, is exit 5 before
  anything is printed or streamed.
- A payment is settled only on positive evidence. One dated after today,
  pending at the processor, turned down or of a status or type not known is
  `scheduled`, `pending`, `failed` or `unconfirmed` in `payments list`'s
  `state`; `settled` is true only for the `settled` state.
- The billing history's fields are each read in every form `docs/api.md`
  lists: an amount as a number or a string, a date as a .NET date-time or
  written out, a row's type as a word or a code. When no charge says what is
  owed on it, the account's balance decides.
- `records export --ndjson` (records-stream/v1): the account, a bill per
  charge and the settled payments as FHIR (`docs/fhir.md`). Payments that
  have not settled are counted by state in a `not_settled` skip, and rows
  that are no bill in skips of their own. A clinic billing in a currency
  other than USD, or whose currency was not read, is exit 5, and so are
  open bills that do not add up to the account's balance. The member API
  takes no date, so `--since` drops nothing.
- `documents list|download`: Embryo Options serves no statement or receipt
  files, so the list is empty and an id is exit 4.
- `api GET <PATH>` reads the member's own paths under
  `/api/Members/{memberId}/`, filling in `{memberId}` and `{ivfCenterId}`
  from the token; paths naming a payment, a card, a disposition, a consent,
  a change, a sign-in or the matching site are refused before a request.
- `config path|show`, `info`, `completions`, `self-update`.
- While `EMBRYOOPTIONS_KEYCHAIN_SERVICE` names a test's keychain service, a
  command that would send a request without a loopback
  `EMBRYOOPTIONS_BASE_URL` is exit 2 before sending it.
