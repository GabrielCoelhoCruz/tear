//! The `cargo test` command that replays one failing Rust test: its package, the one target it was
//! compiled in, and its exact name. Finding the target reads the manifest and the file system,
//! which this crate doesn't do: the environment reads them (`tear-pbt`'s `StdEnv`) and
//! [`resolve_cargo_target`] decides, following cargo's own target rules.

/// What kind of cargo target a test was compiled in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Lib,
    Bin,
    Test,
    Bench,
    Example,
}

/// The one cargo target a test was compiled in, with its name as `cargo test` takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoTarget {
    pub kind: TargetKind,
    pub name: String,
}

/// A target the manifest declares: `[lib]`, `[[bin]]`, `[[test]]`, `[[bench]]` or
/// `[[example]]`, with its `name` and `path` as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredTarget {
    pub kind: TargetKind,
    pub name: Option<String>,
    pub path: Option<String>,
}

/// What a test knows about how to replay itself: its package, its exact name, and the file it
/// was declared in, if it knows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoReplay {
    pub package: Option<String>,
    pub name: String,
    pub file: Option<String>,
}

impl CargoReplay {
    /// `cargo test [-p <package>] [<target>] <name> -- --exact`: builds as little as the package
    /// and target allow, and runs only the test named exactly `name`. Without a target cargo
    /// runs the package's lib, bins and tests, but no example or bench.
    pub fn command(&self, target: Option<&CargoTarget>) -> String {
        let mut cmd = String::from("cargo test");
        if let Some(package) = &self.package {
            cmd.push_str(&format!(" -p {package}"));
        }
        if let Some(t) = target {
            match t.kind {
                TargetKind::Lib => cmd.push_str(" --lib"),
                TargetKind::Bin => cmd.push_str(&format!(" --bin {}", t.name)),
                TargetKind::Test => cmd.push_str(&format!(" --test {}", t.name)),
                TargetKind::Bench => cmd.push_str(&format!(" --bench {}", t.name)),
                TargetKind::Example => cmd.push_str(&format!(" --example {}", t.name)),
            }
        }
        cmd.push_str(&format!(" {} -- --exact", self.name));
        cmd
    }
}

/// The target that compiles `file`, a path relative to the package root, or `None` when that
/// isn't certain.
///
/// The candidates are the manifest's `declared` targets and the targets cargo discovers on its
/// own (`src/lib.rs`, `src/main.rs`, `src/bin/`, `tests/`, `benches/`, `examples/`), which exist
/// only if their root file does (`exists`, relative to the package root). A target owns its
/// root file and the module directory beside it; the closest owner wins, and a tie (a module
/// both `src/lib.rs` and `src/main.rs` could declare) is `None`. `exe_crate`, the running test
/// binary's crate name, must match the winner's, so a helper file shared by several targets
/// isn't taken for one of them.
pub fn resolve_cargo_target(
    package: &str,
    declared: &[DeclaredTarget],
    file: &str,
    exe_crate: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Option<CargoTarget> {
    let file = normalize(file);
    let mut candidates: Vec<(CargoTarget, String)> = Vec::new();
    for d in declared {
        for root in declared_roots(d, package) {
            if let Some(name) = declared_name(d, package, &root) {
                candidates.push((CargoTarget { kind: d.kind, name }, root));
            }
        }
    }
    for (target, root) in auto_targets(package, &file) {
        // Cargo discovers no target whose file or kind and name a declared one already uses.
        let replaced = candidates
            .iter()
            .any(|(t, r)| *r == root || (t.kind == target.kind && t.name == target.name));
        if !replaced && exists(&root) {
            candidates.push((target, root));
        }
    }

    let mut best: Option<(usize, &CargoTarget)> = None;
    let mut tied = false;
    for (target, root) in &candidates {
        let Some(score) = ownership(root, &file) else {
            continue;
        };
        match best {
            Some((s, t)) if s == score && t != target => tied = true,
            Some((s, _)) if s >= score => {}
            _ => {
                best = Some((score, target));
                tied = false;
            }
        }
    }
    let (_, target) = best.filter(|_| !tied)?;
    if let Some(exe) = exe_crate {
        if crate_name(target, declared, package) != exe {
            return None;
        }
    }
    Some(target.clone())
}

fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./").unwrap_or(&path).to_owned()
}

/// How closely `root`'s target owns `file`: `usize::MAX` for the root itself, otherwise the
/// length of the module directory that contains it.
fn ownership(root: &str, file: &str) -> Option<usize> {
    if root == file {
        return Some(usize::MAX);
    }
    let dir = match root.rsplit_once('/') {
        Some((parent, "main.rs" | "lib.rs" | "mod.rs")) => parent,
        Some(_) | None if root.ends_with(".rs") => &root[..root.len() - 3],
        _ => return None,
    };
    file.strip_prefix(dir)
        .filter(|rest| rest.starts_with('/'))
        .map(|_| dir.len())
}

