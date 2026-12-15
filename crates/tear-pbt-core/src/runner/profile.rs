//! Built-in profiles (pr, nightly, replay), custom profiles, and environment variables (§5.2, §12.1).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Execution profile configuration (§5.2).
#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub max_runs: usize,
    pub target_steps: usize,
    pub max_shrink_trials: usize,
    pub max_shrink_stalls: usize,
    pub slow_case_ms: Option<u64>,
    /// How long Phase 3 may take in all before `TooSlow` (§8.2); `None`: no limit.
    pub total_generation_timeout_ms: Option<u64>,
}

impl Default for Profile {
    fn default() -> Self {
        Self::pr_plain()
    }
}

impl Profile {
    /// Default PR profile for plain properties (§5.2).
    pub fn pr_plain() -> Self {
        Self {
            name: "pr".to_owned(),
            max_runs: 100,
            target_steps: 50,
            max_shrink_trials: 1_000,
            max_shrink_stalls: 200,
            slow_case_ms: Some(2_000),
            total_generation_timeout_ms: Some(30_000),
        }
    }

    /// Nightly deep-search profile for plain properties (§5.2).
    pub fn nightly_plain() -> Self {
        Self {
            name: "nightly".to_owned(),
            max_runs: 1_000,
            target_steps: 250,
            max_shrink_trials: 5_000,
            max_shrink_stalls: 500,
            slow_case_ms: Some(10_000),
            total_generation_timeout_ms: None,
        }
    }

    /// Single-token deterministic replay profile (§5.2).
    pub fn replay() -> Self {
        Self {
            name: "replay".to_owned(),
            max_runs: 1,
            target_steps: 0,
            max_shrink_trials: 0,
            max_shrink_stalls: 0,
            slow_case_ms: None,
            total_generation_timeout_ms: None,
        }
    }

    pub fn from_name_plain(name: &str) -> Result<Self, String> {
        lookup_profile(name).ok_or_else(|| {
            format!(
                "unknown PBT_PROFILE '{}' (expected 'pr', 'nightly', 'replay', or a registered custom profile)",
                name.trim()
            )
        })
    }
}

/// Custom profiles by name, shared across tests and threads (§5.2, §12.1).
fn custom_profiles() -> &'static Mutex<HashMap<String, Profile>> {
    static CUSTOM_PROFILES: OnceLock<Mutex<HashMap<String, Profile>>> = OnceLock::new();
    CUSTOM_PROFILES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers `profile` under its name for `PBT_PROFILE` and `.profile_name(..)` (§5.2, §12.1),
/// like TypeScript's `registerProfile` and Swift's `ProfileRegistry.register`.
///
/// Registering a name again replaces it. Built-in names (`pr`, `nightly`, `replay`) always
/// resolve to the built-in profile.
pub fn register_profile(profile: Profile) {
    custom_profiles()
        .lock()
        .expect("profile registry lock")
        .insert(profile.name.clone(), profile);
}

/// The profile for `name`: a built-in one, or a registered custom profile (§5.2, §12.1).
pub fn lookup_profile(name: &str) -> Option<Profile> {
    match name.trim() {
        "pr" => return Some(Profile::pr_plain()),
        "nightly" => return Some(Profile::nightly_plain()),
        "replay" => return Some(Profile::replay()),
        _ => {}
    }
    custom_profiles()
        .lock()
        .expect("profile registry lock")
        .get(name.trim())
        .cloned()
}

/// Attribute-level defaults installed by #[tear_pbt::test(...)] around tests.
#[derive(Clone, Debug, Default)]
pub struct AttrDefaults {
    pub test_id: Option<String>,
    pub test_filter: Option<String>,
    /// The package and target the test was compiled in, for the replay command.
    pub package: Option<String>,
    pub cargo_target: Option<CargoTarget>,
    /// The macro's `file!()`, for the replay token's identity (§7.1.1).
    pub test_file: Option<String>,
    pub profile: Option<String>,
    pub runs: Option<usize>,
    pub seed: Option<u64>,
    pub failure_dir: Option<String>,
    pub show_stats: Option<bool>,
    pub target_steps: Option<usize>,
    pub max_shrink_trials: Option<usize>,
}

