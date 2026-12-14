# embryooptions

Unofficial; not affiliated with or endorsed by Embryo Options, LLC,
CooperSurgical, Inc. or any clinic.

`embryooptions` is a read-only command line for a member's own storage bills
on Embryo Options, the portal IVF clinics use to bill for keeping embryos,
eggs, sperm or testicular tissue frozen. It signs in as you, at your
clinic's Embryo Options web app, reads what that app shows you, and prints
it. The bill commands also write it as FHIR R4 for a personal
medical-records store (`records-stream/v1`, the `health-records/v1` profile
of [medical-common](https://github.com/own-your-health/medical-common), read by
`medrec import --from embryooptions`). It never pays, stores or changes a
payment method, chooses or changes a disposition, or signs a consent.

Status: the sign-in, `auth status`, `api` and the bill commands
(`accounts`, `bills`, `payments`, `records export`) work against the site.
They are tested against synthetic answers, and `docs/api.md` marks which
fields were seen on the site and which come from the web app's code alone.
Embryo Options serves no statement or receipt files, so
`documents list` is empty.

## Who it is for

Anyone whose clinic sends storage bills through Embryo Options: the billing
notice gives a web address on `<clinic>.embryooptions.com`, a user name and
a password. One clinic's patients sign in at that clinic's address; the
`<clinic>` part is what `--clinic` takes.

No developer registration is needed. Embryo Options publishes no API and no
developer program, so there is no app to register and no key to request:
`embryooptions` reads the same member API your clinic's web app reads once
you are signed in (`docs/api.md`).

## Install

```sh
cargo install --git https://github.com/own-your-health/embryooptions-cli --locked
# or download a release, embryooptions-<target>.tar.gz (macOS Apple Silicon or
# Intel, Linux x86_64), put `embryooptions` on your PATH; later: embryooptions self-update
```

It needs Google Chrome for the sign-in (`EMBRYOOPTIONS_CHROME` names another
Chromium-based browser), and the macOS keychain or, on Linux, a Secret
Service keyring such as GNOME Keyring for the stored session.

## Quick start

```sh
embryooptions profiles add me                                        # one profile per user name
embryooptions auth login --browser --clinic exampleclinic --profile me   # a Chrome window opens; sign in there
embryooptions auth status --profile me
embryooptions accounts list --profile me                              # what is owed, and the next bill
embryooptions bills list --open --profile me                          # the storage fees still owed on
embryooptions payments list --since 2025-01-01 --profile me
embryooptions records export --ndjson --profile me | medrec import --from embryooptions ...
```

`--clinic` takes the clinic's name from its address (`exampleclinic` for
`https://exampleclinic.embryooptions.com`) or the address itself. It is kept
with the profile's session, so a later sign-in of the same profile needs
only `--overwrite`; `auth logout` forgets it with the session.

Every command that reads the site or uses its sign-in takes `--profile
<NAME>`, before or after the command. Without it the command is exit 2 and
lists the configured profiles, before the keychain is read or a request made.
There is no default, no environment variable names one, and a lone profile is
never picked. `--json` on every command
prints one schema-tagged document. In an `api` path, `{memberId}` and
`{ivfCenterId}` are filled in from your sign-in; `api` reads only your own
member paths.

## What needs a person

`auth login --browser` opens Chrome on your clinic's Embryo Options web
app, in a browser profile kept for that `embryooptions` profile, and waits
up to 10 minutes. On the app's own page you sign in with your user name
and password. The page runs Google's invisible reCAPTCHA check, which is
one reason the sign-in happens in a real browser that you use.

The first time, with the credentials from the billing notice, the app takes
you to a registration step before your account, where you set your own
user name and password. In the app's code, the same step also leads to the
choice of what happens to the stored specimens and to a notice fee payment.
Those are yours to make in the window; `embryooptions` waits until the
account opens and does nothing on that step.

`embryooptions` never sees your password. Once the app holds your access
token, `embryooptions` reads it from the page, checks it with one read of
your account, stores it encrypted (`SECURITY.md`) and closes the window.

Without Chrome, `auth login --stdin --clinic <SLUG>` reads the tokens from
a signed-in browser instead. Copy them from the browser's developer console
on the clinic's page:
`copy(JSON.stringify({accessToken: localStorage.accessToken, refreshToken: localStorage.refreshToken}))`,
then paste them into `embryooptions auth login --stdin --clinic <SLUG> --profile <NAME>`.
An access token pasted alone works until it expires, about 10 minutes.

### How long a sign-in lasts

