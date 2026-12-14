//! Every command names its login, and nothing picks one silently
//! (medical-common DESIGN.md §1.1). The tests are pk-med-records'; this is
//! embryooptions's command table.

use clap::CommandFactory;
use pk_med_records::test_util::commands::{Commands, Needs::*};

fn commands() -> Commands {
    Commands::new(
        env!("CARGO_BIN_EXE_embryooptions"),
        embryooptions::cli::Cli::command(),
        // The arguments leave only the command's login missing.
        &[
            ("auth login", &["--browser", "--clinic", "exampleclinic"], Login),
            ("auth status", &[], Login),
            ("auth logout", &[], Login),
            ("auth reset", &[], Nothing),
            ("auth key", &[], Nothing),
            ("patients list", &[], Records),
            ("accounts list", &[], Records),
            ("bills list", &[], Records),
            ("bills show", &["x"], Records),
            ("payments list", &[], Records),
            ("records export", &["--ndjson"], Records),
            ("documents list", &[], Records),
            ("documents download", &["--all", "-o", "out"], Records),
            ("api", &["GET", "/api/Members/{memberId}/MemberAccount/Member"], Login),
            ("config path", &[], Nothing),
            ("config show", &[], Nothing),
            ("profiles list", &[], Nothing),
            ("profiles add", &["adult9"], Nothing),
            ("profiles rename", &["adult1", "adult9"], Nothing),
            ("profiles remove", &["adult1"], Nothing),
            ("profiles leftovers", &[], Nothing),
            ("self-update", &["--check"], Nothing),
            ("completions", &["bash"], Nothing),
            ("info", &[], Nothing),
        ],
    )
}

pk_med_records::command_tests!(commands());