/// Derives the `libtest`-runnable test filter path from `module_path!()` and the function name.
///
/// Strips the leading crate-root module segment (`my_crate::sub` -> `sub::fn_name`,
/// `my_crate` -> `fn_name`) so `cargo test <id>` matches the test inside its binary.
pub fn derive_test_id(module_path: &str, fn_name: &str) -> String {
    let clean_fn = fn_name.strip_prefix("r#").unwrap_or(fn_name);
    match module_path.split_once("::") {
        Some((_, rel_mod)) if !rel_mod.is_empty() => format!("{rel_mod}::{clean_fn}"),
        _ => clean_fn.to_owned(),
    }
}

/// The test id and replay command `#[tear_pbt::test]` declared for the running test, if any.
pub(crate) fn attr_identity() -> Option<(String, String)> {
    let defs = current_attr_defaults()?;
    let filter = defs.test_filter.or_else(|| defs.test_id.clone())?;
    let cmd = cargo_test_command(defs.package.as_deref(), defs.cargo_target.as_ref(), &filter);
    Some((defs.test_id.unwrap_or(filter), cmd))
}

/// The cargo target a test was compiled in: what `cargo test` needs to build one test binary.
/// A name is passed to cargo as is, so it may be a quoted glob (see [`cargo_target`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CargoTarget {
    Lib,
    Bin(String),
    Test(String),
    Bench(String),
    Example(String),
}

/// The target a test was compiled in, from what cargo tells the crate at compile time:
/// `CARGO_CRATE_NAME`, `CARGO_BIN_NAME`, whether `CARGO_TARGET_TMPDIR` is set (only for
/// integration tests and benches), and the test's `file!()`. `None` when the target can't be
/// named for certain; the replay command then runs every target of the package.
pub fn cargo_target(
    crate_name: Option<&str>,
    bin_name: Option<&str>,
    has_target_tmpdir: bool,
    file: &str,
) -> Option<CargoTarget> {
    let crate_name = crate_name?;
    let parts: Vec<&str> = file.split(['/', '\\']).collect();
    // Cargo sets `CARGO_BIN_NAME` for bins and examples alike, so the path says which. A bin or
    // example at a custom path could be either.
    if let Some(bin) = bin_name {
        let in_src_bin = parts.windows(2).any(|w| w == ["src", "bin"]);
        if in_src_bin || parts.ends_with(&["src", "main.rs"]) {
            return Some(CargoTarget::Bin(bin.to_owned()));
        }
        return parts
            .contains(&"examples")
            .then(|| CargoTarget::Example(bin.to_owned()));
    }
    if !has_target_tmpdir {
        return Some(CargoTarget::Lib);
    }
    // `tests/<name>.rs` or `tests/<name>/…`, and the same under `benches/`.
    let dir = parts
        .iter()
        .rposition(|p| *p == "tests" || *p == "benches")?;
    let entry = parts.get(dir + 1)?;
    let stem = entry.strip_suffix(".rs").unwrap_or(entry);
    let name = if stem.replace('-', "_") == crate_name {
        stem.to_owned()
    } else if crate_name.contains('_') {
        // A custom `[[test]]` name: `CARGO_CRATE_NAME` turned each `-` into `_`, so match either.
        format!("'{}'", crate_name.replace('_', "?"))
    } else {
        crate_name.to_owned()
    };
    Some(if parts[dir] == "tests" {
        CargoTarget::Test(name)
    } else {
        CargoTarget::Bench(name)
    })
}

