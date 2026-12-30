//! Deterministic lockfile generation for Git, path, and registry package sources.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use miette::Result;

use crate::manifest::{DependencySpec, Manifest};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LockedPackage {
    id: String,
    name: String,
    version: String,
    source: String,
    revision: String,
    checksum: String,
    dependencies: Vec<String>,
}

pub fn write_for_current_package(check_only: bool) -> Result<ExitCode> {
    if !check_only && std::env::var_os("ALACO_LOCKED").is_some() {
        return Err(crate::aco_error!(
            60026,
            "locked mode forbids rewriting Alaco.lock"
        ));
    }
    let current = std::env::current_dir()
        .map_err(|error| crate::aco_error!(60031, "cannot determine current directory: {error}"))?;
    let (root, manifest) = if let Some((workspace_root, workspace_manifest)) =
        crate::pkg::workspace::discover(&current)?
    {
        (workspace_root, workspace_manifest)
    } else {
        let manifest = Manifest::load(&current.join("Alaco.toml"))?;
        (current, manifest)
    };
    let packages = resolve_workspace_graph(&root, &manifest)?;
    let manifest_hash = workspace_manifest_hash(&root, &manifest)?;
    let contents = render_lockfile(&packages, &manifest_hash);
    let destination = root.join("Alaco.lock");
    if check_only {
        let existing = std::fs::read_to_string(&destination).map_err(|error| {
            crate::aco_error!(
                60046,
                "cannot read '{}': {error}; run `alaco pkg lock`",
                destination.display()
            )
        })?;
        if existing != contents {
            eprintln!("  Alaco.lock is out of date; run `alaco pkg lock` to refresh it");
            return Ok(ExitCode::FAILURE);
        }
        println!("  Alaco.lock is up to date");
        return Ok(ExitCode::SUCCESS);
    }
    let temporary = root.join(format!(".Alaco.lock.{}.tmp", std::process::id()));
    std::fs::write(&temporary, contents)
        .map_err(|error| crate::aco_error!(60060, "cannot write temporary lockfile: {error}"))?;
    if let Err(error) = std::fs::rename(&temporary, &destination) {
        let _ = std::fs::remove_file(&temporary);
        return Err(crate::aco_error!(
            60063,
            "cannot replace '{}': {error}",
            destination.display()
        ));
    }
    println!(
        "  Locked {} package(s) in {}",
        packages.len(),
        destination.display()
    );
    Ok(ExitCode::SUCCESS)
}

pub fn verify_if_present(root: &Path, manifest: &Manifest) -> Result<()> {
    let (lock_root, lock_manifest) = if let Some((workspace_root, workspace_manifest)) =
        crate::pkg::workspace::discover(root)?
    {
        (workspace_root, workspace_manifest)
    } else {
        (root.to_path_buf(), manifest.clone())
    };
    let path = lock_root.join("Alaco.lock");
    if !path.is_file() {
        if std::env::var_os("ALACO_LOCKED").is_some() {
            return Err(crate::aco_error!(
                60087,
                "locked mode requires an existing Alaco.lock; run `alaco pkg lock` first"
            ));
        }
        return Ok(());
    }
    let existing = std::fs::read_to_string(&path)
        .map_err(|error| crate::aco_error!(60094, "cannot read '{}': {error}", path.display()))?;
    let manifest_hash = workspace_manifest_hash(&lock_root, &lock_manifest)?;
    let expected = render_lockfile(
        &resolve_workspace_graph(&lock_root, &lock_manifest)?,
        &manifest_hash,
    );
    if existing != expected {
        return Err(crate::aco_error!(
            60101,
            "Alaco.lock does not match Alaco.toml or the installed dependency revisions/checksums; run `alaco pkg lock`"
        ));
    }
    Ok(())
}

fn resolve_workspace_graph(root: &Path, manifest: &Manifest) -> Result<Vec<LockedPackage>> {
    let mut packages = BTreeMap::<String, LockedPackage>::new();
    let mut visiting = HashSet::<PathBuf>::new();
    visit_package(root, root, manifest, &mut packages, &mut visiting)?;
    if let Some(workspace) = &manifest.workspace {
        for (member_root, member_manifest) in crate::pkg::workspace::members(root, workspace)? {
            visit_package(
                root,
                &member_root,
                &member_manifest,
                &mut packages,
                &mut visiting,
            )?;
        }
    }
    Ok(packages.into_values().collect())
}

