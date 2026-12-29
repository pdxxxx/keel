use crate::{config, init, paths, rules};
use serde::Serialize;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Default, Serialize)]
pub(crate) struct Health {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<crate::hook::Status>,
}

pub(crate) fn check_from(root: &Path, start: &Path) -> Health {
    let mut report = Health::default();
    report.hooks = crate::hook::diagnose(root, &mut report.errors, &mut report.warnings);
    for directory in paths::orphan_keel(start) {
        report.warnings.push(format!(
            "Orphan .keel directory (no config.yaml): {}. Review its contents and move or archive it only if it is not needed, or explicitly initialize its project.",
            paths::display(&directory),
        ));
    }
    for dir in [".keel", ".keel/rules", ".keel/tasks"] {
        if !root.join(dir).is_dir() {
            report.errors.push(format!("Missing directory: {dir}"));
        }
    }
    if !root.join(".keel/rules/index.md").is_file() {
        report
            .errors
            .push("Missing file: .keel/rules/index.md".into());
    }
    match config::inspect(root) {
        Ok((config, errors)) => {
            if errors.is_empty() {
                if !config.contracts.is_empty()
                    || config.gates.iter().any(|gate| !gate.paths.is_empty())
                {
                    match rules::working_files(root) {
                        Ok(files) => {
                            let patterns = config
                                .gates
                                .iter()
                                .map(|g| ("Gate", &g.name, &g.paths))
                                .chain(
                                    config
                                        .contracts
                                        .iter()
                                        .map(|c| ("Contract", &c.name, &c.changes)),
                                );
                            for (kind, name, patterns) in patterns {
                                for pattern in patterns {
                                    match rules::matches_paths(std::slice::from_ref(pattern), &files) {
                                    Ok(false) => report.warnings.push(format!("{kind} {name}: `{pattern}` matches no repository files.")),
                                    Err(error) => report.errors.push(error.to_string()),
                                    _ => {}
                                }
                                }
                            }
                        }
                        Err(error) => report.errors.push(error.to_string()),
                    }
                }
                report
                    .warnings
                    .extend(crate::repos::missing_link_warnings(root, &config.repos));
            }
            report.errors.extend(errors);
        }
        Err(err) => report.errors.push(format!(".keel/config.yaml: {err}")),
    }
    if config::local_present(root).unwrap_or(false)
        && Command::new("git")
            .current_dir(root)
            .args(["check-ignore", "-q", "--", config::LOCAL_PATH])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.code() == Some(1))
    {
        report.warnings.push("Local configuration is not ignored; add .keel/config.local.yaml to .gitignore to keep its settings private.".into());
    }
    let mut needs_guide = false;
    for (file, required) in [("AGENTS.md", true), ("CLAUDE.md", false)] {
        let path = root.join(file);
        if !required && !path.is_file() {
            continue;
        }
        match fs::read_to_string(path) {
            Ok(text) => match init::managed_range(&text, file, !required) {
                Ok(None) if required => report
                    .errors
                    .push(format!("{file}: missing Keel managed block")),
                Err(err) => report.errors.push(format!("{file}: {err}")),
                Ok(Some(range)) => {
                    needs_guide |= text[range].lines().any(|line| line.trim() == "@keel.md");
                }
                _ => (),
            },
            Err(err) => report.errors.push(format!("{file}: {err}")),
        }
    }
    if needs_guide {
        let file = init::GUIDE;
        let path = root.join(file);
        let result = crate::paths::check_write(root, &path)
            .and_then(|()| Ok(std::fs::read_to_string(path)?))
            .and_then(|text| init::managed_range(&text, file, false));
        match result {
            Ok(Some(_)) => (),
            Ok(None) => report
                .errors
                .push(format!("{file}: missing Keel managed block")),
            Err(error) => report.errors.push(format!("{file}: {error}")),
        }
    }
    if !Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success())
    {
        report.errors.push("git is unavailable on PATH".into());
    }
    match rules::check(root, true) {
        Ok(check) => {
            let message = |issue: rules::Issue| format!("{}: {}", issue.file, issue.message);
            report.errors.extend(check.issues.into_iter().map(message));
            report
                .warnings
                .extend(check.warnings.into_iter().flatten().map(message));
        }
        Err(err) => report.errors.push(format!(".keel/rules: {err}")),
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_warns_about_unignored_local_config_in_git() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert!(Command::new("git").current_dir(root).args(["init", "-q"])
            .status().unwrap().success());
        fs::create_dir(root.join(".keel")).unwrap();
        fs::write(root.join(".keel/config.yaml"), "version: 1").unwrap();
        fs::write(root.join(config::LOCAL_PATH), "verify: {jobs: 1}").unwrap();
        assert!(check_from(root, root).warnings.iter().any(|warning| warning.contains("Local configuration is not ignored")));
        fs::write(root.join(".gitignore"), "/.keel/config.local.yaml\n").unwrap();
        assert!(!check_from(root, root).warnings.iter().any(|warning| warning.contains("Local configuration is not ignored")));
    }

    #[test]
    fn doctor_reports_an_orphan_marker_without_removing_it() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        let nested = root.join("nested");
        let orphan = nested.join(".keel");
        fs::create_dir_all(&orphan).unwrap();

        let report = check_from(&root, &nested);

        assert!(report.warnings.iter().any(|warning| {
            warning.contains("Orphan .keel directory") && warning.contains(&paths::display(&orphan))
        }));
        assert!(orphan.is_dir());
    }
}