The sign-in gives two tokens. The access token, which every read sends,
lasts about 10 minutes; `auth status` shows when the stored one expires.
The refresh token renews it. When a command starts with an access token
that has expired or expires within 60 seconds, `embryooptions` asks Embryo
Options for a new pair with the refresh token, as the web app does, and
stores it in place of the old one.

How long a refresh token lasts is not published, and it can be refused
after days without use. Once Embryo Options refuses it, or with no
refresh token stored, a read exits 3 and prints the command that signs
in again:
`embryooptions auth login --browser --clinic <SLUG> --profile <NAME> --overwrite`.

## Commands

| Command | Output |
|---|---|
| `profiles list\|add\|rename\|remove\|leftovers` | `profile-list/v1`, `profile-change/v1`, `profile-leftovers/v1`, `profile-leftover-removed/v1` |
| `auth login --browser\|--stdin`, `auth status\|logout` | `auth-login/v1`, `auth-status/v1`, `auth-logout/v1` |
| `auth reset [--force]` | `auth-reset/v1`, the family's: `entries_removed`, and `sessions_removed`, the same count, deprecated: it goes at the next minor version; `ended_at_provider: false`, since Embryo Options is not told; `remedy`, the command that signs in again. No profile |
| `auth key [--no-dialog\|--wait <SECONDS>]` | `auth-key/v1`: reads the vault's key past every cache and says whether macOS asked. No profile. Run it once at the screen after an install or an update and choose Always Allow |
| `patients list` | `patient-list/v1`: the member the sign-in is, with the id `records export --patient` takes |
| `accounts list` | `account-list/v1`: the account, what is owed, the bills open and the next bill |
| `bills list [--open] [--since] [--until] [--limit]` | `bill-list/v1`: the fees billed, newest service first, with what is owed on each; `--since` and `--until` filter on the date of service |
| `bills show <ID>` | `bill/v1`: one fee with its period, freeze date, provider, lab and CPT codes |
| `payments list [--since] [--until] [--limit]` | `payment-list/v2`: payments, refunds, discounts and credits, with where each stands: settled, scheduled, pending, failed or unconfirmed; a payment counts as paid only when it is `settled` |
| `records export --ndjson [--since] [--patient] [--org]` | `records-stream/v1`: the account, its bills and settled payments as FHIR (`docs/fhir.md`) |
| `documents list\|download` | `document-list/v1`: empty; Embryo Options serves no bill or receipt files |
| `api GET <PATH>` | a member API answer under `/api/Members/{memberId}/`, as it came |
| `config path\|show`, `info`, `completions`, `self-update` | `config/v1`, `cli-info/v1`, … |

| Exit code | When |
| --- | --- |
| 0 | ok |
| 1 | other errors. From the keychain: the vault's key is lost (`embryooptions auth reset`), what is stored does not read (`embryooptions auth logout`), or the key was not given at a terminal: its dialog was denied there, or the keychain is locked; nothing is lost, so run the command again and allow it. While the dialog is open the command waits |
| 2 | usage |
| 3 | signed out or expired, or (`error.reason` `account_mismatch`) the profile was signed in as another member or at another clinic while the command ran: run it again. Also the vault's key not given with nobody to answer: a read without a terminal that waited 60 seconds for its dialog (`EMBRYOOPTIONS_KEYCHAIN_WAIT` sets another wait in seconds, `0` for none; do not run it again at once, since each run raises another dialog: answer it, or run `embryooptions auth key` at the screen), `profiles leftovers` with `--no-dialog` or `--wait`, and `auth key` whenever it did not get the key (a denied dialog, `--no-dialog` when one is needed, `--wait` ran out) |
| 4 | not found |
| 5 | Embryo Options or the network failed; the keychain is out of reach (`error.reason` is `keychain_unreachable`: the process outlived its login session, or runs with another HOME); or another embryooptions held the session lock for too long. After that last one `auth logout` has deleted the session: run it again to finish |
| 6 | a destructive command (`auth reset`, `profiles remove`, `profiles leftovers --remove`) without a terminal to ask on and without `--force` |