#[cfg(test)]
fn resolve_graph(root: &Path, manifest: &Manifest) -> Result<Vec<LockedPackage>> {
    let mut packages = BTreeMap::<String, LockedPackage>::new();
    let mut visiting = HashSet::<PathBuf>::new();
    visit_package(root, root, manifest, &mut packages, &mut visiting)?;
    Ok(packages.into_values().collect())
}

fn visit_package(
    workspace_root: &Path,
    package_root: &Path,
    manifest: &Manifest,
    packages: &mut BTreeMap<String, LockedPackage>,
    visiting: &mut HashSet<PathBuf>,
) -> Result<()> {
    let canonical = package_root.canonicalize().map_err(|error| {
        crate::aco_error!(
            60142,
            "cannot resolve package directory '{}': {error}",
            package_root.display()
        )
    })?;
    if !visiting.insert(canonical.clone()) {
        return Err(crate::aco_error!(
            60148,
            "cyclic package dependency detected while locking '{}'",
            package_root.display()
        ));
    }

    for (dependency_name, spec) in &manifest.effective_all_dependencies() {
        let dependency_root = dependency_directory(package_root, dependency_name, spec)?;
        let dependency_manifest_path = dependency_root.join("Alaco.toml");
        let dependency_manifest = Manifest::load(&dependency_manifest_path)?;
        if dependency_manifest.name.replace('-', "_") != dependency_name.replace('-', "_") {
            return Err(crate::aco_error!(
                60159,
                "dependency key '{dependency_name}' points to package '{}'; names must match after hyphen normalization",
                dependency_manifest.name
            ));
        }
        if let Some(requirement) = &spec.version {
            let requirement = semver::VersionReq::parse(requirement).map_err(|error| {
                crate::aco_error!(
                    60166,
                    "invalid version requirement for '{dependency_name}': {error}"
                )
            })?;
            let version =
                semver::Version::parse(&dependency_manifest.version).map_err(|error| {
                    crate::aco_error!(
                        60170,
                        "installed dependency '{dependency_name}' has invalid version: {error}"
                    )
                })?;
            if !requirement.matches(&version) {
                return Err(crate::aco_error!(
                    60175,
                    "installed dependency '{dependency_name}' is v{}, which does not satisfy '{requirement}'",
                    dependency_manifest.version
                ));
            }
        }
        let (source, revision, checksum) = match spec {
            DependencySpec {
                git: Some(url),
                rev,
                ..
            } => {
                let revision = rev
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        crate::aco_error!(60191,
                            "Git dependency '{}' has no pinned revision; run `alaco pkg update {dependency_name}` again",
                            dependency_name
                        )
                    })?;
                let actual = git_revision(&dependency_root)?;
                if actual != revision {
                    return Err(crate::aco_error!(
                        60198,
                        "Git dependency '{}' is checked out at {}, but Alaco.toml pins {}; reinstall it before locking",
                        dependency_name,
                        actual,
                        revision
                    ));
                }
                (format!("git+{url}"), revision.to_owned(), String::new())
            }
            DependencySpec {
                path: Some(path), ..
            } => {
                let display = dependency_root
                    .strip_prefix(workspace_root)
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|_| PathBuf::from(path));
                (
                    format!("path+{}", display.to_string_lossy()),
                    String::new(),
                    String::new(),
                )
            }
            DependencySpec {
                registry, version, ..
            } if registry.is_some() || version.is_some() => {
                crate::pkg::registry::verify_installed_integrity(&dependency_root)?;
                let metadata_path = dependency_root.join(".alaco-source.json");
                let metadata: serde_json::Value = serde_json::from_slice(
                    &std::fs::read(&metadata_path).map_err(|error| {
                        crate::aco_error!(60227, "registry dependency '{}' is missing source metadata: {error}", dependency_name)
                    })?,
                )
                .map_err(|error| crate::aco_error!(60230, "invalid source metadata for registry dependency '{dependency_name}': {error}"))?;
                let registry_url = metadata.get("url").and_then(serde_json::Value::as_str)
                    .ok_or_else(|| crate::aco_error!(60232, "registry dependency '{dependency_name}' has no registry URL in its source metadata"))?;
                let checksum = metadata
                    .get("sha256")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        crate::aco_error!(
                            60237,
                            "registry dependency '{dependency_name}' has no archive checksum"
                        )
                    })?;
                (
                    format!("registry+{registry_url}"),
                    String::new(),
                    checksum.to_owned(),
                )
            }
            _ => {
                return Err(crate::aco_error!(
                    60248,
                    "dependency '{}' uses a version requirement, but no Alaco package registry is configured; use a Git or path dependency",
                    dependency_name
                ));
            }
        };

        let nested_names = dependency_manifest
            .effective_all_dependencies()
            .iter()
            .map(|(nested_name, nested_spec)| {
                dependency_identity(workspace_root, &dependency_root, nested_name, nested_spec)
            })
            .collect::<Result<Vec<_>>>()?;
        let key = format!(
            "{}@{}#{}{}",
            dependency_manifest.name,
            dependency_manifest.version,
            source,
            if revision.is_empty() {
                String::new()
            } else {
                format!("@{revision}")
            }
        );
        packages
            .entry(key.clone())
            .or_insert_with(|| LockedPackage {
                id: key,
                name: dependency_manifest.name.clone(),
                version: dependency_manifest.version.clone(),
                source,
                revision,
                checksum,
                dependencies: nested_names,
            });
        visit_package(
            workspace_root,
            &dependency_root,
            &dependency_manifest,
            packages,
            visiting,
        )?;
    }
    visiting.remove(&canonical);
    Ok(())
}

