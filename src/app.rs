//! The commands: argument checks, which profile, and output.

use clap::{CommandFactory, Parser};
use pk_cli_config::profile::command::{run_without_adopt, update_in, Change, DropEntry, ProfileHost};
use pk_cli_config::profile::leftovers::{Leftover, Leftovers, LeftoversArgs};
use pk_cli_config::profile::{Profiles, StoredProfile};
use pk_cli_config::ConfigStore;
use pk_cli_core::info::{AuthInfo, CliInfo};
use pk_cli_core::{output, CliError, Paged, RangeArgs};
use pk_cli_selfupdate::Updater;
use pk_med_records::{
    create_export_file, refuse_profile, require_profile, EarlierSignIns, Finished, RecordsExport, Trailer,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};

use crate::cli::*;
use crate::portal::{Env, Site};
use crate::readers;

const REPO: &str = "own-your-health/embryooptions-cli";
/// The profiles `info` names (cli-info/v1).
pub const PROFILES: &[&str] = &[pk_med_records::PROFILE, pk_cli_documents::PROFILE];

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    /// The Embryo Options logins, one per user name (`embryooptions profiles add <NAME>`).
    #[serde(default, skip_serializing_if = "Profiles::is_empty")]
    pub profiles: Profiles,
}

pub fn main() {
    // A reader that closes the pipe early (`embryooptions api GET ... | head`)
    // ends the process quietly, as it does any Unix tool.
    #[cfg(unix)]
    // SAFETY: called first, before any thread starts; it only resets the
    // disposition Rust's runtime set for SIGPIPE back to the default.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    match run(&cli) {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(e) => {
            // An export that failed before its stream began: after the line
            // people read, its `--json` document as stderr's last line, for
            // medrec to read its reason (medical-common v0.6.20). One that
            // failed after the header ended its stream already.
            if let Command::Records(RecordsCmd::Export(a)) = &cli.command {
                if a.ndjson && !cli.common.json {
                    std::process::exit(pk_med_records::fail_before_header(&e));
                }
            }
            std::process::exit(output::fail(&e, cli.common.json));
        }
    }
}

/// `auth key`: the vault's key read past every cache, with a lost key naming
/// `auth reset`, as every other read does. Its report is printed here, and its
/// exit code returned for `main` to end with.
pub fn auth_key(cli: &Cli, args: &pk_cli_auth::key::KeyArgs) -> Result<i32, CliError> {
    no_profile(cli, "auth key")?;
    let store = crate::session::SessionStore::open()?;
    let check = store.vault().check_key(args)?.map_failure(crate::session::lost_key);
    Ok(check.emit(cli.common.json))
}

/// For a command that uses no one profile's sign-in: `--profile` is exit 2.
fn no_profile(cli: &Cli, command: &str) -> Result<(), CliError> {
    refuse_profile(cli.profile.profile.as_deref(), BIN, command)
}

fn store(cli: &Cli) -> ConfigStore {
    ConfigStore::new(BIN).with_override(cli.config.clone())
}

fn note(cli: &Cli, msg: &str) {
    if !cli.common.quiet {
        eprintln!("{msg}");
    }
}

