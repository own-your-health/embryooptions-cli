//! `auth login`, `auth status`, `auth logout` and `auth reset`, and what
//! `profiles remove` removes: an Embryo Options session per profile
//! (DESIGN.md §1.7, §2.2, §2.5), kept through [`SessionStore`], which alone
//! knows where.
//!
//! A login belongs to one clinic: `auth login --clinic <SLUG>` names it, and
//! it is kept with the session, so a later sign-in of the profile
//! (`--overwrite`) finds it there. A `--browser` sign-in runs Chrome in the
//! profile's own kept browser profile (`Launch::profile_name`), so one
//! account's window never opens signed in as another; `auth logout
//! --profile <NAME>` removes the session, then that browser profile. While
//! `EMBRYOOPTIONS_KEYCHAIN_SERVICE` points the store elsewhere
//! ([`session::hermetic`]), nothing touches the real browser profiles:
//! `auth status` does not report them, `auth logout` leaves them in place,
//! and `auth login --browser` signs in through a fresh one.

use pk_cli_auth::{AuthLogin, AuthMethod, AuthStatus};
use pk_cli_browser::{BrowserError, Confirm, Launch};
use pk_cli_core::{output, CliError};
use pk_cli_secrets::Secret;
use serde_json::{json, Value};

use crate::cli::{LoginCmd, BIN};
use crate::session::{self, Session, SessionStore, KEYCHAIN_SERVICE_ENV};
use crate::site::{self, Clinic};
use crate::token::{self, Tokens};
use pk_cli_auth::profile::{browser_signin, remove_with_browser, store_signin};
use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_auth::vault::{Held, KEY_UNUSABLE};
use pk_cli_config::profile::command::DropEntry;
use pk_cli_config::profile::leftovers::{Leftover, Leftovers, LeftoversArgs};
use pk_cli_config::profile::{ProfileName, Profiles, StorageName, StoredProfile};

// ----------------------------------------------------------------- login

/// `load` reads the profiles as they are now: a sign-in whose profile was
/// removed meanwhile stores nothing.
pub fn login(
    cmd: &LoginCmd,
    signed_in: &StoredProfile,
    json: bool,
    quiet: bool,
    load: impl Fn() -> Result<Profiles, CliError>,
) -> Result<(), CliError> {
    let LoginCmd {
        login,
        browser,
        clinic,
        user_agent,
    } = cmd;
    let manual = login.source.stdin || login.source.from_env.is_some();
    // Flags first: a refused combination reaches neither the keychain nor
    // the site.
    if browser.browser && manual {
        return Err(CliError::Usage(
            "--browser takes the session from the browser; drop --stdin and --from-env".into(),
        ));
    }
    if login.source.stdin && login.source.from_env.is_some() {
        return Err(CliError::Usage("pass one of --stdin and --from-env".into()));
    }
    if user_agent.is_some() && !manual {
        return Err(CliError::Usage(
            "--user-agent goes with --stdin or --from-env; --browser reads the browser's own".into(),
        ));
    }
    if !browser.browser && !manual {
        return Err(CliError::Usage(
            "pass --browser to sign in through a Chrome window on the clinic's web app, or --stdin with the \
             access token copied from a signed-in browser"
                .into(),
        ));
    }
    let given = clinic.as_deref().map(Clinic::parse).transpose()?;
    let base = crate::client::base()?;
    if browser.browser && base != crate::client::BASE {
        return Err(CliError::Usage(format!(
            "--browser signs in to the real site; unset {} for it",
            crate::client::BASE_URL_ENV
        )));
    }
    login_in(&SessionStore::open()?, cmd, given, &base, signed_in, json, quiet, load)
}

/// [`login`] with its flags checked, into `store`: at the clinic `given`, else
/// at the stored session's.
#[allow(clippy::too_many_arguments)]
pub(crate) fn login_in(
    store: &SessionStore,
    cmd: &LoginCmd,
    given: Option<Clinic>,
    base: &str,
    signed_in: &StoredProfile,
    json: bool,
    quiet: bool,
    load: impl Fn() -> Result<Profiles, CliError>,
) -> Result<(), CliError> {
    let profile = signed_in.name();
    let LoginCmd {
        login,
        browser,
        user_agent,
        ..
    } = cmd;
    let verify = !login.no_verify;
    let no_clinic = || {
        CliError::Usage(format!(
            "pass --clinic <SLUG>: the clinic's name in its web app's address, `<SLUG>.{}`. It is kept with \
             the session, so profile `{profile}` needs it only on its first sign-in",
            site::DOMAIN
        ))
    };
    if given.is_none() && !store.contains(signed_in)? {
        return Err(no_clinic());
    }
    // Before Chrome opens or stdin is read, so no sign-in is spent on a
    // session that would not be stored. The key is read whoever's entry is
    // there: without it nothing can be stored.
    store.before_signin()?;
    let stored = store.held(signed_in)?;
    let present = !matches!(stored, Held::Nothing);
    if present && !login.overwrite {
        return Err(CliError::Usage(format!(
            "an Embryo Options session is already stored for profile `{profile}`; pass --overwrite to replace it \
             (`{BIN} auth logout --profile {profile}` removes it)"
        )));
    }
    let clinic = match (given, stored) {
        (Some(clinic), _) => clinic,
        (None, Held::Is(session)) => session.clinic,
        (None, _) => return Err(no_clinic()),
    };
    match login.source.stdin || login.source.from_env.is_some() {
        false => browser_signin(
            &store.lock,
            load,
            signed_in,
            || browser_session(signed_in, &clinic, browser.fresh_profile, verify, quiet),
            |_, session| store.put(signed_in, &session),
            forget_browser,
        )?,
        true => {
            let session = manual_session(
                &login.source.read(None)?,
                clinic.clone(),
                user_agent.as_deref(),
                verify,
                profile,
                |tokens, agent| site::confirm_tokens_at(base, tokens, agent),
            )?;
            store_signin(&store.lock, load, signed_in, |_| store.put(signed_in, &session))?
        }
    }
    if verify {
        if !quiet {
            eprintln!("Embryo Options session at {clinic} stored for profile `{profile}`");
        }
    } else {
        // Even under -q: the session is stored with nothing to show it works.
        eprintln!(
            "warning: the session was stored unverified (--no-verify): no Embryo Options read checked it. \
             `{BIN} auth login --browser --clinic {clinic} --profile {profile} --overwrite` replaces it"
        );
    }
    if json {
        output::json(&AuthLogin::stored(verify).to_json());
    }
    Ok(())
}