fn dependency_identity(
    workspace_root: &Path,
    package_root: &Path,
    name: &str,
    spec: &DependencySpec,
) -> Result<String> {
    let dependency_root = dependency_directory(package_root, name, spec)?;
    let manifest = Manifest::load(&dependency_root.join("Alaco.toml"))?;
    let (source, revision) = if let Some(url) = &spec.git {
        let revision = spec.rev.clone().unwrap_or(git_revision(&dependency_root)?);
        (format!("git+{url}"), revision)
    } else if let Some(path) = &spec.path {
        let display = dependency_root
            .strip_prefix(workspace_root)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| PathBuf::from(path));
        (format!("path+{}", display.to_string_lossy()), String::new())
    } else {
        let metadata: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dependency_root.join(".alaco-source.json")).map_err(|error| {
                crate::aco_error!(
                    60316,
                    "registry dependency '{name}' is missing source metadata: {error}"
                )
            })?,
        )
        .map_err(|error| {
            crate::aco_error!(
                60322,
                "invalid source metadata for registry dependency '{name}': {error}"
            )
        })?;
        let url = metadata
            .get("url")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                crate::aco_error!(60327, "registry dependency '{name}' has no source URL")
            })?;
        (format!("registry+{url}"), String::new())
    };
    Ok(format!(
        "{}@{}#{}{}",
        manifest.name,
        manifest.version,
        source,
        if revision.is_empty() {
            String::new()
        } else {
            format!("@{revision}")
        }
    ))
}

fn dependency_directory(package_root: &Path, name: &str, spec: &DependencySpec) -> Result<PathBuf> {
    let directory = if let Some(path) = &spec.path {
        package_root.join(path)
    } else if spec.git.is_some() || spec.registry.is_some() || spec.version.is_some() {
        package_root
            .join(".alaco")
            .join("packages")
            .join(name.replace('-', "_"))
    } else {
        return Err(crate::aco_error!(
            60352,
            "dependency '{}' cannot be locked without a Git URL or local path",
            name
        ));
    };
    if !directory.join("Alaco.toml").is_file() {
        return Err(crate::aco_error!(
            60358,
            "dependency '{}' is not installed at '{}'; install it before running `alaco pkg lock`",
            name,
            directory.display()
        ));
    }
    Ok(directory)
}