/// The kind's directory and the path cargo assumes for a declared target with no `path`.
fn default_dir(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Lib => "src",
        TargetKind::Bin => "src/bin",
        TargetKind::Test => "tests",
        TargetKind::Bench => "benches",
        TargetKind::Example => "examples",
    }
}

fn declared_roots(d: &DeclaredTarget, package: &str) -> Vec<String> {
    if let Some(path) = &d.path {
        return vec![normalize(path)];
    }
    match (d.kind, d.name.as_deref()) {
        (TargetKind::Lib, _) => vec!["src/lib.rs".to_owned()],
        (_, None) => Vec::new(),
        (kind, Some(name)) => {
            let dir = default_dir(kind);
            let mut roots = vec![format!("{dir}/{name}.rs"), format!("{dir}/{name}/main.rs")];
            if kind == TargetKind::Bin && name == package {
                roots.push("src/main.rs".to_owned());
            }
            roots
        }
    }
}

/// A declared target's name: as written, or as cargo infers it from the path.
fn declared_name(d: &DeclaredTarget, package: &str, root: &str) -> Option<String> {
    if let Some(name) = &d.name {
        return Some(name.clone());
    }
    if d.kind == TargetKind::Lib {
        return Some(package.replace('-', "_"));
    }
    let (parent, last) = root.rsplit_once('/').unwrap_or(("", root));
    if last == "main.rs" {
        return parent.rsplit('/').next().map(str::to_owned);
    }
    last.strip_suffix(".rs").map(str::to_owned)
}

/// The target cargo would discover for `file` on its own, if any, with its root file.
fn auto_targets(package: &str, file: &str) -> Vec<(CargoTarget, String)> {
    let parts: Vec<&str> = file.split('/').collect();
    let target = |kind, name: &str| CargoTarget {
        kind,
        name: name.to_owned(),
    };
    let mut found = Vec::new();
    match parts.as_slice() {
        ["src", "bin", entry, rest @ ..] => {
            let (name, root) = entry_root("src/bin", entry, rest.is_empty());
            found.push((target(TargetKind::Bin, name), root));
        }
        ["src", ..] => {
            found.push((
                target(TargetKind::Lib, &package.replace('-', "_")),
                "src/lib.rs".to_owned(),
            ));
            found.push((target(TargetKind::Bin, package), "src/main.rs".to_owned()));
        }
        [dir @ ("tests" | "benches" | "examples"), entry, rest @ ..] => {
            let kind = match *dir {
                "tests" => TargetKind::Test,
                "benches" => TargetKind::Bench,
                _ => TargetKind::Example,
            };
            let (name, root) = entry_root(dir, entry, rest.is_empty());
            found.push((target(kind, name), root));
        }
        _ => {}
    }
    found
}

/// `<dir>/<name>.rs` when `entry` is the file itself, otherwise `<dir>/<name>/main.rs`.
fn entry_root<'a>(dir: &str, entry: &'a str, is_file: bool) -> (&'a str, String) {
    match entry.strip_suffix(".rs") {
        Some(name) if is_file => (name, format!("{dir}/{entry}")),
        _ => (entry, format!("{dir}/{entry}/main.rs")),
    }
}