/// The session from a Chrome window: the owner signs in on the clinic's web
/// app, and the capture hands over the tokens once the app holds them and,
/// with `verify`, [`site::confirm_candidate`] accepts them.
fn browser_session(
    signed_in: &StoredProfile,
    clinic: &Clinic,
    fresh: bool,
    verify: bool,
    quiet: bool,
) -> Result<Session, CliError> {
    let profile = signed_in.name();
    let scratch = fresh || session::hermetic();
    if scratch && !fresh && !quiet {
        eprintln!(
            "{KEYCHAIN_SERVICE_ENV} is set, so this sign-in uses a fresh browser profile and leaves the kept one alone"
        );
    }
    let launch = Launch::new(BIN)
        .url(clinic.start_url())
        .profile_name(signed_in.storage())
        .fresh_profile(scratch)
        .login_hint(format!(
            "{BIN} auth login --browser --clinic {clinic} --profile {profile}"
        ))
        .quiet(quiet);
    let captured = pk_cli_browser::capture(launch, &site::capture(clinic, verify)?, pk_cli_browser::DEFAULT_TIMEOUT)
        .map_err(|e| match e {
            e @ BrowserError::ChromeNotFound(_) => CliError::from(e).with_remedy(format!(
                "without Chrome, copy the access token from a signed-in browser and pipe it to `{BIN} auth login \
                 --stdin --clinic {clinic} --profile {profile}` (README.md)"
            )),
            e => e.into(),
        })?;
    let agent = captured.user_agent().map(str::to_string);
    let value = captured
        .into_value()
        .ok_or_else(|| CliError::Other("the sign-in handed over no access token".into()))?;
    let tokens = token::tokens_from(&value).map_err(|e| {
        CliError::Other(format!(
            "the clinic's web app holds an access token embryooptions cannot read ({}); the site may have changed",
            e.message()
        ))
    })?;
    Ok(Session::new(clinic.clone(), tokens, agent))
}

/// A `--stdin` (or `--from-env`) import, checked with `confirm` unless
/// `verify` is off. Unlike a browser capture, any answer short of `Ready`
/// stores nothing, because the value can be piped again.
fn manual_session(
    raw: &Secret,
    clinic: Clinic,
    user_agent: Option<&str>,
    verify: bool,
    profile: &ProfileName,
    confirm: impl FnOnce(&Tokens, Option<&str>) -> Confirm,
) -> Result<Session, CliError> {
    let tokens = token::tokens_from(raw)?;
    if verify {
        match confirm(&tokens, user_agent) {
            Confirm::Ready => {}
            Confirm::NotYet(reason) => {
                return Err(CliError::Auth(format!(
                    "Embryo Options did not accept the token ({reason}); nothing was stored"
                ))
                .with_remedy(format!(
                    "sign in with `{BIN} auth login --browser --clinic {clinic} --profile {profile}`; --no-verify \
                     stores the token unchecked"
                )))
            }
            Confirm::Undecided { reason, .. } => {
                return Err(CliError::Upstream(format!(
                    "Embryo Options's answer did not show whether the token works ({reason}); nothing was stored"
                ))
                .with_remedy("pipe it again in a few minutes"))
            }
            Confirm::Fail(e) => return Err(e),
            _ => {
                return Err(CliError::Other(
                    "the token check answered in a way this embryooptions does not know; nothing was stored".into(),
                ))
            }
        }
    }
    Ok(Session::new(clinic, tokens, user_agent.map(str::to_string)))
}

// ---------------------------------------------------------------- status

/// Whether the profile has an entry, and the session in it. A key that was not
/// given or is lost is an error: neither says the profile is signed out. A
/// damaged entry is there, with no session to read and a warning.
fn held_by(store: &SessionStore, profile: &StoredProfile) -> Result<(bool, Option<Session>), CliError> {
    Ok(match store.held(profile)? {
        Held::Nothing => (false, None),
        Held::Is(session) => (true, Some(session)),
        Held::Lost(e) if e.reason() == Some(KEY_UNUSABLE) => return Err(e),
        Held::Lost(e) => {
            eprintln!("warning: {}", e.message());
            (true, None)
        }
    })
}