/// `cargo test [-p <package>] <target> <name> -- --exact`: builds and runs as little as the
/// package and target allow, and runs only the test named exactly `name`. With no target it
/// selects `--all-targets`, since `cargo test` alone skips examples and benches.
pub fn cargo_test_command(
    package: Option<&str>,
    target: Option<&CargoTarget>,
    name: &str,
) -> String {
    let mut cmd = String::from("cargo test");
    if let Some(package) = package {
        cmd.push_str(&format!(" -p {package}"));
    }
    match target {
        Some(CargoTarget::Lib) => cmd.push_str(" --lib"),
        Some(CargoTarget::Bin(n)) => cmd.push_str(&format!(" --bin {n}")),
        Some(CargoTarget::Test(n)) => cmd.push_str(&format!(" --test {n}")),
        Some(CargoTarget::Bench(n)) => cmd.push_str(&format!(" --bench {n}")),
        Some(CargoTarget::Example(n)) => cmd.push_str(&format!(" --example {n}")),
        None => cmd.push_str(" --all-targets"),
    }
    cmd.push_str(&format!(" {name} -- --exact"));
    cmd
}

thread_local! {
    static ATTR_DEFAULTS: RefCell<Option<AttrDefaults>> = const { RefCell::new(None) };
}

pub fn with_attr_defaults<R>(defs: AttrDefaults, f: impl FnOnce() -> R) -> R {
    struct ResetGuard(Option<AttrDefaults>);
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            let prev = self.0.take();
            ATTR_DEFAULTS.with(|slot| *slot.borrow_mut() = prev);
        }
    }
    let prev = ATTR_DEFAULTS.with(|slot| slot.borrow_mut().replace(defs));
    let _guard = ResetGuard(prev);
    f()
}

pub fn current_attr_defaults() -> Option<AttrDefaults> {
    ATTR_DEFAULTS.with(|slot| slot.borrow().clone())
}

/// Settings from outside the code (§12.1): the `PBT_*` variables. A [`RunEnv`](crate::RunEnv)
/// supplies them.
#[derive(Clone, Debug, Default)]
pub struct EnvOverrides {
    pub profile_name: Option<String>,
    pub replay_token: Option<String>,
    pub seed: Option<u64>,
    pub failure_dir: Option<String>,
    pub show_stats: bool,
    /// `PBT_MAX_VALUE_CHARS` (§12.1, §12.2); `Some(0)` means no limit.
    pub max_value_chars: Option<usize>,
    /// `PBT_MAX_RUNS` (§5.2, §12.1): replaces `max_runs` from the profile and from code.
    pub max_runs: Option<usize>,
    /// Makes the built-in `pr` profile's Phase 3 budget grow with the run count (§8.2): this
    /// many milliseconds per run, never below the profile's own budget. `None` (the default)
    /// keeps the profile's budget as it is. The Rust `cargo test` environment sets it, so
    /// `PBT_MAX_RUNS` or `.runs(n)` sizes the budget with the search instead of leaving the
    /// 30s budget `pr` was given for 100 runs in place.
    pub phase3_budget_per_run_ms: Option<u64>,
}

/// Parses `PBT_MAX_RUNS` (§12.1): a positive decimal integer; blank means unset.
pub fn parse_max_runs(raw: &str) -> Result<Option<usize>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<usize>() {
        Ok(n) if n >= 1 && trimmed.bytes().all(|b| b.is_ascii_digit()) => Ok(Some(n)),
        _ => Err(format!(
            "invalid PBT_MAX_RUNS '{raw}': expected a positive decimal integer"
        )),
    }
}

/// Parses a decimal ("42") or 0x-prefixed hex ("0x2a") 64-bit unsigned seed (§12.1, D14).
pub fn parse_seed_str(s: &str) -> Result<u64, String> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid hex PBT_SEED '{s}'"));
        }
        u64::from_str_radix(hex, 16).map_err(|e| format!("invalid hex PBT_SEED '{s}': {e}"))
    } else {
        if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid decimal PBT_SEED '{s}'"));
        }
        trimmed
            .parse::<u64>()
            .map_err(|e| format!("invalid decimal PBT_SEED '{s}': {e}"))
    }
}