/// The process's exit code: 0, or an incomplete stream's error code.
pub fn run(cli: &Cli) -> Result<i32, CliError> {
    let profiles = || configured(&store(cli));
    // The login `--profile` names, which must be configured: exit 2 otherwise,
    // before any keychain read or request.
    let signed_in = || {
        let given = cli.profile.profile.as_deref();
        require_profile(given, &profiles()?, BIN, EarlierSignIns::Never)
    };
    match &cli.command {
        Command::Auth(cmd) => {
            let (json, quiet) = (cli.common.json, cli.common.quiet);
            match cmd {
                AuthCmd::Key(args) => return auth_key(cli, args),
                AuthCmd::Reset { force } => {
                    no_profile(cli, "auth reset")?;
                    crate::auth::reset(*force, cli.common.interactive(), json, quiet, profiles)?;
                }
                AuthCmd::Login(args) => crate::auth::login(args, &signed_in()?, json, quiet, profiles)?,
                AuthCmd::Status => crate::auth::status(&signed_in()?, json, quiet)?,
                AuthCmd::Logout => crate::auth::logout(&signed_in()?, json, quiet)?,
            }
        }
        Command::Profiles(cmd) => {
            no_profile(cli, "profiles")?;
            run_without_adopt(cmd, &Host(&store(cli), cli.common.quiet), &cli.common)?;
        }
        Command::Config(cmd) => {
            no_profile(cli, "config")?;
            config(cli, cmd)?;
        }
        Command::Patients(PatientsCmd::List) => {
            let profile = signed_in()?;
            let v = read(cli, &profile, readers::patients)?;
            print_list(cli, &v, &["id", "organization", "relationship", "kind"], "patients");
        }
        Command::Accounts(AccountsCmd::List) => {
            let profile = signed_in()?;
            let v = read(cli, &profile, readers::accounts_list)?;
            print_list(cli, &v, readers::ACCOUNT_COLUMNS, "accounts");
        }
        Command::Bills(BillsCmd::List(args)) => {
            args.range.validate()?;
            let profile = signed_in()?;
            let v = read(cli, &profile, |site| readers::bills_list(site, args.open, &args.range))?;
            print_list(cli, &v, readers::BILL_COLUMNS, "bills");
        }
        Command::Bills(BillsCmd::Show(args)) => {
            if args.id.trim().is_empty() {
                return Err(CliError::Usage(format!("give the bill's id from `{BIN} bills list`")));
            }
            let profile = signed_in()?;
            let v = read(cli, &profile, |site| readers::bill_show(site, &args.id))?;
            print_bill(cli, &v);
        }
        Command::Payments(PaymentsCmd::List(args)) => {
            args.range.validate()?;
            let profile = signed_in()?;
            let v = read(cli, &profile, |site| readers::payments_list(site, &args.range))?;
            print_list(cli, &v, readers::PAYMENT_COLUMNS, "payments");
        }
        Command::Records(RecordsCmd::Export(args)) => {
            // Its own checks first: they reach neither the vault nor the site.
            export_args(cli, args)?;
            let profile = signed_in()?;
            return export(cli, &Env::for_binary(store(cli))?, &profile, args);
        }
        Command::Documents(DocumentsCmd::List) => {
            signed_in()?;
            let docs = readers::documents();
            if cli.common.json {
                Paged::new("document", docs).emit(true);
            } else {
                note(cli, &format!("no documents: {}", readers::NO_DOCUMENTS));
            }
        }
        Command::Documents(DocumentsCmd::Download(args)) => {
            if args.all && args.output.as_deref().is_some_and(|p| p.as_os_str() == "-") {
                return Err(CliError::Usage("--all writes a directory, not stdout".into()));
            }
            signed_in()?;
            let batch = readers::download(args)?;
            if cli.common.json {
                output::json(&to_json(&batch)?);
            } else {
                note(
                    cli,
                    &format!("saved no documents to {}: {}", batch.dir, readers::NO_DOCUMENTS),
                );
            }
        }
        Command::Api(args) => {
            let path = crate::client::api_path(&args.path)?;
            let profile = signed_in()?;
            let env = Env::for_binary(store(cli))?;
            let site = Site::open(&env, &profile)?;
            let answer = site.api(&path)?;
            print_api(cli, &answer);
        }
        Command::SelfUpdate(args) => {
            no_profile(cli, "self-update")?;
            Updater {
                repo: REPO.into(),
                binary: BIN.into(),
                target: env!("BUILD_TARGET").into(),
                current: env!("CARGO_PKG_VERSION").into(),
            }
            .run(args, cli.common.json, cli.common.quiet)?;
        }
        Command::Completions { shell } => {
            no_profile(cli, "completions")?;
            clap_complete::generate(*shell, &mut Cli::command(), BIN, &mut std::io::stdout());
        }
        Command::Info => {
            no_profile(cli, "info")?;
            output::json(&serde_json::to_value(info()).expect("CliInfo serializes"));
        }
    }
    Ok(0)
}

/// `info --json` (cli-info/v1).
pub fn info() -> CliInfo {
    CliInfo::new(
        BIN,
        env!("CARGO_PKG_VERSION"),
        &format!("https://github.com/{REPO}"),
        AuthInfo {
            required: true,
            method: "browser-session".into(),
            login_hint: Some(format!("{BIN} auth login --browser --clinic <SLUG> --profile <NAME>")),
        },
        &[
            "profiles",
            "patients",
            "accounts",
            "bills",
            "payments",
            "records",
            "documents",
            "api",
            // Every login command, records export among them, takes --profile.
            pk_med_records::LOGIN_PROFILES,
        ],
    )
    .with_profiles(PROFILES)
}