/// `auth status`: local facts only, no request. `authenticated` is a stored
/// session whose token has not expired by its own `exp`.
pub fn status(stored_profile: &StoredProfile, json: bool, quiet: bool) -> Result<(), CliError> {
    let (stored, session) = held_by(&SessionStore::open()?, stored_profile)?;
    let claims = session.as_ref().and_then(|s| s.claims().ok());
    let usable = claims
        .as_ref()
        .is_some_and(|c| !c.intermediate && c.member_id.is_some() && !c.expired_at(crate::portal::now_unix()));
    let mut status = AuthStatus::new(true, usable, AuthMethod::BrowserSession);
    status.account = Some(stored_profile.name().to_string());
    status.credential_in_keychain = Some(stored);
    status.expires_at = claims
        .as_ref()
        .and_then(|c| c.expires_at)
        .map(pk_cli_core::dates::fmt_rfc3339);
    let (kept, line) = browser_profile_status(session::hermetic(), || {
        pk_cli_browser::named_profile_exists(BIN, stored_profile.storage())
    });
    status.browser_profile = kept;
    if let (Some(line), false) = (line, quiet) {
        eprintln!("{line}");
    }
    let clinic = session.as_ref().map(|s| s.clinic.slug().to_string());
    let captured_at = session.as_ref().map(|s| s.captured_at.clone());
    if json {
        let mut v = status.to_json();
        if let Some(clinic) = &clinic {
            v["clinic"] = json!(clinic);
        }
        if let Some(at) = &captured_at {
            v["captured_at"] = json!(at);
        }
        output::json(&v);
    } else {
        status.render();
        if let Some(clinic) = &clinic {
            println!("Clinic:        {clinic}");
        }
        if let Some(at) = &captured_at {
            println!("Captured:      {at}");
        }
    }
    Ok(())
}

/// `auth status`'s browser field: whether a `--browser` sign-in keeps a
/// profile here, not whether it is signed in, and any line for stderr. A
/// profile that needs repair is a warning and leaves the field out, and so
/// does [`KEYCHAIN_SERVICE_ENV`], under which nothing reads the real profile.
/// The check is passed in: the binary binds it to `named_profile_exists`, the
/// tests to `named_profile_exists_in` under a temp dir.
fn browser_profile_status(
    overridden: bool,
    exists: impl FnOnce() -> Result<bool, BrowserError>,
) -> (Option<bool>, Option<String>) {
    if overridden {
        return (
            None,
            Some(format!(
                "{KEYCHAIN_SERVICE_ENV} is set, so the kept browser profile is not reported"
            )),
        );
    }
    match exists() {
        Ok(kept) => (Some(kept), None),
        Err(e) => (None, Some(format!("warning: {e}"))),
    }
}

// ---------------------------------------------------------------- logout

pub fn logout(profile: &StoredProfile, json: bool, quiet: bool) -> Result<(), CliError> {
    let done = forget_login(profile)?;
    if json {
        output::json(&done.to_json());
    } else if !quiet {
        eprintln!("{}", done.line());
    }
    Ok(())
}

/// What a login keeps, removed: the profile's session, then the browser
/// profile its `--browser` sign-in keeps (`forget_named_profile`), which
/// [`session::hermetic`] leaves alone.
pub fn forget_login(profile: &StoredProfile) -> Result<LoggedOut, CliError> {
    let store = SessionStore::open()?;
    let forget = (!session::hermetic()).then_some(|| pk_cli_browser::forget_named_profile(BIN, profile.storage()));
    run_logout(&store.lock, || store.delete(profile), forget, profile.name())
}

/// `profiles remove`: refused while Chrome is open on the profile or the
/// keychain is out of reach, with everything in place; `drop_entry` takes the
/// profile out of the config under the lock.
pub fn remove_login(gone: &StoredProfile, drop_entry: DropEntry<'_>) -> Result<(), CliError> {
    remove_from(&SessionStore::open()?, gone, forget_browser, drop_entry)
}

/// What `profiles remove` says of a renamed profile: the member's id in a
/// records store is made with the name the profile was added with, which only
/// its config entry tells. `now` is the profiles that are left, when the config
/// reads. Ready commands only while none of them has that first name: the last
/// one would rename that other login.
pub fn removed_note(gone: &StoredProfile, now: Option<&Profiles>) -> Option<String> {
    let (first, present) = (session::added_as(gone), gone.name());
    if first == present.as_str() {
        return None;
    }
    let why =
        format!("`{present}` was added as `{first}`, and the member's id in exported records is made with that name");
    let free = now.is_some_and(|now| now.names().all(|n| n.as_str() != first));
    let has = now.map_or("may have", |_| "has");
    Some(match free {
        true => format!(
            "{why}: to get the same id again, `{BIN} profiles add {first}`, sign in, then `{BIN} profiles rename \
             {first} {present}`"
        ),
        false => format!(
            "{why}. Another profile {has} the name `{first}` now: to get the same id again, give that profile another \
             name first. Then add a new one as `{first}`, sign in, and rename it. The other can have its name back \
             after that"
        ),
    })
}

/// [`remove_login`] over `store`. It reads no keychain item.
pub(crate) fn remove_from(
    store: &SessionStore,
    gone: &StoredProfile,
    forget_browser: impl Fn(&StorageName) -> Result<bool, BrowserError>,
    drop_entry: DropEntry<'_>,
) -> Result<(), CliError> {
    let check = || store.reachable();
    remove_with_browser(
        &store.lock,
        gone,
        check,
        forget_browser,
        || store.delete(gone),
        drop_entry,
    )
    .map(drop)
}

/// What `profiles leftovers` looks at: the vault, and the browser profiles
/// unless [`session::hermetic`].
pub fn leftovers(args: &LeftoversArgs, found: &mut Leftovers) -> Result<(), CliError> {
    SessionStore::open()?.leftovers(args, found)?;
    if !session::hermetic() {
        for storage in pk_cli_browser::named_profiles(BIN)? {
            found.browser_profile(storage);
        }
    }
    Ok(())
}

/// The steps that can refuse come first, with everything then left in place:
/// the keychain, then the browser profile (a Chrome still open on it).
pub fn remove_leftover(left: &Leftover) -> Result<(), CliError> {
    remove_leftover_from(&SessionStore::open()?, left, forget_browser)
}