#[cfg(test)]
mod cargo_target_tests {
    use super::*;

    #[test]
    fn names_the_target_a_test_was_compiled_in() {
        let lib = cargo_target(Some("my_pkg"), None, false, "crates/my-pkg/src/codec.rs");
        assert_eq!(lib, Some(CargoTarget::Lib));
        let bin = cargo_target(Some("my_bin"), Some("my-bin"), false, "src/bin/my-bin.rs");
        assert_eq!(bin, Some(CargoTarget::Bin("my-bin".to_owned())));
        let main = cargo_target(Some("my_pkg"), Some("my-pkg"), false, "src/main.rs");
        assert_eq!(main, Some(CargoTarget::Bin("my-pkg".to_owned())));
        let test = cargo_target(Some("it_one"), None, true, "crates/my-pkg/tests/it-one.rs");
        assert_eq!(test, Some(CargoTarget::Test("it-one".to_owned())));
        let dir = cargo_target(Some("suite"), None, true, "tests/suite/codec.rs");
        assert_eq!(dir, Some(CargoTarget::Test("suite".to_owned())));
        let windows = cargo_target(Some("suite"), None, true, "tests\\suite\\main.rs");
        assert_eq!(windows, Some(CargoTarget::Test("suite".to_owned())));
        let bench = cargo_target(Some("speed"), None, true, "benches/speed.rs");
        assert_eq!(bench, Some(CargoTarget::Bench("speed".to_owned())));
        // Cargo sets `CARGO_BIN_NAME` for an example too.
        let example = cargo_target(Some("demo"), Some("demo"), false, "examples/demo.rs");
        assert_eq!(example, Some(CargoTarget::Example("demo".to_owned())));
    }

    #[test]
    fn a_custom_test_name_is_matched_whether_it_has_hyphens_or_underscores() {
        // `[[test]] name = "custom-dupe" path = "tests/custom_path.rs"`: the crate name is
        // `custom_dupe`, and only cargo's glob names the target without reading the manifest.
        let custom = cargo_target(Some("custom_dupe"), None, true, "tests/custom_path.rs");
        assert_eq!(custom, Some(CargoTarget::Test("'custom?dupe'".to_owned())));
        let plain = cargo_target(Some("custom"), None, true, "tests/it.rs");
        assert_eq!(plain, Some(CargoTarget::Test("custom".to_owned())));
    }

    #[test]
    fn leaves_the_target_out_when_it_cant_be_named_for_certain() {
        // `[[example]] path = "src/custom_example.rs"` could as well be a `[[bin]]` there.
        let custom_path = cargo_target(
            Some("x"),
            Some("custom-example"),
            false,
            "src/custom_example.rs",
        );
        assert_eq!(custom_path, None);
        // Neither `tests/` nor `benches/`, or no cargo at all.
        assert_eq!(cargo_target(Some("it"), None, true, "src/it.rs"), None);
        assert_eq!(cargo_target(None, None, true, "tests/it.rs"), None);
    }

    #[test]
    fn the_replay_command_runs_one_target_and_one_exact_name() {
        let target = CargoTarget::Test("it-one".to_owned());
        assert_eq!(
            cargo_test_command(Some("my-pkg"), Some(&target), "codec::round_trip"),
            "cargo test -p my-pkg --test it-one codec::round_trip -- --exact"
        );
        let example = CargoTarget::Example("demo".to_owned());
        assert_eq!(
            cargo_test_command(Some("my-pkg"), Some(&example), "round_trip"),
            "cargo test -p my-pkg --example demo round_trip -- --exact"
        );
    }

    #[test]
    fn with_no_target_the_command_still_reaches_examples_and_benches() {
        assert_eq!(
            cargo_test_command(Some("my-pkg"), None, "round_trip"),
            "cargo test -p my-pkg --all-targets round_trip -- --exact"
        );
    }
}
