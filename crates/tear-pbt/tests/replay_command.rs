//! The printed replay command, run as a user runs it: from the root of the two-package workspace in
//! `tests/fixtures/replay-workspace`, where every target has a test named `round_trip`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BUG: &str = "TEAR_REPLAY_FIXTURE_BUG";

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/replay-workspace")
}

/// `cargo` in the fixture, with the planted bug on and no outer `PBT_*` settings.
fn cargo(args: &[&str], replay: Option<&str>) -> Output {
    // A target directory of its own: the outer cargo test holds the one it builds into.
    let outer_target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.args(args)
        .current_dir(fixture())
        .env(
            "CARGO_TARGET_DIR",
            outer_target.join("pbt-replay-workspace"),
        )
        .env(BUG, "1")
        .env("PBT_FAILURE_DIR", "none")
        .env_remove("PBT_SEED")
        .env_remove("PBT_PROFILE")
        .env_remove("PBT_MAX_RUNS")
        .env_remove("PBT_REPLAY");
    if let Some(token) = replay {
        cmd.env("PBT_REPLAY", token);
    }
    cmd.output().expect("run cargo in the replay fixture")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// How many tests ran, summed over every test binary cargo ran.
fn tests_run(output: &str) -> usize {
    output
        .lines()
        .filter_map(|l| l.strip_prefix("running "))
        .filter_map(|rest| rest.split(' ').next()?.parse::<usize>().ok())
        .sum()
}

#[test]
fn the_printed_replay_command_runs_only_the_failing_test_from_a_workspace_root() {
    let source = std::fs::read_to_string(fixture().join("app-core/tests/it-one.rs"))
        .expect("read the fixture");
    assert!(
        source.contains("planted bug") && source.contains("fn plain_round_trip"),
        "the replay fixture changed"
    );
    assert!(
        Path::new(&fixture().join("other/src/lib.rs")).exists(),
        "the replay fixture lost its second package"
    );

    // How each failure is first run, and the command it must print.
    let cases = [
        // `#[tear_pbt::test]` in the lib's `mod tests`.
        (
            vec!["--lib", "tests::round_trip"],
            "cargo test -p app-core --lib tests::round_trip -- --exact",
        ),
        // In `src/bin/tool-x.rs`: the bin keeps its hyphen.
        (
            vec!["--bin", "tool-x", "tests::round_trip"],
            "cargo test -p app-core --bin tool-x tests::round_trip -- --exact",
        ),
        // In `tests/it-one.rs`: the target is `it-one`, not the crate name `it_one`.
        (
            vec!["--test", "it-one", "round_trip"],
            "cargo test -p app-core --test it-one round_trip -- --exact",
        ),
        // A builder in a plain `#[test]` knows only its package: no guessed target.
        (
            vec!["--test", "it-one", "plain_round_trip"],
            "cargo test -p app-core plain_round_trip -- --exact",
        ),
    ];
    for (select, expected) in cases {
        let mut args = vec!["test", "-q", "-p", "app-core"];
        args.extend(&select);
        args.extend(["--", "--exact"]);
        let first = text(&cargo(&args, None));
        let line = first
            .lines()
            .find(|l| l.trim_start().starts_with("Replay natively:"))
            .unwrap_or_else(|| panic!("the planted bug must fail and print a replay:\n{first}"));
        let (token, printed) = line
            .split("PBT_REPLAY=")
            .nth(1)
            .and_then(|rhs| rhs.split_once(' '))
            .expect("PBT_REPLAY=<token> <command>");
        assert_eq!(printed.trim(), expected, "the printed replay command");

        let words: Vec<&str> = printed.split_whitespace().collect();
        assert_eq!(words[0], "cargo");
        let replay = cargo(&words[1..], Some(token));
        let output = text(&replay);
        assert!(
            !replay.status.success(),
            "replaying `{printed}` must fail again:\n{output}"
        );
        assert!(
            output.contains("Minimal counterexample:\n    10"),
            "replaying `{printed}` must reproduce the counterexample:\n{output}"
        );
        assert_eq!(
            tests_run(&output),
            1,
            "`{printed}` from the workspace root must run exactly the failing test:\n{output}"
        );
        assert!(
            !output.contains("ReplayMismatch"),
            "`{printed}` must not reach another property that refuses the token:\n{output}"
        );
    }
}