/// A document as JSON, or the error a machine reader can tell from one.
fn to_json(v: &impl Serialize) -> Result<serde_json::Value, CliError> {
    serde_json::to_value(v).map_err(|e| CliError::Other(format!("serializing: {e}")))
}

/// One signed-in command's read: the profile's session, then `f`.
fn read<T>(cli: &Cli, profile: &StoredProfile, f: impl FnOnce(&Site) -> Result<T, CliError>) -> Result<T, CliError> {
    let env = Env::for_binary(store(cli))?;
    let site = Site::open(&env, profile)?;
    f(&site)
}

fn print_list(cli: &Cli, v: &serde_json::Value, columns: &[&str], what: &str) {
    if cli.common.json {
        output::json(v);
        return;
    }
    let rows = output::rows_of(v, "items");
    if rows.is_empty() {
        note(cli, &format!("no {what}"));
    } else {
        output::table(&output::table_view(&rows, columns));
    }
}

/// `bills show`: the bill's fields, then its charge as a table.
fn print_bill(cli: &Cli, v: &serde_json::Value) {
    if cli.common.json {
        output::json(v);
        return;
    }
    let mut head = v.clone();
    if let Some(o) = head.as_object_mut() {
        o.remove("charges");
        o.remove("schema");
    }
    output::kv(&head, 0);
    let charges = output::rows_of(v, "charges");
    if !charges.is_empty() {
        println!();
        output::table(&output::table_view(&charges, readers::CHARGE_COLUMNS));
    }
}

// ---------------------------------------------------------------- export

/// `records export`'s own checks, before any profile, vault or request.
pub fn export_args(cli: &Cli, args: &ExportArgs) -> Result<(), CliError> {
    if !args.ndjson && args.output.is_none() {
        return Err(CliError::Usage(format!(
            "say where the stream goes: --ndjson for stdout (what `medrec import --from {BIN}` reads), or -o <DIR>"
        )));
    }
    if args.ndjson && cli.common.json {
        return Err(CliError::Usage(
            "--ndjson writes the records stream, which is the output; drop --json".into(),
        ));
    }
    if let Some(s) = &args.since {
        RangeArgs {
            since: Some(s.clone()),
            ..RangeArgs::default()
        }
        .validate()?;
    }
    Ok(())
}

/// The exit code of a stream that ended incomplete: its error's.
pub fn incomplete_exit(trailer: &Trailer) -> i32 {
    trailer.error.as_ref().and_then(|e| e.exit_code).unwrap_or(1)
}

/// `records export` on `env`: the stream on stdout, or with `-o` (a test's
/// server only) in DIR/records.ndjson with a summary.
pub fn export(cli: &Cli, env: &Env, profile: &StoredProfile, args: &ExportArgs) -> Result<i32, CliError> {
    let (patient, org, since) = (args.patient.as_deref(), args.org.as_deref(), args.since.as_deref());
    if let Some(dir) = &args.output {
        // A plain file of records is for a test's server only: medrec reads
        // real records from the stream it runs this command for.
        if env.is_real_site() {
            return Err(CliError::Usage(
                "-o writes records to a plain file, which is for tests against a local server only".into(),
            )
            .with_remedy(format!(
                "`--ndjson` writes the stream to stdout; import real records with medrec, which runs that itself: \
                 `medrec --profile <FOLDER> import --from {BIN} --from-profile {} --patient <ID>` \
                 (`{BIN} patients list` shows the id)",
                profile.name()
            )));
        }
        let site = Site::open(env, profile)?;
        let (path, finished) = export_to_dir(dir, &site, &env.base, patient, org, since)?;
        let summary = RecordsExport::new(path.display().to_string(), &finished);
        if cli.common.json {
            output::json(&to_json(&summary)?);
        } else {
            note(
                cli,
                &format!("wrote {} ({} resources)", path.display(), finished.trailer.total()),
            );
        }
        return Ok(if finished.trailer.complete {
            0
        } else {
            incomplete_exit(&finished.trailer)
        });
    }
    let site = Site::open(env, profile)?;
    let stdout = std::io::stdout();
    let finished = readers::export(&site, &env.base, stdout.lock(), patient, org, since)?;
    Ok(if finished.trailer.complete {
        0
    } else {
        // The trailer carries the error; exit without a second document.
        incomplete_exit(&finished.trailer)
    })
}

