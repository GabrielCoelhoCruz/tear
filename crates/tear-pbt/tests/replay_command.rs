//! The printed replay command, run as a user runs it: pasted into a shell at the root of the
//! two-package workspace in `tests/fixtures/replay-workspace`, where most targets have a test
//! named `round_trip` and the lib shares `same_name` with a custom `[[test]]`.
// The printed command can quote a glob for the shell, so it's run through `sh`.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Command, Output};

const BUG: &str = "TEAR_REPLAY_FIXTURE_BUG";

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/replay-workspace")
}

/// `sh -c <script>` in the fixture, with the planted bug on and no outer `PBT_*` settings. The
/// script calls cargo as `$CARGO`.
fn sh(script: &str, replay: Option<&str>) -> Output {
    // A target directory of its own: the outer cargo test holds the one it builds into.
    let outer_target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let mut cmd = Command::new("sh");
    cmd.args(["-c", script])
        .current_dir(fixture())
        .env(
            "CARGO",
            std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
        )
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
    cmd.output().expect("run sh in the replay fixture")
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

/// Fails the planted bug with `first` (cargo arguments), then runs the replay line it printed.
/// `Err` says what went wrong, so every case is checked before the test fails.
fn replay_case(first: &str, expected: &str) -> Result<(), String> {
    let output = text(&sh(
        &format!("\"$CARGO\" test -q -p app-core {first} -- --exact"),
        None,
    ));
    let line = output
        .lines()
        .find(|l| l.trim_start().starts_with("Replay natively:"))
        .ok_or_else(|| {
            format!("`{first}`: the planted bug must fail and print a replay:\n{output}")
        })?;
    let (token, printed) = line
        .split("PBT_REPLAY=")
        .nth(1)
        .and_then(|rhs| rhs.split_once(' '))
        .ok_or_else(|| format!("expected PBT_REPLAY=<token> <command>, got: {line}"))?;
    let printed = printed.trim();
    if printed != expected {
        return Err(format!("`{first}` printed\n  {printed}\nnot\n  {expected}"));
    }

    let args = printed
        .strip_prefix("cargo ")
        .ok_or_else(|| format!("not a cargo command: {printed}"))?;
    let replay = sh(&format!("\"$CARGO\" {args}"), Some(token));
    let output = text(&replay);
    let problem = if replay.status.success() {
        "passed, but the failure must happen again"
    } else if !output.contains("Minimal counterexample:\n    10") {
        "didn't reproduce the counterexample"
    } else if tests_run(&output) != 1 {
        "didn't run exactly the one failing test"
    } else if output.contains("ReplayMismatch") {
        "reached another property, which refused the token"
    } else {
        return Ok(());
    };
    Err(format!("`{printed}` {problem}:\n{output}"))
}

#[test]
fn the_printed_replay_command_runs_only_the_failing_test_from_a_workspace_root() {
    let manifest = std::fs::read_to_string(fixture().join("app-core/Cargo.toml"))
        .expect("read the fixture manifest");
    let lib = std::fs::read_to_string(fixture().join("app-core/src/lib.rs"))
        .expect("read the fixture lib");
    assert!(
        manifest.contains("name = \"custom-dupe\"")
            && manifest.contains("path = \"src/custom_example.rs\"")
            && lib.contains("fn same_name")
            && fixture().join("other/src/lib.rs").exists(),
        "the replay fixture changed"
    );

    // How each failure is first run, and the command it must print.
    let cases = [
        // `#[tear_pbt::test]` in the lib's `mod tests`.
        (
            "--lib tests::round_trip",
            "cargo test -p app-core --lib tests::round_trip -- --exact",
        ),
        // In `src/bin/tool-x.rs`: the bin keeps its hyphen.
        (
            "--bin tool-x tests::round_trip",
            "cargo test -p app-core --bin tool-x tests::round_trip -- --exact",
        ),
        // In `tests/it-one.rs`: the target is `it-one`, not the crate name `it_one`.
        (
            "--test it-one round_trip",
            "cargo test -p app-core --test it-one round_trip -- --exact",
        ),
        // In `examples/demo.rs`: `cargo test` alone builds no example.
        (
            "--example demo tests::example_round_trip",
            "cargo test -p app-core --example demo tests::example_round_trip -- --exact",
        ),
        // `[[test]] name = "custom-dupe"` at `tests/custom_path.rs`, whose `same_name` the lib
        // has too: anything but this one target meets the lib's `same_name` first.
        (
            "--test custom-dupe same_name",
            "cargo test -p app-core --test 'custom?dupe' same_name -- --exact",
        ),
        // `[[example]]` at `src/custom_example.rs`: it could be a bin, so every target.
        (
            "--example custom-example tests::custom_example_round_trip",
            "cargo test -p app-core --all-targets tests::custom_example_round_trip -- --exact",
        ),
        // A builder in a plain `#[test]` knows only its package: every target.
        (
            "--test it-one plain_round_trip",
            "cargo test -p app-core --all-targets plain_round_trip -- --exact",
        ),
        // A plain `#[test]` in `benches/`, which `cargo test` alone doesn't build.
        (
            "--bench plain-bench bench_plain_round_trip",
            "cargo test -p app-core --all-targets bench_plain_round_trip -- --exact",
        ),
    ];
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(first, expected)| replay_case(first, expected).err())
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} replay commands are wrong:\n\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n\n")
    );
}