/// [`remove_leftover`] over `store`.
fn remove_leftover_from(
    store: &SessionStore,
    left: &Leftover,
    forget_browser: impl Fn(&StorageName) -> Result<bool, BrowserError>,
) -> Result<(), CliError> {
    if left.entries > 0 {
        store.read_key()?;
    }
    forget_browser(&left.storage_name)?;
    store.remove_leftover(left)
}

/// The kept browser profile, which [`session::hermetic`] leaves alone.
fn forget_browser(storage: &StorageName) -> Result<bool, BrowserError> {
    if session::hermetic() {
        return Ok(false);
    }
    pk_cli_browser::forget_named_profile(BIN, storage)
}

/// What `auth logout` removed (`auth-logout/v1`).
#[derive(Debug, PartialEq, Eq)]
pub struct LoggedOut {
    pub session_removed: bool,
    /// `None` when the profile was left alone ([`KEYCHAIN_SERVICE_ENV`]).
    pub browser_profile_removed: Option<bool>,
}

impl LoggedOut {
    fn to_json(&self) -> Value {
        let mut v = json!({ "schema": "auth-logout/v1", "session_removed": self.session_removed });
        if let Some(removed) = self.browser_profile_removed {
            v["browser_profile_removed"] = removed.into();
        }
        v
    }

    fn line(&self) -> String {
        format!(
            "logged out: {}; {}",
            session_said(self.session_removed),
            profile_said(self.browser_profile_removed)
        )
    }
}

fn session_said(removed: bool) -> &'static str {
    if removed {
        "the session was removed from the vault"
    } else {
        "no session was stored"
    }
}

fn profile_said(removed: Option<bool>) -> String {
    match removed {
        Some(true) => "the browser profile was removed".into(),
        Some(false) => "no browser profile was kept".into(),
        None => format!("{KEYCHAIN_SERVICE_ENV} is set, so the kept browser profile was left alone"),
    }
}

/// `auth logout`'s two removals: the session first, under `lock`, then the
/// browser profile (`None` leaves it alone). A session that could not be
/// deleted stops it, with the browser profile left too. One that was deleted
/// while another process kept the lock does not: the browser profile goes as
/// well, and the error is then the lock's, since a command that is finishing
/// can store the session again. The removals are passed in, so a test never
/// removes the owner's session or profile.
fn run_logout(
    lock: &RefreshLock,
    delete_session: impl Fn() -> Result<bool, CliError>,
    forget_profile: Option<impl FnOnce() -> Result<bool, BrowserError>>,
    who: &ProfileName,
) -> Result<LoggedOut, CliError> {
    let again = format!("run `{BIN} auth logout --profile {who}` again");
    let gone = lock
        .forget_settling(delete_session, || Ok(()))
        .map_err(|e| match e.remedy() {
            None => e
                .with_note("the browser profile was left in place")
                .with_remedy(again.clone()),
            // That remedy is for the cause: what is left to do goes before it.
            Some(_) => e.with_note(format_args!("the browser profile was left in place; {again}")),
        })?;
    let session_removed = gone.found || gone.again.unwrap_or(false);
    let browser = forget_profile.map(|forget| forget()).transpose();
    match (gone.unsettled, browser) {
        (None, Ok(browser_profile_removed)) => Ok(LoggedOut {
            session_removed,
            browser_profile_removed,
        }),
        (None, Err(e)) => Err(CliError::from(e).with_remedy(format!(
            "{}; the browser profile is all that is left: {again}",
            session_said(session_removed)
        ))),
        (Some(e), Ok(browser)) => Err(e.with_remedy(format!("{}; {again}", profile_said(browser)))),
        (Some(e), Err(browser)) => Err(e
            .with_note(format_args!(
                "the browser profile is still on this machine and may hold its session: {browser}"
            ))
            .with_remedy(again)),
    }
}

// ----------------------------------------------------------------- reset

/// What `auth reset` asks. One vault serves every `--config`, so it names
/// how many sessions no profile of this one has, when the vault can be
/// listed without a keychain dialog; its key is often why one resets it.
fn reset_question(store: &SessionStore, load: impl FnOnce() -> Result<Profiles, CliError>) -> String {
    let quietly = LeftoversArgs {
        no_dialog: true,
        ..Default::default()
    };
    let others = load().and_then(|profiles| {
        let mut found = Leftovers::new(BIN, &profiles)?;
        store.leftovers(&quietly, &mut found)?;
        Ok(found.list().leftovers.iter().map(|l| l.entries).sum::<usize>())
    });
    let others = match others {
        Ok(0) | Err(_) => String::new(),
        Ok(1) => ", 1 of them of no profile in this config".into(),
        Ok(n) => format!(", {n} of them of no profile in this config"),
    };
    format!(
        "Remove every Embryo Options session in {BIN}'s vault{others}, and the vault's key? Embryo Options is not told. \
         Every --config shares the vault. Each profile signs in again after"
    )
}

/// `auth reset`: every session in the vault and its key, whichever `--config`
/// they are of, removed under the refresh lock and the vault's key lock
/// ([`SessionStore::clear`]). For a key that is lost or damaged, when no
/// session reads; the profiles and the kept browser profiles stay.
/// Destructive, so it asks on a terminal and needs `--force` otherwise
/// (exit 6), decided before the vault is opened.
pub fn reset(
    force: bool,
    interactive: bool,
    json: bool,
    quiet: bool,
    load: impl FnOnce() -> Result<Profiles, CliError>,
) -> Result<(), CliError> {
    let what = "remove every --config's Embryo Options sessions and the vault's key";
    pk_cli_core::confirm::require_confirmable(force, interactive, what)?;
    let store = SessionStore::open()?;
    if !force {
        pk_cli_core::confirm::confirm(force, &reset_question(&store, load))?;
    }
    let v = reset_done(&store)?;
    if json {
        output::json(&v);
    } else if !quiet {
        eprintln!("{}", reset_text(&v));
    }
    Ok(())
}

