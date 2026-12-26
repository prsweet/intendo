//! What a project of a common kind is started with, if the user did not say.

use std::path::Path;

/// `None` if nothing here tells.
pub fn guess(root: &Path) -> Option<String> {
    let has = |name: &str| root.join(name).is_file();
    let read = |name: &str| std::fs::read_to_string(root.join(name)).ok();

    if let Some(package) = read("package.json")
        && let Ok(package) = serde_json::from_str::<serde_json::Value>(&package)
    {
        let mut scripts = ["dev", "start"].into_iter();
        let script = scripts.find(|script| package["scripts"][script].is_string());
        if let Some(script) = script {
            let runner = if has("pnpm-lock.yaml") {
                "pnpm"
            } else if has("yarn.lock") {
                "yarn"
            } else if has("bun.lock") || has("bun.lockb") {
                "bun"
            } else {
                "npm"
            };
            return Some(format!("{runner} run {script}"));
        }
    }
    if let Some(makefile) = read("Makefile") {
        let mut targets = ["run", "dev"].into_iter();
        let target = targets.find(|target| {
            let mut lines = makefile.lines();
            lines.any(|line| line.starts_with(&format!("{target}:")))
        });
        if let Some(target) = target {
            return Some(format!("make {target}"));
        }
    }
    let known = [
        ("Cargo.toml", "cargo run"),
        ("Package.swift", "swift run"),
        ("go.mod", "go run ."),
        ("manage.py", "python3 manage.py runserver"),
        ("bin/rails", "bin/rails server"),
        ("pubspec.yaml", "flutter run"),
        ("main.py", "python3 main.py"),
        ("app.py", "python3 app.py"),
    ];
    let known = known.into_iter().find(|(file, _)| has(file));
    known.map(|(_, command)| command.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_started_as_its_files_say() {
        let guess_for = |files: &[(&str, &str)]| {
            let root = tempfile::tempdir().unwrap();
            for (name, contents) in files {
                std::fs::write(root.path().join(name), contents).unwrap();
            }
            guess(root.path())
        };
        let package = r#"{ "scripts": { "build": "x", "start": "y" } }"#;
        assert_eq!(
            guess_for(&[("package.json", package), ("yarn.lock", "")]).as_deref(),
            Some("yarn run start")
        );
        // One that only has its tools from there.
        let tools = ("package.json", r#"{ "scripts": { "lint": "x" } }"#);
        assert_eq!(
            guess_for(&[tools, ("Cargo.toml", "")]).as_deref(),
            Some("cargo run")
        );
        let makefile = ("Makefile", "build:\n\tx\nrun: build\n\ty\n");
        assert_eq!(
            guess_for(&[makefile, ("go.mod", "")]).as_deref(),
            Some("make run")
        );
        assert_eq!(guess_for(&[("README.md", "")]), None);
    }
}
