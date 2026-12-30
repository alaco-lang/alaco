//! Workspace discovery and member validation.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use miette::Result;

use crate::manifest::{Manifest, WorkspaceConfig};

pub fn discover(start: &Path) -> Result<Option<(PathBuf, Manifest)>> {
    let directory = if start.is_dir() {
        start
    } else {
        start
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    };
    let mut directory = directory.canonicalize().map_err(|error| {
        crate::aco_error!(
            10022,
            "cannot resolve package directory '{}': {error}",
            directory.display()
        )
    })?;
    loop {
        let manifest_path = directory.join("Alaco.toml");
        if manifest_path.is_file() {
            let manifest = Manifest::parse(
                &std::fs::read_to_string(&manifest_path).map_err(|error| {
                    crate::aco_error!(
                        10032,
                        "cannot read workspace manifest '{}': {error}",
                        manifest_path.display()
                    )
                })?,
                &manifest_path,
            )?;
            if manifest.workspace.is_some() {
                return Ok(Some((directory, manifest)));
            }
        }
        let Some(parent) = directory.parent() else {
            return Ok(None);
        };
        directory = parent.to_path_buf();
    }
}

pub fn members(root: &Path, workspace: &WorkspaceConfig) -> Result<Vec<(PathBuf, Manifest)>> {
    let canonical_root = root.canonicalize().map_err(|error| {
        crate::aco_error!(
            10052,
            "cannot resolve workspace root '{}': {error}",
            root.display()
        )
    })?;
    let mut paths = BTreeSet::new();
    for pattern in &workspace.members {
        if let Some(prefix) = pattern.strip_suffix("/*") {
            let parent = root.join(prefix);
            if !parent.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(&parent).map_err(|error| {
                crate::aco_error!(
                    10065,
                    "cannot enumerate workspace member directory '{}': {error}",
                    parent.display()
                )
            })? {
                let entry = entry.map_err(|error| {
                    crate::aco_error!(10071, "cannot read workspace member: {error}")
                })?;
                if entry.path().join("Alaco.toml").is_file() {
                    paths.insert(entry.path());
                }
            }
        } else {
            paths.insert(root.join(pattern));
        }
    }
    let mut names = BTreeSet::new();
    let mut result = Vec::new();
    for path in paths {
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        if workspace.exclude.iter().any(|pattern| {
            pattern
                .strip_suffix("/*")
                .map_or(pattern == &relative, |prefix| {
                    relative
                        .strip_prefix(prefix)
                        .is_some_and(|tail| tail.starts_with('/') && !tail[1..].contains('/'))
                })
        }) {
            continue;
        }
        let canonical = path.canonicalize().map_err(|error| {
            crate::aco_error!(
                10100,
                "workspace member '{}' does not exist: {error}",
                path.display()
            )
        })?;
        if !canonical.starts_with(&canonical_root) {
            return Err(crate::aco_error!(
                10106,
                "workspace member '{}' escapes the workspace root",
                path.display()
            ));
        }
        let manifest_path = canonical.join("Alaco.toml");
        let manifest = Manifest::load(&manifest_path)?;
        if !names.insert(manifest.name.clone()) {
            return Err(crate::aco_error!(
                10114,
                "workspace contains duplicate package name '{}'",
                manifest.name
            ));
        }
        result.push((canonical, manifest));
    }
    result.sort_by(|left, right| left.1.name.cmp(&right.1.name));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::members;
    use crate::manifest::WorkspaceConfig;
    use std::fs;

    #[test]
    fn workspace_members_expand_simple_wildcards_and_reject_escape() {
        let root = std::env::temp_dir().join(format!("alaco-workspace-{}", std::process::id()));
        for name in ["alpha", "beta"] {
            let member = root.join("packages").join(name);
            fs::create_dir_all(&member).unwrap();
            fs::write(
                member.join("Alaco.toml"),
                format!("[package]\nname='{name}'\nversion='1.0.0'\n"),
            )
            .unwrap();
        }
        let config = WorkspaceConfig {
            members: vec!["packages/*".into()],
            exclude: Vec::new(),
            default_members: Vec::new(),
            resolver: "2".into(),
            dependencies: Default::default(),
        };
        let result = members(&root, &config).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].1.name, "alpha");
        fs::remove_dir_all(root).unwrap();
    }
}