fn git_revision(directory: &Path) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|error| crate::aco_error!(60373, "failed to inspect Git dependency: {error}"))?;
    if !output.status.success() {
        return Err(crate::aco_error!(
            60375,
            "'{}' is declared as a Git dependency but is not a Git checkout",
            directory.display()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn render_lockfile(packages: &[LockedPackage], manifest_hash: &str) -> String {
    let mut root = toml::map::Map::new();
    root.insert("lock-version".into(), toml::Value::Integer(2));
    root.insert(
        "manifest-sha256".into(),
        toml::Value::String(manifest_hash.to_owned()),
    );
    let entries = packages
        .iter()
        .map(|package| {
            let mut table = toml::map::Map::new();
            table.insert("id".into(), toml::Value::String(package.id.clone()));
            table.insert("name".into(), toml::Value::String(package.name.clone()));
            table.insert(
                "version".into(),
                toml::Value::String(package.version.clone()),
            );
            table.insert("source".into(), toml::Value::String(package.source.clone()));
            if !package.revision.is_empty() {
                table.insert(
                    "revision".into(),
                    toml::Value::String(package.revision.clone()),
                );
            }
            if !package.checksum.is_empty() {
                table.insert(
                    "checksum".into(),
                    toml::Value::String(format!("sha256:{}", package.checksum)),
                );
            }
            table.insert(
                "dependencies".into(),
                toml::Value::Array(
                    package
                        .dependencies
                        .iter()
                        .cloned()
                        .map(toml::Value::String)
                        .collect(),
                ),
            );
            toml::Value::Table(table)
        })
        .collect();
    root.insert("package".into(), toml::Value::Array(entries));
    toml::to_string(&toml::Value::Table(root)).expect("lockfile values are serializable")
}

fn workspace_manifest_hash(root: &Path, manifest: &Manifest) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut paths = vec![root.join("Alaco.toml")];
    if let Some(workspace) = &manifest.workspace {
        paths.extend(
            crate::pkg::workspace::members(root, workspace)?
                .into_iter()
                .map(|(path, _)| path.join("Alaco.toml")),
        );
    }
    paths.sort();
    paths.dedup();
    let mut hasher = Sha256::new();
    for path in paths {
        let relative = path.strip_prefix(root).unwrap_or(&path);
        hasher.update(relative.to_string_lossy().as_bytes());
        hasher.update([0]);
        hasher.update(std::fs::read(&path).map_err(|error| {
            crate::aco_error!(60449, "cannot read manifest '{}': {error}", path.display())
        })?);
        hasher.update([0]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::{LockedPackage, render_lockfile, resolve_graph, verify_if_present};
    use std::fs;

    #[test]
    fn lockfile_rendering_is_deterministic_and_keeps_git_revisions() {
        let package = LockedPackage {
            id: "geometry@1.2.3#git+https://example.invalid/geometry".into(),
            name: "geometry".into(),
            version: "1.2.3".into(),
            source: "git+https://example.invalid/geometry".into(),
            revision: "0123456789abcdef".into(),
            checksum: String::new(),
            dependencies: vec!["math".into()],
        };
        let first = render_lockfile(std::slice::from_ref(&package), "root-hash");
        let second = render_lockfile(&[package], "root-hash");
        assert_eq!(first, second);
        let parsed: toml::Value = toml::from_str(&first).unwrap();
        assert_eq!(parsed["lock-version"].as_integer(), Some(2));
        assert_eq!(
            parsed["package"][0]["revision"].as_str(),
            Some("0123456789abcdef")
        );
    }

    #[test]
    fn lockfile_resolves_local_dependency_graphs_deterministically() {
        let root = std::env::temp_dir().join(format!("alaco-lock-{}", std::process::id()));
        let dependency = root.join("vendor/utility");
        fs::create_dir_all(dependency.join("src")).unwrap();
        fs::write(
            root.join("Alaco.toml"),
            "[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nutility={ path='vendor/utility' }\n",
        )
        .unwrap();
        fs::write(
            dependency.join("Alaco.toml"),
            "[package]\nname='utility'\nversion='2.1.0'\n",
        )
        .unwrap();
        let manifest = crate::manifest::Manifest::load(&root.join("Alaco.toml")).unwrap();
        let packages = resolve_graph(&root, &manifest).unwrap();
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].name, "utility");
        assert!(packages[0].source.contains("vendor/utility"));
        let manifest_hash = super::workspace_manifest_hash(&root, &manifest).unwrap();
        fs::write(
            root.join("Alaco.lock"),
            render_lockfile(&packages, &manifest_hash),
        )
        .unwrap();
        verify_if_present(&root, &manifest).expect("fresh lockfile should validate");
        fs::write(
            dependency.join("Alaco.toml"),
            "[package]\nname='utility'\nversion='2.2.0'\n",
        )
        .unwrap();
        assert!(verify_if_present(&root, &manifest).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