A key that was not given has `error.reason` `key_not_read`, whatever the exit
code: exit 1 at a terminal, exit 3 without one past its wait, and exit 3 from
`auth key` always (cli-common's `auth key` contract, DESIGN.md §1.4). A script
that must tell "allow the keychain's dialog" from "sign in again" reads
`error.reason`.

`records export --ndjson` that fails before its stream begins prints the error
line, then its `--json` error document as the last line of stderr, so medrec
reads why; stdout stays empty. `--ndjson` with `--json` is refused (exit 2),
with its document on stdout as `--json` asks, since no stream begins.

## Profiles

A storage name is a profile's own and never changes: the name the profile was
added with, or for one added since `profiles rename` came, that name and 16
random hex digits (`storage_name` in the config). So a profile removed and
added again, or a config made anew, starts signed out.

`profiles leftovers` lists what is kept that no profile in this config has, and
`--remove <STORAGE_NAME>` deletes one after asking. Another `--config` of yours
may still use a listed one.

`medrec refresh` finds a source's login by the profile's name. After a rename,
bind the source again: `medrec --profile <FOLDER> refresh add --source <ID>
--provider-profile <NEW NAME>`.

The id `patients list` gives the member comes from the clinic, the member and
the name the profile was added with, and a records store such as medrec files
the records under it. A rename leaves it as it is. For a profile that was
renamed, only its config entry tells that first name: once the profile is
removed, or the config is lost, adding it under its present name gives the
member another id, and the records another patient. To get the first id
again, add the profile under the first name, sign in, and rename it. When
another profile has the first name by then, give that one another name before,
and its own back after. `profiles remove` says which it is when the two names
differ.

`auth logout` removes the session, then the browser profile. `profiles remove`
starts with the browser profile and, while Chrome is open on it, removes
nothing. `auth reset` removes the sessions of every `--config`: they share one
vault. Embryo Options is not told of a removal.

### Upgrading to 0.3.0

Nothing to do for sign-ins. Scripts change where they relied on one of these:

- `auth-reset/v1` counts what went as `entries_removed`, with
  `ended_at_provider: false` and a `remedy`. `sessions_removed`, the same count,
  is still there and deprecated: it goes at the next minor version.
- A command that nobody watches no longer waits for ever for the keychain:
  without a terminal it ends after 60 seconds with exit 3 (`key_not_read`).
  `EMBRYOOPTIONS_KEYCHAIN_WAIT` sets another wait in seconds, `0` for none. At
  a terminal nothing changes.
- A missing, unknown or malformed `--profile` has a reason in the JSON error:
  `profile_required`, `profile_unknown`, `profile_invalid`. Exit 2, as before.
- `records export --ndjson` without `--json` that fails before its stream begins
  ends stderr with its error document.
- New: `auth key`.

Going back to 0.2.0 needs nothing: the config and the vault are as 0.2.0 left
them.

### Upgrading to 0.2.0

Nothing to do for sign-ins: the profiles you have keep their names,
sessions, browser profiles and settings. Scripts change where they relied on one of these:

- `EMBRYOOPTIONS_PROFILE` is not read. Pass `--profile`.
- `profiles add` and `profiles remove` print `profile-change/v1`.
- `profiles add` of a configured profile is exit 2 (it was 0), and `profiles
  remove` of one that is not is exit 2 (it was 4). A setup step that may run
  twice checks `profiles list --json` first.
- A keychain that is out of reach (the process outlived its login session, or
  runs with another HOME) is exit 5 (it was 1), with `error.reason`
  `keychain_unreachable`. A vault key that was not given is exit 1 as before,
  now with `error.reason` `key_not_read`.

Going back to v0.1.1 works until a profile is added or renamed. After that
v0.1.1 refuses the config (exit 1, "was written by a newer version") and
changes nothing. Before going back, remove each profile added since and rename
each renamed one back, with this release. A profile removed for this is added
and signed in again there.

## Embryo Options's terms and automated access

The Terms of Use the web app links (effective April 1, 2015) do not forbid
robots or scripts by name. They do say three things that bear on a tool
like this:

- "we will treat anyone who uses their username and password as that user"
  (§3). `embryooptions` acts only as you, with a sign-in you make.
- A registered user "may not modify, copy, distribute or otherwise use the
  Embryo Options Content or Services available on the Website" (§4.2).
- The Code of Conduct (§7) says you will not "test or reverse engineer the
  Website in order to find limitations, vulnerabilities or to evade
  filtering capabilities", will not "obtain access to any materials or
  information through 'hacking', 'data harvesting' or through other means
  we have not intentionally made available to you", and will not
  "overburden or impair" the site.

`embryooptions` reads only your own records, which the app shows you, one
request at a time and spaced apart. It never writes anything, never gets
around the reCAPTCHA check, and leaves the sign-in to you, in Chrome. How it
was built is in `docs/api.md`: from the code the web app sends every
visitor's browser. Whether that suits you under these terms is your call;
Embryo Options could change or close the API at any time.

## Privacy

Bills stay on your machine: `embryooptions` prints them or pipes them to
your own records store, and contacts no server but your clinic's web app
(for the sign-in), the member API and GitHub (for `self-update`). The
repository holds no personal data; its test data is synthetic.

## License

Copyright (C) 2026 piekstra. Licensed under the GNU Affero General Public
License, version 3 only (AGPL-3.0-only); see LICENSE.