/// The name rustc gives the target's crate, as a test binary's file name shows it.
fn crate_name(target: &CargoTarget, declared: &[DeclaredTarget], package: &str) -> String {
    let name = if target.kind == TargetKind::Lib {
        declared
            .iter()
            .find(|d| d.kind == TargetKind::Lib)
            .and_then(|d| d.name.clone())
            .unwrap_or_else(|| package.to_owned())
    } else {
        target.name.clone()
    };
    name.replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(kind: TargetKind, name: &str, path: &str) -> DeclaredTarget {
        DeclaredTarget {
            kind,
            name: Some(name.to_owned()),
            path: Some(path.to_owned()),
        }
    }

    fn target(kind: TargetKind, name: &str) -> Option<CargoTarget> {
        Some(CargoTarget {
            kind,
            name: name.to_owned(),
        })
    }

    /// `my-pkg` with a lib, a main bin, a hyphenated bin, a hyphenated test, a test directory,
    /// a bench and an example on disk.
    fn on_disk(path: &str) -> bool {
        [
            "src/lib.rs",
            "src/main.rs",
            "src/bin/tool-x.rs",
            "tests/it-one.rs",
            "tests/suite/main.rs",
            "benches/speed.rs",
            "examples/demo.rs",
        ]
        .contains(&path)
    }

    fn resolve(declared: &[DeclaredTarget], file: &str, exe: &str) -> Option<CargoTarget> {
        resolve_cargo_target("my-pkg", declared, file, Some(exe), on_disk)
    }

    #[test]
    fn a_file_cargo_discovers_names_its_own_target() {
        assert_eq!(
            resolve(&[], "src/lib.rs", "my_pkg"),
            target(TargetKind::Lib, "my_pkg")
        );
        assert_eq!(
            resolve(&[], "src/main.rs", "my_pkg"),
            target(TargetKind::Bin, "my-pkg")
        );
        assert_eq!(
            resolve(&[], "src/bin/tool-x.rs", "tool_x"),
            target(TargetKind::Bin, "tool-x")
        );
        assert_eq!(
            resolve(&[], "tests/it-one.rs", "it_one"),
            target(TargetKind::Test, "it-one")
        );
        // A module of `tests/suite/main.rs`, and the same path written on Windows.
        assert_eq!(
            resolve(&[], "tests/suite/codec.rs", "suite"),
            target(TargetKind::Test, "suite")
        );
        assert_eq!(
            resolve(&[], "tests\\suite\\codec.rs", "suite"),
            target(TargetKind::Test, "suite")
        );
        assert_eq!(
            resolve(&[], "benches/speed.rs", "speed"),
            target(TargetKind::Bench, "speed")
        );
        assert_eq!(
            resolve(&[], "examples/demo.rs", "demo"),
            target(TargetKind::Example, "demo")
        );
    }

    #[test]
    fn a_declared_path_names_its_target_exactly() {
        // Three test targets whose crate names collide: only the path tells them apart.
        let dupes = [
            declared(TargetKind::Test, "custom-dupe", "tests/dupe_hyphen.rs"),
            declared(TargetKind::Test, "custom_dupe", "tests/dupe_underscore.rs"),
            declared(TargetKind::Test, "customxdupe", "tests/dupe_x.rs"),
        ];
        assert_eq!(
            resolve(&dupes, "tests/dupe_underscore.rs", "custom_dupe"),
            target(TargetKind::Test, "custom_dupe")
        );
        // A name and path that swap the hyphen and the underscore.
        let swapped = [declared(
            TargetKind::Test,
            "custom_dupe",
            "tests/custom-dupe.rs",
        )];
        assert_eq!(
            resolve(&swapped, "tests/custom-dupe.rs", "custom_dupe"),
            target(TargetKind::Test, "custom_dupe")
        );
        // A bin and an example at custom paths inside `src/`, which the lib doesn't own.
        let custom = [
            declared(TargetKind::Bin, "custom-bin", "src/custom_bin.rs"),
            declared(
                TargetKind::Example,
                "custom-example",
                "src/custom_example.rs",
            ),
        ];
        assert_eq!(
            resolve(&custom, "src/custom_bin.rs", "custom_bin"),
            target(TargetKind::Bin, "custom-bin")
        );
        assert_eq!(
            resolve(&custom, "src/custom_example/helpers.rs", "custom_example"),
            target(TargetKind::Example, "custom-example")
        );
        // The declared `custom-dupe` uses `tests/custom_path.rs`, so cargo discovers no
        // `custom_path` test there.
        let at_auto_path = [declared(
            TargetKind::Test,
            "custom-dupe",
            "tests/custom_path.rs",
        )];
        let has_custom_path = |p: &str| p == "tests/custom_path.rs";
        assert_eq!(
            resolve_cargo_target(
                "my-pkg",
                &at_auto_path,
                "tests/custom_path.rs",
                Some("custom_dupe"),
                has_custom_path
            ),
            target(TargetKind::Test, "custom-dupe")
        );
        // A `[[test]]` with a name but no path lives where cargo puts it.
        let named = [DeclaredTarget {
            kind: TargetKind::Test,
            name: Some("it-one".to_owned()),
            path: None,
        }];
        assert_eq!(
            resolve(&named, "tests/it-one.rs", "it_one"),
            target(TargetKind::Test, "it-one")
        );
    }

    #[test]
    fn an_uncertain_target_is_left_out() {
        // A module both `src/lib.rs` and `src/main.rs` could declare.
        assert_eq!(resolve(&[], "src/codec.rs", "my_pkg"), None);
        // `tests/common/mod.rs` is a helper the running binary `it_one` shares, not a target.
        assert_eq!(resolve(&[], "tests/common/mod.rs", "it_one"), None);
        // A file no target owns.
        assert_eq!(resolve(&[], "build.rs", "my_pkg"), None);
    }

    #[test]
    fn a_module_of_the_lib_alone_belongs_to_the_lib() {
        let lib_only = |p: &str| p == "src/lib.rs";
        assert_eq!(
            resolve_cargo_target("my-pkg", &[], "src/codec.rs", Some("my_pkg"), lib_only),
            target(TargetKind::Lib, "my_pkg")
        );
    }

    #[test]
    fn the_replay_command_names_the_package_the_target_and_the_exact_test() {
        let replay = CargoReplay {
            package: Some("my-pkg".to_owned()),
            name: "codec::round_trip".to_owned(),
            file: None,
        };
        assert_eq!(
            replay.command(target(TargetKind::Test, "it-one").as_ref()),
            "cargo test -p my-pkg --test it-one codec::round_trip -- --exact"
        );
        assert_eq!(
            replay.command(target(TargetKind::Example, "demo").as_ref()),
            "cargo test -p my-pkg --example demo codec::round_trip -- --exact"
        );
        // An unknown target selects none, never every target.
        assert_eq!(
            replay.command(None),
            "cargo test -p my-pkg codec::round_trip -- --exact"
        );
    }
}