/// The stream in `dir`/records.ndjson, written whole or not at all.
pub fn export_to_dir(
    dir: &Path,
    site: &Site,
    origin: &str,
    patient: Option<&str>,
    org: Option<&str>,
    since: Option<&str>,
) -> Result<(PathBuf, Finished), CliError> {
    let mut export = create_export_file(dir)?;
    let finished = readers::export(site, origin, std::io::BufWriter::new(&mut export), patient, org, since)?;
    let path = export.commit(&finished)?;
    Ok((path, finished))
}

/// `api`'s answer: a JSON answer as JSON, a page as its text. With --json,
/// one `api-response/v1` document: status, content type, and the body as
/// JSON or text.
fn print_api(cli: &Cli, a: &crate::client::Answer) {
    let json_body = a
        .content_type
        .as_deref()
        .is_some_and(|t| t.contains("json"))
        .then(|| serde_json::from_slice::<serde_json::Value>(&a.body).ok())
        .flatten();
    if cli.common.json {
        let body = json_body.unwrap_or_else(|| String::from_utf8_lossy(&a.body).into_owned().into());
        output::json(&json!({
            "schema": "api-response/v1",
            "status": a.status,
            "content_type": a.content_type,
            "body": body,
        }));
    } else if let Some(v) = json_body {
        output::json(&v);
    } else {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&a.body);
        if !a.body.ends_with(b"\n") {
            let _ = out.write_all(b"\n");
        }
    }
}

// -------------------------------------------------------------- profiles

/// The profiles in the config as it is now.
pub(crate) fn configured(store: &ConfigStore) -> Result<Profiles, CliError> {
    Ok(store.load::<Config>()?.profiles)
}

/// What embryooptions keeps for a profile beside its config entry: the vault entry
/// and the browser profile, under its storage name. With `--quiet`, no notes.
struct Host<'a>(&'a ConfigStore, bool);

impl ProfileHost for Host<'_> {
    type Help = Help;
    fn bin(&self) -> &str {
        BIN
    }
    fn load(&self) -> Result<Profiles, CliError> {
        configured(self.0)
    }
    fn save(&self, profiles: &Profiles) -> Result<(), CliError> {
        self.update(&mut |now| {
            *now = profiles.clone();
            Ok(())
        })
    }
    fn update(&self, change: Change<'_>) -> Result<(), CliError> {
        update_in(self.0, |cfg: &mut Config| &mut cfg.profiles, change)
    }
    fn remove_data(&self, gone: &StoredProfile, drop_entry: DropEntry<'_>) -> Result<(), CliError> {
        crate::auth::remove_login(gone, drop_entry)?;
        let now = configured(self.0).ok();
        if let Some(note) = crate::auth::removed_note(gone, now.as_ref()).filter(|_| !self.1) {
            eprintln!("note: {note}");
        }
        Ok(())
    }
    fn leftovers(&self, args: &LeftoversArgs, found: &mut Leftovers) -> Result<(), CliError> {
        crate::auth::leftovers(args, found)
    }
    fn remove_leftover(&self, left: &Leftover) -> Result<(), CliError> {
        crate::auth::remove_leftover(left)
    }
}

// ---------------------------------------------------------------- config

fn config(cli: &Cli, cmd: &ConfigCmd) -> Result<(), CliError> {
    let store = store(cli);
    match cmd {
        ConfigCmd::Path => {
            let path = store.path()?;
            if cli.common.json {
                output::json(&json!({ "schema": "config-path/v1", "path": path.display().to_string() }));
            } else {
                println!("{}", path.display());
            }
        }
        ConfigCmd::Show => {
            let cfg: Config = store.load()?;
            let mut v = serde_json::to_value(&cfg).unwrap_or_default();
            if cli.common.json {
                v["schema"] = "config/v1".into();
                output::json(&v);
            } else if v.as_object().is_some_and(|o| o.is_empty()) {
                note(
                    cli,
                    &format!("no settings; profiles are added with `{BIN} profiles add <NAME>`"),
                );
            } else {
                output::render(&v);
            }
        }
    }
    Ok(())
}