/// The reset itself, once asked, and its `auth-reset/v1` document: the
/// family's (cli-common DESIGN §2.5), `entries_removed` and
/// `ended_at_provider`. `sessions_removed` is v0.2's name for the count,
/// deprecated, and goes at the next minor.
pub fn reset_done(store: &SessionStore) -> Result<Value, CliError> {
    let removed = store.clear()?;
    Ok(json!({
        "schema": "auth-reset/v1",
        "entries_removed": removed,
        "sessions_removed": removed,
        "ended_at_provider": false,
        "remedy": format!("sign in again: `{BIN} auth login --browser --clinic <SLUG> --profile <NAME>`"),
    }))
}

/// What `auth reset` says on stderr without `--json`.
pub fn reset_text(v: &Value) -> String {
    format!(
        "reset: {} stored session(s) and the vault's key removed, and Embryo Options was not told; {}",
        v["entries_removed"],
        v["remedy"].as_str().unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk_cli_auth::vault::{MemoryKeys, Refusal, Vault};
    use std::cell::Cell;
    use std::sync::Arc;
    use std::time::Duration;

    /// A folder of the test's own, not made yet.
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("{BIN}-auth-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn in_vault(vault: Vault) -> SessionStore {
        let lock = RefreshLock::at(vault.dir().with_extension("refresh-lock"));
        SessionStore::with_vault(vault, lock)
    }

    fn dummy_session() -> Session {
        let tokens = Tokens {
            access: Secret::new("dummy_access"),
            refresh: None,
        };
        Session::new(clinic(), tokens, None)
    }

    fn adult1() -> ProfileName {
        ProfileName::parse("adult1").unwrap()
    }

    fn clinic() -> Clinic {
        Clinic::parse("exampleclinic").unwrap()
    }

    fn access() -> String {
        crate::token::test_token(&json!({ "user": json!({ "UserId": 4242, "IVFCenterId": 7 }).to_string() }))
    }

    /// A `--stdin` import stores only what the read accepted, unless
    /// --no-verify skips the read; what does not read as a token is exit 2
    /// before any read.
    #[test]
    fn a_manual_import_stores_only_an_accepted_session() {
        let raw = Secret::new(format!(
            "{{\"accessToken\":\"{}\",\"refreshToken\":\"dummy-refresh\"}}",
            access()
        ));
        let agent = Some("Mozilla/5.0 (test)");
        let ok = manual_session(&raw, clinic(), agent, true, &adult1(), |t, a| {
            assert_eq!(t.access.expose(), access());
            assert_eq!(a, Some("Mozilla/5.0 (test)"));
            Confirm::Ready
        })
        .unwrap();
        assert_eq!(ok.access_token.expose(), access());
        assert_eq!(ok.refresh_token.as_ref().map(|r| r.expose()), Some("dummy-refresh"));
        assert_eq!(ok.clinic, clinic());
        assert_eq!(ok.user_agent.as_deref(), Some("Mozilla/5.0 (test)"));

        let not_signed_in = "GET /x answered HTTP 401: not signed in";
        let refused = manual_session(&raw, clinic(), agent, true, &adult1(), |_, _| {
            Confirm::NotYet(not_signed_in.into())
        })
        .err()
        .unwrap();
        assert_eq!(refused.exit_code(), 3);
        assert!(refused.message().contains(not_signed_in), "{}", refused.message());
        assert!(refused.to_string().contains("--no-verify"));
        assert!(refused.to_string().contains("--clinic exampleclinic"));

        let undecided = manual_session(&raw, clinic(), agent, true, &adult1(), |_, _| {
            Confirm::undecided("GET /x answered HTTP 503")
        })
        .err()
        .unwrap();
        assert_eq!(undecided.exit_code(), 5);

        let failed = manual_session(&raw, clinic(), agent, true, &adult1(), |_, _| {
            Confirm::Fail(CliError::Other("x".into()))
        })
        .err()
        .unwrap();
        assert_eq!(failed.exit_code(), 1);

        // The token alone, no user agent, unchecked.
        let unchecked = manual_session(&Secret::new(access()), clinic(), None, false, &adult1(), |_, _| {
            panic!("--no-verify makes no read")
        })
        .unwrap();
        assert_eq!(unchecked.access_token.expose(), access());
        assert!(unchecked.refresh_token.is_none());
        assert_eq!(unchecked.user_agent, None);

        // What is not a token is checked before any read.
        let bad = manual_session(
            &Secret::new("dummy_secret"),
            clinic(),
            agent,
            true,
            &adult1(),
            |_, _| panic!("no read for what is not a token"),
        );
        let e = bad.err().unwrap();
        assert_eq!(e.exit_code(), 2);
        assert!(!e.to_string().contains("dummy_secret"), "{e}");
    }

    fn temp_root(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("embryooptions-auth-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = root.join(format!("piekstra.{BIN}")).join("browser-profile");
        (root, profile)
    }

    /// The status's browser field on a temp dir through `profile_exists_in`,
    /// so the test never reads the owner's real data dir.
    #[test]
    fn auth_status_reports_the_kept_browser_profile() {
        let (root, _) = temp_root("status");
        let profile = root.join(format!("piekstra.{BIN}")).join("browser-profile-adult1");
        let exists = || pk_cli_browser::named_profile_exists_in(&root, BIN, &StorageName::parse("adult1").unwrap());
        assert_eq!(browser_profile_status(false, exists), (Some(false), None));
        assert!(!root.exists(), "asking creates nothing");

        std::fs::create_dir_all(&profile).unwrap();
        assert_eq!(browser_profile_status(false, exists), (Some(true), None));
        let mut status = AuthStatus::new(false, false, AuthMethod::BrowserSession);
        status.browser_profile = browser_profile_status(false, exists).0;
        assert_eq!(status.to_json()["browser_profile"], true);
        assert_eq!(status.to_json()["method"], "browser-session");

        // Under the test service the real profile is never asked about.
        let (field, line) = browser_profile_status(true, || panic!("the real profile was read"));
        assert_eq!(field, None);
        assert!(line.unwrap().contains(KEYCHAIN_SERVICE_ENV));

        // A profile that needs repair leaves the field out with a warning.
        std::fs::remove_dir(&profile).unwrap();
        std::fs::write(&profile, "x").unwrap();
        let (field, line) = browser_profile_status(false, exists);
        assert_eq!(field, None);
        assert!(line.unwrap().starts_with("warning: "));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The logout's removals on fakes and a temp dir through
    /// `forget_profile_in`: the keychain item first, then the profile, both
    /// reported.
    #[test]
    fn logout_removes_the_session_then_the_kept_profile() {
        let (root, _) = temp_root("logout");
        let profile = root.join(format!("piekstra.{BIN}")).join("browser-profile-adult1");
        std::fs::create_dir_all(profile.join("Default")).unwrap();
        let order = std::cell::RefCell::new(Vec::new());
        let done = run_logout(
            &RefreshLock::for_test(),
            || {
                order.borrow_mut().push("keychain");
                Ok(true)
            },
            Some(|| {
                order.borrow_mut().push("profile");
                pk_cli_browser::forget_named_profile_in(&root, BIN, &StorageName::parse("adult1").unwrap())
            }),
            &adult1(),
        )
        .unwrap();
        assert_eq!(*order.borrow(), ["keychain", "profile"]);
        assert_eq!(
            done,
            LoggedOut {
                session_removed: true,
                browser_profile_removed: Some(true)
            }
        );
        assert!(!profile.exists());
        assert_eq!(
            done.to_json(),
            json!({ "schema": "auth-logout/v1", "session_removed": true, "browser_profile_removed": true })
        );
        assert_eq!(
            done.line(),
            "logged out: the session was removed from the vault; the browser profile was removed"
        );

        let nothing = run_logout(
            &RefreshLock::for_test(),
            || Ok(false),
            Some(|| pk_cli_browser::forget_named_profile_in(&root, BIN, &StorageName::parse("adult1").unwrap())),
            &adult1(),
        )
        .unwrap();
        assert_eq!(
            nothing.line(),
            "logged out: no session was stored; no browser profile was kept"
        );

        let nobody = None::<fn() -> Result<bool, BrowserError>>;
        let left = run_logout(&RefreshLock::for_test(), || Ok(false), nobody, &adult1()).unwrap();
        assert!(left.to_json().get("browser_profile_removed").is_none());
        assert!(left.line().contains("left alone"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A browser profile that stays is named, with what went.
    #[test]
    fn a_logout_that_fails_halfway_says_what_was_done() {
        let e = run_logout(
            &RefreshLock::for_test(),
            || Ok(true),
            Some(|| Err(BrowserError::ProfileInUse("a Chrome has it".into()))),
            &adult1(),
        )
        .err()
        .unwrap();
        assert_eq!(e.exit_code(), 1);
        assert!(e.to_string().contains("the session was removed"), "{e}");
    }

    /// A profile a release from before storage names added.
    fn stored(name: &str) -> StoredProfile {
        let profiles: Profiles = serde_json::from_str(&format!(r#"{{"{name}":{{}}}}"#)).unwrap();
        profiles.stored(&ProfileName::parse(name).unwrap()).unwrap()
    }

    /// Only a renamed profile's removal loses the name its exported ids are
    /// made with, so only that one is told of. While another profile has that
    /// name, or the config does not say, no command is given that names it.
    #[test]
    fn removing_a_renamed_profile_names_the_name_it_was_added_with() {
        let name = |n: &str| ProfileName::parse(n).unwrap();
        let mut profiles = Profiles::new();
        profiles.add(name("a"));
        assert_eq!(
            removed_note(&profiles.stored(&name("a")).unwrap(), Some(&Profiles::new())),
            None
        );
        profiles.rename(&name("a"), &name("b")).unwrap();
        let gone = profiles.stored(&name("b")).unwrap();
        profiles.remove(&name("b"));
        let note = removed_note(&gone, Some(&profiles)).unwrap();
        assert!(note.contains("profiles add a`"), "{note}");
        assert!(note.contains("profiles rename a b`"), "{note}");

        // `a` is another login by now: adding it would fail, and the rename
        // would give that login the removed one's name.
        profiles.add(name("a"));
        for (now, has) in [(Some(&profiles), "has"), (None, "may have")] {
            let note = removed_note(&gone, now).unwrap();
            assert!(
                note.contains(&format!("Another profile {has} the name `a` now")),
                "{note}"
            );
            assert!(
                !note.contains("profiles add") && !note.contains("profiles rename"),
                "{note}"
            );
        }
    }

    /// One vault serves every `--config`: the question says so, with how many
    /// sessions are of no profile here. Counting them asks the person nothing:
    /// with a keychain that would show a dialog, the number is left out.
    #[test]
    fn a_reset_says_what_it_takes_from_other_configs() {
        let dir = temp_dir("reset");
        let keys = Arc::new(MemoryKeys::new());
        let open = || in_vault(Vault::new(keys.clone(), dir.join("vault")));
        let profiles = |names: &str| -> Profiles { serde_json::from_str(names).unwrap() };
        for name in ["adult1", "adult2"] {
            open().put(&stored(name), &dummy_session()).unwrap();
        }
        let both = profiles(r#"{"adult1":{},"adult2":{}}"#);
        let asked = reset_question(&open(), || Ok(both));
        assert!(!asked.contains("of them"), "{asked}");
        let one = || Ok(profiles(r#"{"adult1":{}}"#));
        let asked = reset_question(&open(), one);
        assert!(asked.contains("vault, 1 of them of no profile"), "{asked}");

        keys.refuse(Refusal::Denied);
        let reads = keys.reads();
        let asked = reset_question(&open(), one);
        assert!(!asked.contains("of them"), "{asked}");
        assert!(asked.contains("Every --config shares the vault"), "{asked}");
        assert_eq!(keys.reads(), reads, "a dialog");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `auth reset` takes every session, and its document is the family's
    /// `auth-reset/v1`: `entries_removed`, with `sessions_removed` kept for this
    /// version (deprecated), `ended_at_provider`, and the command to sign in
    /// again, which its text says too.
    #[test]
    fn a_reset_takes_every_session_and_says_the_shared_fields() {
        let dir = temp_dir("reset-done");
        let keys = Arc::new(MemoryKeys::new());
        let open = || in_vault(Vault::new(keys.clone(), dir.join("vault")));
        for name in ["adult1", "adult2"] {
            open().put(&stored(name), &dummy_session()).unwrap();
        }
        let v = reset_done(&open()).unwrap();
        assert_eq!(v["schema"], "auth-reset/v1", "{v}");
        assert_eq!(v["entries_removed"], 2, "{v}");
        assert_eq!(v["sessions_removed"], v["entries_removed"], "{v}");
        assert_eq!(v["ended_at_provider"], false, "{v}");
        assert_eq!(
            v["remedy"],
            "sign in again: `embryooptions auth login --browser --clinic <SLUG> --profile <NAME>`"
        );
        assert!(open().vault().names().unwrap().is_empty());
        assert_eq!(
            reset_text(&v),
            "reset: 2 stored session(s) and the vault's key removed, and Embryo Options was not told; \
             sign in again: `embryooptions auth login --browser --clinic <SLUG> --profile <NAME>`"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `auth status` of an entry that does not read: it is there, and not signed
    /// in. Another profile's is not touched by it.
    #[test]
    fn a_damaged_entry_is_stored_and_not_signed_in() {
        let dir = temp_dir("damaged");
        let keys = Arc::new(MemoryKeys::new());
        let open = || in_vault(Vault::new(keys.clone(), dir.join("vault")));
        for name in ["adult1", "adult2"] {
            open().put(&stored(name), &dummy_session()).unwrap();
        }
        let vault = Vault::new(keys.clone(), dir.join("vault"));
        vault.put("adult1/session", &Secret::new("not-a-session")).unwrap();
        let of = |name: &str| held_by(&open(), &stored(name)).unwrap();
        assert!(matches!(of("adult1"), (true, None)));
        assert!(matches!(of("adult2"), (true, Some(_))));
        assert!(matches!(of("adult3"), (false, None)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A keychain that does not give the key has lost nothing: a new sign-in
    /// and the removal of a leftover stop before the browser or stdin is
    /// touched, with every file as it was, also for a profile with no session
    /// beside another's, and `auth status` has the error. `auth logout` and
    /// `profiles remove` read no key, and stop only where nothing can be
    /// deleted.
    #[test]
    fn a_keychain_that_does_not_give_the_key_stops_with_nothing_changed() {
        let dir = temp_dir("refused");
        let keys = Arc::new(MemoryKeys::new());
        let open = || in_vault(Vault::new(keys.clone(), dir.join("vault")));
        let profiles: Profiles = serde_json::from_str(r#"{"adult1":{},"adult3":{}}"#).unwrap();
        let (held, new) = (stored("adult1"), stored("adult3"));
        // Reaching the input would be exit 2: the variable is not set.
        let cmd = {
            use clap::Parser;
            let words = [
                "embryooptions",
                "auth",
                "login",
                "--from-env",
                "EMBRYOOPTIONS_TEST_NOT_SET",
                "--clinic",
                "exampleclinic",
                "--overwrite",
            ];
            match crate::cli::Cli::try_parse_from(words).unwrap().command {
                crate::cli::Command::Auth(crate::cli::AuthCmd::Login(cmd)) => cmd,
                _ => panic!("not auth login"),
            }
        };
        let sign_in = |who: &StoredProfile| {
            let nowhere = "http://127.0.0.1:9";
            login_in(&open(), &cmd, Some(clinic()), nowhere, who, false, true, || {
                Ok(profiles.clone())
            })
        };
        for name in ["adult1", "adult2"] {
            open().put(&stored(name), &dummy_session()).unwrap();
        }
        let left = Leftover {
            storage_name: StorageName::parse("adult2").unwrap(),
            entries: 1,
            browser_profile: true,
            files: 0,
        };
        let files = || {
            let all = std::fs::read_dir(dir.join("vault")).unwrap();
            let mut all: Vec<_> = all.map(|f| f.unwrap().path()).collect();
            all.sort();
            let read = |f: std::path::PathBuf| (f.clone(), std::fs::read(f).unwrap());
            all.into_iter().map(read).collect::<Vec<_>>()
        };
        let before = files();
        let touched = |_: &StorageName| -> Result<bool, BrowserError> { panic!("the browser profile was touched") };
        let stays = || -> Result<(), CliError> { panic!("the config entry was dropped") };
        let refusals = Refusal::ALL.map(Some).into_iter().chain([None]);
        for (how, code) in refusals.zip([1, 3, 3, 5]) {
            match how {
                Some(how) => keys.refuse(how),
                None => keys.cut_off(),
            }
            let logout = |forget: &dyn Fn(&StorageName) -> Result<bool, BrowserError>| {
                let store = open();
                let forget = || forget(held.storage());
                run_logout(&store.lock, || store.delete(&held), Some(forget), held.name())
            };
            match how {
                // No key is read, so it goes through.
                Some(_) => {
                    let done = logout(&|_| Ok(true)).unwrap();
                    assert!(done.session_removed && done.browser_profile_removed == Some(true));
                    assert_eq!(files().len(), before.len() - 1);
                    for (path, bytes) in &before {
                        std::fs::write(path, bytes).unwrap();
                    }
                }
                None => {
                    let e = logout(&touched).unwrap_err();
                    assert_eq!((e.exit_code(), files()), (code, before.clone()));
                    let e = remove_from(&open(), &held, touched, &stays).unwrap_err();
                    assert_eq!((e.exit_code(), files()), (code, before.clone()));
                }
            }
            let stopped = [
                sign_in(&held).unwrap_err(),
                sign_in(&new).unwrap_err(),
                held_by(&open(), &held).err().unwrap(),
                remove_leftover_from(&open(), &left, touched).unwrap_err(),
            ];
            for e in stopped {
                assert!(e.key_not_given(), "{how:?}: {e}");
                assert_eq!((e.exit_code(), files()), (code, before.clone()), "{how:?}: {e}");
            }
            keys.reconnect();
        }
        remove_leftover_from(&open(), &left, |_| Ok(true)).unwrap();
        assert_eq!(files().len(), before.len() - 1);
        // With the key lost nothing could be stored: each names the way out.
        keys.forget();
        let before = files();
        let mut found = Leftovers::new(BIN, &profiles).unwrap();
        let listed = open().leftovers(&LeftoversArgs::default(), &mut found);
        let lost = [
            sign_in(&held),
            sign_in(&new),
            remove_leftover_from(&open(), &left, touched),
            listed,
        ];
        for e in lost.map(Result::unwrap_err) {
            assert_eq!((e.exit_code(), files()), (1, before.clone()));
            assert!(e.remedy().unwrap().starts_with("embryooptions auth reset"), "{e}");
        }
        let e = held_by(&open(), &held).err().unwrap();
        assert!(e.remedy().unwrap().starts_with("embryooptions auth reset"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `profiles remove` needs no key: with it lost, the profile's session and
    /// config entry go, and another profile's session stays.
    #[test]
    fn removing_a_profile_needs_no_key() {
        let dir = temp_dir("remove");
        let keys = Arc::new(MemoryKeys::new());
        let open = || in_vault(Vault::new(keys.clone(), dir.join("vault")));
        for name in ["adult1", "adult2"] {
            open().put(&stored(name), &dummy_session()).unwrap();
        }
        keys.forget();
        let (reads, dropped) = (keys.reads(), Cell::new(false));
        let drop_entry = || {
            dropped.set(true);
            Ok(())
        };
        remove_from(&open(), &stored("adult1"), |_| Ok(true), &drop_entry).unwrap();
        assert!(dropped.get());
        assert_eq!(keys.reads(), reads);
        assert!(matches!(open().held(&stored("adult1")).unwrap(), Held::Nothing));
        assert!(matches!(open().held(&stored("adult2")).unwrap(), Held::Lost(_)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A session that was deleted while another process kept the refresh lock:
    /// the browser profile goes too, and the error is the lock's, also when a
    /// Chrome open on the browser profile keeps that. A session that stayed
    /// keeps the browser profile, and the error names the command to run again.
    #[test]
    fn a_logout_without_the_lock_removes_the_browser_profile_too() {
        let lock = RefreshLock::for_test().wait_at_most(Duration::from_millis(50));
        let again = format!("{BIN} auth logout --profile adult1");
        let forgotten = Cell::new(false);
        let browser = || {
            forgotten.set(true);
            Ok(true)
        };
        let held = |f: &dyn Fn() -> Result<LoggedOut, CliError>| RefreshLock::at(lock.path()).hold(|| Ok(f())).unwrap();
        let e = held(&|| run_logout(&lock, || Ok(true), Some(browser), &adult1())).unwrap_err();
        assert_eq!(e.exit_code(), 5, "{e}");
        assert!(forgotten.replace(false), "the browser profile stayed");
        let remedy = e.remedy().unwrap();
        assert!(
            remedy.contains("the browser profile was removed") && remedy.contains(&again),
            "{remedy}"
        );

        let in_use = || Err(BrowserError::ProfileInUse("a Chrome has it".into()));
        let e = held(&|| run_logout(&lock, || Ok(true), Some(in_use), &adult1())).unwrap_err();
        assert_eq!(e.exit_code(), 5, "{e}");
        assert!(e.message().contains("still on this machine"), "{e}");
        assert!(e.remedy().unwrap().contains(&again), "{e}");

        // A cause with a remedy of its own keeps it, and what is left is said too.
        for own in [None, Some("unlock the keychain")] {
            let stays = || {
                let e = CliError::Other("deleting the entry: no".into());
                Err(own.into_iter().fold(e, |e, own| e.with_remedy(own)))
            };
            let e = run_logout(&lock, stays, Some(browser), &adult1()).unwrap_err();
            assert!(!forgotten.get());
            assert!(e.message().contains("the browser profile was left in place"), "{e}");
            assert!(e.to_string().contains(&again), "{e}");
            assert!(own.is_none_or(|own| e.remedy() == Some(own)), "{e}");
        }
    }
}
