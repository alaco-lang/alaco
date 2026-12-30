//! Package-management command entry point and dependency inspection helpers.

pub mod registry;
pub mod workspace;

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use miette::Result;

use super::{CacheCommand, OwnerCommand, PkgCommand, RegistryCommand, WorkspaceCommand};

pub fn run(command: PkgCommand) -> Result<ExitCode> {
    match command {
        PkgCommand::Manifest => super::show_manifest(),
        PkgCommand::Install => install(),
        PkgCommand::Add {
            source,
            dev,
            optional,
            dep_features,
            branch,
            tag,
            rev,
        } => add(
            &source,
            dev,
            optional,
            &dep_features,
            branch.as_deref(),
            tag.as_deref(),
            rev.as_deref(),
        ),
        PkgCommand::Remove { package } => remove(&package),
        PkgCommand::Update { package } => update(package.as_deref()),
        PkgCommand::Outdated => outdated(),
        PkgCommand::Tree => tree(),
        PkgCommand::List => list(),
        PkgCommand::Lock { check } => crate::lockfile::write_for_current_package(check),
        PkgCommand::Search { query } => registry::search(&query).map(|()| ExitCode::SUCCESS),
        PkgCommand::Info { package, version } => {
            registry::info(&package, version.as_deref()).map(|()| ExitCode::SUCCESS)
        }
        PkgCommand::Publish => registry::publish().map(|()| ExitCode::SUCCESS),
        PkgCommand::Login => registry::login().map(|()| ExitCode::SUCCESS),
        PkgCommand::Owner { action } => registry::owner_action(action).map(|()| ExitCode::SUCCESS),
        PkgCommand::Why { package } => why(&package),
        PkgCommand::Cache { command } => cache(command),
        PkgCommand::Workspace { command } => workspace_command(command),
        PkgCommand::Audit => audit(),
        PkgCommand::Doc => documentation(),
        PkgCommand::Features => features(),
        PkgCommand::Registry {
            command: RegistryCommand::Serve { root, bind },
        } => registry::serve(&root, &bind).map(|()| ExitCode::SUCCESS),
        PkgCommand::Registry { command } => registry_config(command),
    }
}

fn add(
    source: &str,
    dev: bool,
    optional: bool,
    features: &[String],
    branch: Option<&str>,
    tag: Option<&str>,
    rev: Option<&str>,
) -> Result<ExitCode> {
    ensure_mutable_project()?;
    if branch.is_some() && tag.is_some() {
        return Err(crate::aco_error!(
            30074,
            "a Git dependency cannot select both --branch and --tag"
        ));
    }
    let path = Path::new(source);
    if path.exists() {
        if branch.is_some() || tag.is_some() || rev.is_some() {
            return Err(crate::aco_error!(
                30081,
                "--branch, --tag, and --rev apply only to Git dependencies"
            ));
        }
        return add_path(path, dev, optional, features);
    }
    if source.starts_with("https://")
        || source.starts_with("ssh://")
        || source.starts_with("git://")
        || source.starts_with("file://")
        || source.starts_with("git@")
    {
        return super::add_dependency(source, dev, optional, features, branch, tag, rev);
    }
    if branch.is_some() || tag.is_some() || rev.is_some() {
        return Err(crate::aco_error!(
            30096,
            "--branch, --tag, and --rev apply only to Git URLs"
        ));
    }
    registry_add(source, dev, optional, features)
}

fn install() -> Result<ExitCode> {
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(30105, "cannot determine current directory: {error}"))?;
    let manifest = crate::manifest::Manifest::load(&root.join("Alaco.toml"))?;
    if std::env::var_os("ALACO_LOCKED").is_some() {
        crate::lockfile::verify_if_present(&root, &manifest)?;
        println!("Dependencies verified in locked mode.");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some((workspace_root, workspace_manifest)) = workspace::discover(&root)? {
        if workspace_root == root {
            for (member_root, _) in workspace::members(
                &workspace_root,
                workspace_manifest
                    .workspace
                    .as_ref()
                    .expect("workspace was discovered"),
            )? {
                super::install_git_dependency_tree(&member_root, &mut Vec::new())?;
            }
        } else {
            super::install_git_dependency_tree(&root, &mut Vec::new())?;
        }
    } else {
        super::install_git_dependency_tree(&root, &mut Vec::new())?;
    }
    let lock_status = crate::lockfile::write_for_current_package(false)?;
    println!("Dependencies installed and Alaco.lock updated.");
    Ok(lock_status)
}

fn add_path(path: &Path, dev: bool, optional: bool, features: &[String]) -> Result<ExitCode> {
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(30136, "cannot determine current directory: {error}"))?;
    let manifest_path = root.join("Alaco.toml");
    let manifest = crate::manifest::Manifest::load(&manifest_path)?;
    let dependency_root = path.canonicalize().map_err(|error| {
        crate::aco_error!(
            30140,
            "cannot resolve local package '{}': {error}",
            path.display()
        )
    })?;
    let dependency_manifest = crate::manifest::Manifest::load(&dependency_root.join("Alaco.toml"))?;
    let name = dependency_manifest.name.replace('-', "_");
    if manifest
        .effective_all_dependencies()
        .keys()
        .any(|existing| existing.replace('-', "_") == name)
    {
        return Err(crate::aco_error!(
            30149,
            "dependency '{name}' is already declared in Alaco.toml"
        ));
    }
    let relative = dependency_root
        .strip_prefix(&root)
        .map(Path::to_path_buf)
        .unwrap_or(dependency_root);
    let dependency_spec = crate::manifest::DependencySpec {
        path: Some(relative.to_string_lossy().into_owned()),
        optional,
        features: features.to_vec(),
        ..crate::manifest::DependencySpec::default()
    };
    write_dependency_features(&relative, &dependency_spec)?;
    super::install_git_dependency_tree(&relative, &mut Vec::new())?;
    let path_value = toml::Value::String(relative.to_string_lossy().into_owned());
    let mut fields = format!("path = {path_value}");
    if optional {
        fields.push_str(", optional = true");
    }
    if !features.is_empty() {
        fields.push_str(&format!(", features = {:?}", features));
    }
    let declaration = format!("{name} = {{ {fields} }}");
    let source = std::fs::read_to_string(&manifest_path).map_err(|error| {
        crate::aco_error!(30175, "cannot read '{}': {error}", manifest_path.display())
    })?;
    let updated = super::insert_dependency_in_section(
        &source,
        if dev {
            "dev-dependencies"
        } else {
            "dependencies"
        },
        &declaration,
    );
    crate::manifest::Manifest::parse(&updated, &manifest_path)?;
    write_atomic(&manifest_path, updated.as_bytes())?;
    if let Err(error) = crate::lockfile::write_for_current_package(false) {
        let _ = write_atomic(&manifest_path, source.as_bytes());
        return Err(error);
    }
    println!("  Added local package `{name}` ({})", relative.display());
    Ok(ExitCode::SUCCESS)
}

fn list() -> Result<ExitCode> {
    let manifest = crate::manifest::Manifest::load(Path::new("Alaco.toml"))?;
    println!("{} {}", manifest.name, manifest.version);
    let dependencies = manifest.effective_all_dependencies();
    if dependencies.is_empty() {
        println!("No dependencies.");
    }
    for (name, spec) in &dependencies {
        let installed = dependency_root(Path::new("."), name, spec)
            .is_some_and(|path| path.join("Alaco.toml").is_file());
        let marker = if installed { "installed" } else { "missing" };
        let kind = if manifest.dev_dependencies.contains_key(name) {
            "dev"
        } else {
            "normal"
        };
        println!(
            "{name:<24} {marker:<10} {kind:<7} {}",
            spec.display_description()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn tree() -> Result<ExitCode> {
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(30221, "cannot determine current directory: {error}"))?;
    let manifest = crate::manifest::Manifest::load(&root.join("Alaco.toml"))?;
    println!("{} v{}", manifest.name, manifest.version);
    let mut active = HashSet::new();
    let mut seen = HashSet::new();
    print_tree(&root, &manifest, "", &mut active, &mut seen)?;
    Ok(ExitCode::SUCCESS)
}

fn print_tree(
    root: &Path,
    manifest: &crate::manifest::Manifest,
    prefix: &str,
    active: &mut HashSet<PathBuf>,
    seen: &mut HashSet<PathBuf>,
) -> Result<()> {
    let dependencies = manifest.effective_all_dependencies();
    let mut entries = dependencies.iter().collect::<Vec<_>>();
    entries.sort_by(|left, right| left.0.cmp(right.0));
    for (index, (name, spec)) in entries.iter().enumerate() {
        let last = index + 1 == entries.len();
        let branch = if last { "└── " } else { "├── " };
        let child_prefix = format!("{prefix}{}", if last { "    " } else { "│   " });
        let Some(path) = dependency_root(root, name, spec) else {
            println!("{prefix}{branch}{name} (not installed)");
            continue;
        };
        let canonical = path.canonicalize().unwrap_or(path.clone());
        if active.contains(&canonical) {
            println!("{prefix}{branch}{name} (cycle)");
            continue;
        }
        if !seen.insert(canonical.clone()) {
            println!("{prefix}{branch}{name} (already shown)");
            continue;
        }
        let child = crate::manifest::Manifest::load(&path.join("Alaco.toml"))?;
        println!("{prefix}{branch}{} v{}", child.name, child.version);
        active.insert(canonical.clone());
        print_tree(&path, &child, &child_prefix, active, seen)?;
        active.remove(&canonical);
    }
    Ok(())
}

fn remove(name: &str) -> Result<ExitCode> {
    ensure_mutable_project()?;
    let manifest_path = PathBuf::from("Alaco.toml");
    let manifest = crate::manifest::Manifest::load(&manifest_path)?;
    let actual_name = manifest
        .dependencies
        .keys()
        .chain(manifest.dev_dependencies.keys())
        .find(|candidate| candidate.replace('-', "_") == name.replace('-', "_"))
        .cloned()
        .ok_or_else(|| {
            crate::aco_error!(30276, "dependency '{name}' is not declared in Alaco.toml")
        })?;
    let source = std::fs::read_to_string(&manifest_path).map_err(|error| {
        crate::aco_error!(30278, "cannot read '{}': {error}", manifest_path.display())
    })?;
    let section = if manifest.dev_dependencies.contains_key(&actual_name) {
        "dev-dependencies"
    } else {
        "dependencies"
    };
    let updated = remove_dependency_declaration(&source, &actual_name, section)?;
    crate::manifest::Manifest::parse(&updated, &manifest_path)?;
    let spec = manifest
        .dependencies
        .get(&actual_name)
        .or_else(|| manifest.dev_dependencies.get(&actual_name));
    let package_path = spec
        .filter(|spec| spec.path.is_none())
        .map(|_| PathBuf::from(".alaco/packages").join(actual_name.replace('-', "_")));
    let backup = package_path.as_ref().map(|path| {
        path.with_file_name(format!(
            ".removed-{}-{}",
            actual_name.replace('-', "_"),
            std::process::id()
        ))
    });
    if let (Some(package), Some(backup)) = (package_path.as_ref(), backup.as_ref()) {
        if backup.exists() {
            return Err(crate::aco_error!(
                30302,
                "a previous package-removal backup already exists at '{}'; inspect it before retrying",
                backup.display()
            ));
        }
        if package.exists() {
            std::fs::rename(package, backup).map_err(|error| {
                crate::aco_error!(30309, "cannot stage package removal: {error}")
            })?;
        }
    }
    if let Err(error) = write_atomic(&manifest_path, updated.as_bytes()) {
        if let (Some(package), Some(backup)) = (package_path.as_ref(), backup.as_ref()) {
            let _ = std::fs::rename(backup, package);
        }
        return Err(error);
    }
    if let Err(error) = crate::lockfile::write_for_current_package(false) {
        let _ = write_atomic(&manifest_path, source.as_bytes());
        if let (Some(package), Some(backup)) = (package_path.as_ref(), backup.as_ref()) {
            let _ = std::fs::rename(backup, package);
        }
        return Err(error);
    }
    if let Some(backup) = backup
        && backup.exists()
    {
        std::fs::remove_dir_all(&backup).map_err(|error| {
            crate::aco_error!(
                30329,
                "dependency was removed, but backup cleanup failed for '{}': {error}",
                backup.display()
            )
        })?;
    }
    println!("  Removed dependency `{actual_name}`");
    Ok(ExitCode::SUCCESS)
}

fn remove_dependency_declaration(source: &str, name: &str, section: &str) -> Result<String> {
    let mut in_dependencies = false;
    let mut removed = false;
    let mut output = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_dependencies = trimmed == format!("[{section}]");
        }
        if in_dependencies
            && trimmed
                .split_once('=')
                .is_some_and(|(key, _)| key.trim() == name)
        {
            removed = true;
            continue;
        }
        output.push(line);
    }
    if !removed {
        return Err(crate::aco_error!(
            30359,
            "dependency '{name}' was not found in [{section}]"
        ));
    }
    Ok(format!("{}\n", output.join("\n")))
}

fn update(package: Option<&str>) -> Result<ExitCode> {
    ensure_mutable_project()?;
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(30369, "cannot determine current directory: {error}"))?;
    let manifest_path = root.join("Alaco.toml");
    let manifest = crate::manifest::Manifest::load(&manifest_path)?;
    let dependencies = manifest.effective_all_dependencies();
    let selected = dependencies
        .iter()
        .filter(|(name, _)| {
            package.is_none_or(|wanted| name.replace('-', "_") == wanted.replace('-', "_"))
        })
        .map(|(name, spec)| (name.clone(), spec.clone()))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(crate::aco_error!(30381, "no matching dependency was found"));
    }
    let original_source = std::fs::read_to_string(&manifest_path).map_err(|error| {
        crate::aco_error!(30384, "cannot read '{}': {error}", manifest_path.display())
    })?;
    let mut source = original_source.clone();
    let mut changed = 0usize;
    let mut git_updates = Vec::<(PathBuf, String, PathBuf, bool)>::new();
    let mut registry_updates = Vec::<(PathBuf, PathBuf)>::new();
    let update_result = (|| -> Result<()> {
        for (name, spec) in selected {
            if let Some(repository) = &spec.git {
                if spec.rev.is_some() && spec.branch.is_none() && spec.tag.is_none() {
                    println!("  Skipping explicitly pinned Git dependency `{name}`");
                    continue;
                }
                if std::env::var_os("ALACO_OFFLINE").is_some() {
                    return Err(crate::aco_error!(
                        30397,
                        "offline mode: cannot update Git dependency '{name}'"
                    ));
                }
                let path = root.join(".alaco/packages").join(name.replace('-', "_"));
                if !path.join(".git").exists() {
                    return Err(crate::aco_error!(
                        30403,
                        "Git dependency '{name}' is not installed at '{}'",
                        path.display()
                    ));
                }
                let _ = Command::new("git")
                    .arg("-C")
                    .arg(&path)
                    .args(["checkout", "--quiet", "--", "Alaco.toml"])
                    .status();
                let fetch = Command::new("git")
                    .arg("-C")
                    .arg(&path)
                    .args(["fetch", "--quiet", "origin", "--tags"])
                    .status()
                    .map_err(|error| {
                        crate::aco_error!(30419, "failed to run Git for '{name}': {error}")
                    })?;
                if !fetch.success() {
                    return Err(crate::aco_error!(
                        30422,
                        "failed to fetch updates for dependency '{name}'"
                    ));
                }
                let reference = if let Some(branch) = &spec.branch {
                    format!("refs/remotes/origin/{branch}")
                } else if let Some(tag) = &spec.tag {
                    format!("refs/tags/{tag}")
                } else {
                    let remote_head = Command::new("git")
                        .arg("-C")
                        .arg(&path)
                        .args(["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"])
                        .output()
                        .map_err(|error| {
                            crate::aco_error!(
                                30437,
                                "failed to inspect default branch for '{name}': {error}"
                            )
                        })?;
                    if !remote_head.status.success() {
                        return Err(crate::aco_error!(
                            30442,
                            "remote '{repository}' does not advertise origin/HEAD; configure its default branch and retry"
                        ));
                    }
                    String::from_utf8_lossy(&remote_head.stdout)
                        .trim()
                        .to_owned()
                };
                let revision = Command::new("git")
                    .arg("-C")
                    .arg(&path)
                    .args(["rev-parse", &reference])
                    .output()
                    .map_err(|error| {
                        crate::aco_error!(
                            30456,
                            "failed to resolve updated revision for '{name}': {error}"
                        )
                    })?;
                if !revision.status.success() {
                    return Err(crate::aco_error!(
                        30461,
                        "cannot resolve updated revision for dependency '{name}'"
                    ));
                }
                let revision = String::from_utf8_lossy(&revision.stdout).trim().to_owned();
                let previous_revision = git_output(&path, &["rev-parse", "HEAD"])?;
                let nested = path.join(".alaco/packages");
                let nested_backup =
                    path.join(format!(".alaco/packages-backup-{}", std::process::id()));
                if nested_backup.exists() {
                    return Err(crate::aco_error!(
                        30471,
                        "a previous nested dependency backup exists at '{}'; inspect it before updating",
                        nested_backup.display()
                    ));
                }
                let had_nested = nested.exists();
                git_updates.push((
                    path.clone(),
                    previous_revision,
                    nested_backup.clone(),
                    had_nested,
                ));
                let checkout = Command::new("git")
                    .arg("-C")
                    .arg(&path)
                    .args(["checkout", "--quiet", "--detach", &revision])
                    .status()
                    .map_err(|error| {
                        crate::aco_error!(30489, "failed to check out update for '{name}': {error}")
                    })?;
                if !checkout.success() {
                    return Err(crate::aco_error!(
                        30492,
                        "failed to check out updated revision for '{name}'"
                    ));
                }
                if nested.exists() {
                    std::fs::rename(&nested, &nested_backup).map_err(|error| {
                        crate::aco_error!(
                            30498,
                            "cannot stage nested dependencies for '{name}': {error}"
                        )
                    })?;
                }
                write_dependency_features(&path, &spec)?;
                super::install_git_dependency_tree(&path, &mut Vec::new())?;
                source = super::pin_git_dependency_revision(&source, &name, &revision)?;
                changed += 1;
                println!(
                    "  Updated {name} to {}",
                    &revision[..revision.len().min(12)]
                );
            } else if spec.path.is_some() {
                println!("  Skipping local path dependency `{name}`");
            } else {
                let destination = root.join(".alaco/packages").join(name.replace('-', "_"));
                let (version, backup) = registry::stage_update_dependency(&root, &name, &spec)?;
                registry_updates.push((destination, backup));
                changed += 1;
                println!("  Updated {name} to v{version}");
            }
        }
        write_atomic(&manifest_path, source.as_bytes())?;
        if crate::lockfile::write_for_current_package(false)? != ExitCode::SUCCESS {
            return Err(crate::aco_error!(
                30521,
                "dependency updates completed, but Alaco.lock could not be refreshed"
            ));
        }
        Ok(())
    })();
    if let Err(error) = update_result {
        let _ = write_atomic(&manifest_path, original_source.as_bytes());
        for (path, previous_revision, nested_backup, had_nested) in git_updates.iter().rev() {
            let nested = path.join(".alaco/packages");
            if nested_backup.exists() {
                let _ = std::fs::remove_dir_all(&nested);
                let _ = std::fs::rename(nested_backup, &nested);
            } else if !had_nested {
                let _ = std::fs::remove_dir_all(&nested);
            }
            let _ = Command::new("git")
                .arg("-C")
                .arg(path)
                .args(["checkout", "--quiet", "--", "Alaco.toml"])
                .status();
            let _ = Command::new("git")
                .arg("-C")
                .arg(path)
                .args(["checkout", "--quiet", "--detach", previous_revision])
                .status();
        }
        for (destination, backup) in registry_updates.iter().rev() {
            registry::rollback_staged_update(destination, backup);
        }
        return Err(error);
    }
    for (_, _, backup, _) in git_updates {
        if backup.exists() {
            std::fs::remove_dir_all(&backup).map_err(|error| {
                crate::aco_error!(
                    30556,
                    "updates succeeded, but cannot remove nested dependency backup '{}': {error}",
                    backup.display()
                )
            })?;
        }
    }
    for (_, backup) in registry_updates {
        registry::finish_staged_update(&backup)?;
    }
    println!("Updated {changed} dependency(s).");
    Ok(ExitCode::SUCCESS)
}

fn outdated() -> Result<ExitCode> {
    let manifest = crate::manifest::Manifest::load(Path::new("Alaco.toml"))?;
    let dependencies = manifest.effective_all_dependencies();
    if dependencies.is_empty() {
        println!("No dependencies.");
        return Ok(ExitCode::SUCCESS);
    }
    for (name, spec) in &dependencies {
        if let Some(repository) = &spec.git {
            let path = PathBuf::from(".alaco/packages").join(name.replace('-', "_"));
            if !path.join(".git").exists() {
                println!("{name}: not installed");
                continue;
            }
            let local = git_output(&path, &["rev-parse", "HEAD"])?;
            if spec.rev.is_some() && spec.branch.is_none() && spec.tag.is_none() {
                println!(
                    "{name}: pinned to {}",
                    spec.rev.as_deref().unwrap_or("revision")
                );
                continue;
            }
            if std::env::var_os("ALACO_OFFLINE").is_some() {
                println!("{name}: remote status not checked (offline mode)");
                continue;
            }
            let remote_refs = if let Some(branch) = &spec.branch {
                vec![format!("refs/heads/{branch}")]
            } else if let Some(tag) = &spec.tag {
                vec![format!("refs/tags/{tag}"), format!("refs/tags/{tag}^{{}}")]
            } else {
                vec!["HEAD".to_owned()]
            };
            let mut command = Command::new("git");
            command.args(["ls-remote", repository]);
            command.args(&remote_refs);
            let remote = command.output().map_err(|error| {
                crate::aco_error!(30607, "failed to query Git remote for '{name}': {error}")
            })?;
            if !remote.status.success() {
                return Err(crate::aco_error!(
                    30610,
                    "failed to query Git remote for dependency '{name}'"
                ));
            }
            let remote_lines = String::from_utf8_lossy(&remote.stdout);
            let peeled_tag = spec.tag.as_ref().map(|tag| format!("refs/tags/{tag}^{{}}"));
            let remote = remote_lines
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    Some((fields.next()?, fields.next()?))
                })
                .find(|(_, reference)| peeled_tag.as_deref() == Some(*reference))
                .or_else(|| {
                    remote_lines
                        .lines()
                        .filter_map(|line| {
                            let mut fields = line.split_whitespace();
                            Some((fields.next()?, fields.next()?))
                        })
                        .find(|(_, reference)| {
                            remote_refs
                                .first()
                                .is_some_and(|expected| expected == reference)
                        })
                })
                .map(|(revision, _)| revision.to_owned())
                .unwrap_or_default();
            println!(
                "{name}: {}",
                if local == remote {
                    "up to date"
                } else {
                    "update available"
                }
            );
        } else if spec.path.is_some() {
            println!("{name}: local path (not versioned)");
        } else {
            let latest = registry::latest_satisfying_version(name, spec)?;
            let path = PathBuf::from(".alaco/packages").join(name.replace('-', "_"));
            let current = crate::manifest::Manifest::load(&path.join("Alaco.toml"))?.version;
            let status =
                if semver::Version::parse(&latest).ok() > semver::Version::parse(&current).ok() {
                    format!("update available: {current} -> {latest}")
                } else {
                    format!("up to date ({current})")
                };
            println!("{name}: {status}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn dependency_root(
    root: &Path,
    name: &str,
    spec: &crate::manifest::DependencySpec,
) -> Option<PathBuf> {
    if let Some(path) = &spec.path {
        Some(root.join(path))
    } else if spec.git.is_some() || spec.version.is_some() {
        Some(root.join(".alaco/packages").join(name.replace('-', "_")))
    } else {
        None
    }
}

fn git_output(directory: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .map_err(|error| crate::aco_error!(30684, "failed to run Git: {error}"))?;
    if !output.status.success() {
        return Err(crate::aco_error!(
            30686,
            "Git {} failed in '{}'",
            args.join(" "),
            directory.display()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn audit() -> Result<ExitCode> {
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(30697, "cannot determine current directory: {error}"))?;
    let manifest = crate::manifest::Manifest::load(&root.join("Alaco.toml"))?;
    crate::lockfile::verify_if_present(&root, &manifest)?;
    let mut installed_packages = Vec::new();
    for (name, spec) in &manifest.effective_all_dependencies() {
        let path = dependency_root(&root, name, spec).ok_or_else(|| {
            crate::aco_error!(30703, "dependency '{name}' has no supported source")
        })?;
        if !path.join("Alaco.toml").is_file() {
            return Err(crate::aco_error!(
                30705,
                "dependency '{name}' is missing; run `alaco pkg add` or `alaco pkg update`"
            ));
        }
        let dependency = crate::manifest::Manifest::load(&path.join("Alaco.toml"))?;
        if dependency.name.replace('-', "_") != name.replace('-', "_") {
            return Err(crate::aco_error!(
                30711,
                "dependency key '{name}' does not match installed package '{}'",
                dependency.name
            ));
        }
        registry::verify_installed_integrity(&path)?;
        installed_packages.push((dependency.name.clone(), dependency.version.clone()));
        println!("  OK  {name} v{}", dependency.version);
    }
    let advisory_result = registry::audit_advisories(&installed_packages)?;
    match advisory_result {
        Some(true) => {
            println!("High or critical dependency advisories were found.");
            Ok(ExitCode::FAILURE)
        }
        Some(false) => {
            println!("No matching advisories were found in the configured feeds.");
            Ok(ExitCode::SUCCESS)
        }
        None => {
            println!(
                "Dependency metadata and lockfile checks passed. No advisory feed was available; vulnerability status is unknown."
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn documentation() -> Result<ExitCode> {
    let manifest = crate::manifest::Manifest::load(Path::new("Alaco.toml"))?;
    let output = PathBuf::from("target/doc").join(&manifest.name);
    std::fs::create_dir_all(&output).map_err(|error| {
        crate::aco_error!(30743, "cannot create '{}': {error}", output.display())
    })?;
    let readme = manifest
        .metadata
        .readme
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("README.md"));
    if readme.is_file() {
        std::fs::copy(&readme, output.join("README.md"))
            .map_err(|error| crate::aco_error!(30752, "cannot copy package README: {error}"))?;
    }
    let mut index = format!(
        "# {}\n\nVersion: {}\n\nEntry point: `{}`\n",
        manifest.name,
        manifest.version,
        manifest.entry.display()
    );
    if let Some(description) = &manifest.metadata.description {
        index.push_str(&format!("\n{description}\n"));
    }
    if let Some(license) = &manifest.metadata.license {
        index.push_str(&format!("\nLicense: {license}\n"));
    }
    if let Some(repository) = &manifest.metadata.repository {
        index.push_str(&format!("\nRepository: {repository}\n"));
    }
    if !manifest.metadata.authors.is_empty() {
        index.push_str(&format!(
            "\nAuthors: {}\n",
            manifest.metadata.authors.join(", ")
        ));
    }
    if !manifest.metadata.keywords.is_empty() {
        index.push_str(&format!(
            "\nKeywords: {}\n",
            manifest.metadata.keywords.join(", ")
        ));
    }
    std::fs::write(output.join("index.md"), index)
        .map_err(|error| crate::aco_error!(30782, "cannot write package documentation: {error}"))?;
    let mut api = String::from("# API reference\n\n");
    let source_root = if Path::new("src").is_dir() {
        PathBuf::from("src")
    } else {
        PathBuf::from(".")
    };
    collect_api_docs(&source_root, &source_root, &mut api)?;
    std::fs::write(output.join("API.md"), api)
        .map_err(|error| crate::aco_error!(30791, "cannot write API documentation: {error}"))?;
    println!("  Generated package documentation in {}", output.display());
    Ok(ExitCode::SUCCESS)
}

fn collect_api_docs(root: &Path, directory: &Path, output: &mut String) -> Result<()> {
    let mut entries = std::fs::read_dir(directory)
        .map_err(|error| {
            crate::aco_error!(
                30799,
                "cannot read source directory '{}': {error}",
                directory.display()
            )
        })?
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|error| crate::aco_error!(30805, "cannot enumerate source files: {error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        if matches!(
            name.to_string_lossy().as_ref(),
            ".git" | ".alaco" | "target" | "node_modules" | "tests" | "examples" | "benchmarks"
        ) {
            continue;
        }
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            crate::aco_error!(30817, "cannot inspect '{}': {error}", path.display())
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_api_docs(root, &path, output)?;
            continue;
        }
        if path.extension().and_then(|extension| extension.to_str()) != Some("aco") {
            continue;
        }
        let source = std::fs::read_to_string(&path).map_err(|error| {
            crate::aco_error!(
                30829,
                "cannot read API source '{}': {error}",
                path.display()
            )
        })?;
        let mut docs = Vec::new();
        let mut module_written = false;
        for line in source.lines() {
            let trimmed = line.trim();
            if let Some(comment) = trimmed.strip_prefix("///") {
                docs.push(comment.trim().to_owned());
                continue;
            }
            if trimmed.starts_with("fn ") || trimmed.starts_with("pub fn ") {
                if !module_written {
                    let module = path.strip_prefix(root).unwrap_or(&path).display();
                    output.push_str(&format!("## `{module}`\n\n"));
                    module_written = true;
                }
                let signature = trimmed.split('{').next().unwrap_or(trimmed).trim();
                output.push_str(&format!("### `{signature}`\n\n"));
                if !docs.is_empty() {
                    output.push_str(&docs.join("\n"));
                    output.push_str("\n\n");
                }
                docs.clear();
            } else if !trimmed.is_empty() && !trimmed.starts_with("//") {
                docs.clear();
            }
        }
    }
    Ok(())
}

fn features() -> Result<ExitCode> {
    let manifest = crate::manifest::Manifest::load(Path::new("Alaco.toml"))?;
    if manifest.features.is_empty() {
        println!("No features declared.");
        return Ok(ExitCode::SUCCESS);
    }
    for (name, activations) in &manifest.features {
        println!("{name}:");
        for activation in activations {
            println!("  - {activation}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn registry_config(command: RegistryCommand) -> Result<ExitCode> {
    let config_path = registry_config_path()?;
    let mut config = if config_path.is_file() {
        let source = std::fs::read_to_string(&config_path)
            .map_err(|error| crate::aco_error!(30879, "cannot read registry config: {error}"))?;
        toml::from_str::<toml::Value>(&source)
            .map_err(|error| crate::aco_error!(30881, "invalid registry config: {error}"))?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };
    if !config.is_table() {
        return Err(crate::aco_error!(
            30886,
            "registry config must contain a TOML table at the root"
        ));
    }
    if !config.get("registries").is_some_and(toml::Value::is_table) {
        config
            .as_table_mut()
            .expect("registry config is a table")
            .insert(
                "registries".into(),
                toml::Value::Table(toml::map::Map::new()),
            );
    }
    let configured_default = config
        .get("default-registry")
        .and_then(toml::Value::as_str)
        .unwrap_or("github")
        .to_owned();
    let registries = config["registries"]
        .as_table_mut()
        .expect("table initialized");
    match command {
        RegistryCommand::Add { name, url, default } => {
            if name.is_empty() || name == "github" || !valid_registry_url(&url) {
                return Err(crate::aco_error!(
                    30905,
                    "registry names must be non-empty and cannot be 'github'; remote registry URLs must use HTTPS (HTTP is allowed only for localhost development)"
                ));
            }
            registries.insert(
                name.clone(),
                toml::Value::String(url.trim_end_matches('/').to_owned()),
            );
            if default {
                config
                    .as_table_mut()
                    .expect("registry config is a table")
                    .insert("default-registry".into(), toml::Value::String(name.clone()));
            }
            println!("  Configured registry `{name}`");
        }
        RegistryCommand::List => {
            let github_label = if configured_default == "github" {
                " (default)"
            } else {
                " (built-in)"
            };
            println!(
                "github               https://github.com/alaco-lang/pkg-registry{github_label}"
            );
            for (name, url) in registries.iter() {
                let default_label = if name == &configured_default {
                    " (default)"
                } else {
                    ""
                };
                println!(
                    "{name:<20} {}{default_label}",
                    url.as_str().unwrap_or("<invalid>")
                );
            }
            return Ok(ExitCode::SUCCESS);
        }
        RegistryCommand::Remove { name } => {
            if registries.remove(&name).is_none() {
                return Err(crate::aco_error!(
                    30932,
                    "registry '{name}' is not configured"
                ));
            }
            println!("  Removed registry `{name}`");
            if config.get("default-registry").and_then(toml::Value::as_str) == Some(name.as_str()) {
                config
                    .as_table_mut()
                    .expect("config is a table")
                    .remove("default-registry");
            }
        }
        RegistryCommand::SetDefault { name } => {
            if name != "github" && !registries.contains_key(&name) {
                return Err(crate::aco_error!(
                    30944,
                    "registry '{name}' is not configured"
                ));
            }
            config
                .as_table_mut()
                .expect("registry config is a table")
                .insert("default-registry".into(), toml::Value::String(name.clone()));
            println!("  Default registry is now `{name}`");
        }
        RegistryCommand::Serve { .. } => unreachable!("serve is dispatched directly"),
    }
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            crate::aco_error!(30956, "cannot create registry config directory: {error}")
        })?;
    }
    write_atomic(
        &config_path,
        toml::to_string_pretty(&config)
            .expect("TOML config serializes")
            .as_bytes(),
    )?;
    Ok(ExitCode::SUCCESS)
}

fn registry_add(source: &str, dev: bool, optional: bool, features: &[String]) -> Result<ExitCode> {
    let (registry_override, package_spec) = source
        .split_once("::")
        .map(|(registry, package)| (Some(registry), package))
        .unwrap_or((None, source));
    let (name, requirement) = package_spec.split_once('@').unwrap_or((package_spec, "*"));
    if name.is_empty()
        || name == "std"
        || !name
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
        || !name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(crate::aco_error!(30984, "invalid package name '{name}'"));
    }
    let requirement = if requirement == "*" { "*" } else { requirement };
    semver::VersionReq::parse(requirement).map_err(|error| {
        crate::aco_error!(
            30988,
            "invalid version requirement '{requirement}': {error}"
        )
    })?;
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(30991, "cannot determine current directory: {error}"))?;
    let manifest_path = root.join("Alaco.toml");
    let manifest = crate::manifest::Manifest::load(&manifest_path)?;
    if manifest
        .effective_all_dependencies()
        .keys()
        .any(|existing| existing.replace('-', "_") == name.replace('-', "_"))
    {
        return Err(crate::aco_error!(
            30999,
            "dependency '{name}' is already declared in Alaco.toml"
        ));
    }
    let registry = match registry_override {
        Some(name) => name.to_owned(),
        None => registry::default_registry_name()?,
    };
    let destination = registry::install_dependency(
        &root,
        name,
        &crate::manifest::DependencySpec {
            version: Some(requirement.to_owned()),
            registry: Some(registry.clone()),
            ..crate::manifest::DependencySpec::default()
        },
        &mut Vec::new(),
    )?;
    let mut fields = format!("version = {:?}, registry = {:?}", requirement, registry);
    if optional {
        fields.push_str(", optional = true");
    }
    if !features.is_empty() {
        fields.push_str(&format!(", features = {:?}", features));
    }
    let declaration = format!("{name} = {{ {fields} }}");
    let source_text = std::fs::read_to_string(&manifest_path).map_err(|error| {
        crate::aco_error!(31026, "cannot read '{}': {error}", manifest_path.display())
    })?;
    let updated = super::insert_dependency_in_section(
        &source_text,
        if dev {
            "dev-dependencies"
        } else {
            "dependencies"
        },
        &declaration,
    );
    crate::manifest::Manifest::parse(&updated, &manifest_path)?;
    if let Err(error) = write_atomic(&manifest_path, updated.as_bytes()) {
        let _ = std::fs::remove_dir_all(&destination);
        return Err(crate::aco_error!(
            31039,
            "cannot update '{}': {error}",
            manifest_path.display()
        ));
    }
    if let Err(error) = crate::lockfile::write_for_current_package(false) {
        let _ = write_atomic(&manifest_path, source_text.as_bytes());
        let _ = std::fs::remove_dir_all(&destination);
        return Err(error);
    }
    println!("  Added registry package `{name}` ({requirement})");
    Ok(ExitCode::SUCCESS)
}

fn ensure_mutable_project() -> Result<()> {
    if std::env::var_os("ALACO_LOCKED").is_some() {
        return Err(crate::aco_error!(
            31055,
            "locked mode forbids package changes that could update Alaco.lock"
        ));
    }
    Ok(())
}

pub(super) fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            crate::aco_error!(31068, "cannot create '{}': {error}", parent.display())
        })?;
    }
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("alaco-file");
    let temporary = path.with_file_name(format!(".{filename}.{}.tmp", std::process::id()));
    if temporary.exists() {
        std::fs::remove_file(&temporary).map_err(|error| {
            crate::aco_error!(
                31077,
                "cannot clear temporary file '{}': {error}",
                temporary.display()
            )
        })?;
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temporary)?;
        std::io::Write::write_all(&mut file, contents)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(crate::aco_error!(
            31091,
            "cannot atomically update '{}': {error}",
            path.display()
        ));
    }
    Ok(())
}

pub(super) fn write_dependency_features(
    package_root: &Path,
    dependency: &crate::manifest::DependencySpec,
) -> Result<()> {
    let path = package_root.join(".alaco/features.json");
    let mut features = if path.is_file() {
        let bytes = std::fs::read(&path).map_err(|error| {
            crate::aco_error!(31106, "cannot read dependency feature settings: {error}")
        })?;
        serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|error| {
            crate::aco_error!(31109, "invalid dependency feature settings: {error}")
        })?
    } else {
        serde_json::json!({"features": [], "default_features": false})
    };
    let current = features
        .get("features")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut selected = current
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
    selected.extend(dependency.features.iter().cloned());
    features["features"] = serde_json::Value::Array(
        selected
            .into_iter()
            .map(serde_json::Value::String)
            .collect(),
    );
    let default_features = features
        .get("default_features")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
        || dependency.default_features;
    features["default_features"] = serde_json::Value::Bool(default_features);
    write_atomic(
        &path,
        serde_json::to_vec_pretty(&features)
            .expect("dependency feature metadata serializes")
            .as_slice(),
    )
}

fn why(package: &str) -> Result<ExitCode> {
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(31146, "cannot determine current directory: {error}"))?;
    let manifest = crate::manifest::Manifest::load(&root.join("Alaco.toml"))?;
    let dependencies = manifest.effective_all_dependencies();
    if let Some(spec) = dependencies.get(package) {
        println!(
            "{package} is a direct dependency: {}",
            spec.display_description()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let mut queue = dependencies
        .iter()
        .filter_map(|(name, spec)| {
            dependency_root(&root, name, spec).map(|path| (path, vec![name.clone()]))
        })
        .collect::<Vec<_>>();
    while let Some((path, chain)) = queue.pop() {
        let Ok(child) = crate::manifest::Manifest::load(&path.join("Alaco.toml")) else {
            continue;
        };
        for (name, spec) in child.effective_all_dependencies() {
            let mut next = chain.clone();
            next.push(name.clone());
            if name.replace('-', "_") == package.replace('-', "_") {
                println!("{}", next.join(" -> "));
                return Ok(ExitCode::SUCCESS);
            }
            if let Some(path) = dependency_root(&path, &name, &spec) {
                queue.push((path, next));
            }
        }
    }
    Err(crate::aco_error!(
        31178,
        "package '{package}' is not present in the resolved dependency graph"
    ))
}

fn cache(command: CacheCommand) -> Result<ExitCode> {
    let root = registry::cache_directory()?;
    match command {
        CacheCommand::Info => {
            let (files, bytes) = cache_usage(&root)?;
            println!(
                "Cache: {}\nFiles: {files}\nSize: {} bytes",
                root.display(),
                bytes
            );
        }
        CacheCommand::Verify => {
            let mut verified = 0usize;
            let archives = root.join("archives");
            if archives.is_dir() {
                for entry in std::fs::read_dir(&archives).map_err(|error| {
                    crate::aco_error!(31199, "cannot read package cache: {error}")
                })? {
                    let entry = entry.map_err(|error| {
                        crate::aco_error!(31202, "cannot read cache entry: {error}")
                    })?;
                    let expected = entry.file_name().to_string_lossy().into_owned();
                    let actual = registry::sha256_file(&entry.path())?;
                    if !actual.eq_ignore_ascii_case(&expected) {
                        return Err(crate::aco_error!(
                            31206,
                            "cached package archive '{}' failed integrity verification",
                            entry.path().display()
                        ));
                    }
                    verified += 1;
                }
            }
            let metadata_files = verify_json_cache(&root.join("index"))?
                + verify_json_cache(&root.join("advisories"))?;
            println!(
                "Verified {verified} cached archive(s) and {metadata_files} metadata file(s)."
            );
        }
        CacheCommand::Clean => {
            if root.exists() {
                std::fs::remove_dir_all(&root).map_err(|error| {
                    crate::aco_error!(
                        31223,
                        "cannot clean package cache '{}': {error}",
                        root.display()
                    )
                })?;
            }
            println!("  Cleaned package cache");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cache_usage(directory: &Path) -> Result<(usize, u64)> {
    if !directory.is_dir() {
        return Ok((0, 0));
    }
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in std::fs::read_dir(directory).map_err(|error| {
        crate::aco_error!(
            31239,
            "cannot inspect package cache '{}': {error}",
            directory.display()
        )
    })? {
        let entry = entry.map_err(|error| {
            crate::aco_error!(31245, "cannot read package cache entry: {error}")
        })?;
        let metadata = std::fs::symlink_metadata(entry.path()).map_err(|error| {
            crate::aco_error!(
                31247,
                "cannot inspect cache entry '{}': {error}",
                entry.path().display()
            )
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            let (child_files, child_bytes) = cache_usage(&entry.path())?;
            files += child_files;
            bytes += child_bytes;
        } else if metadata.is_file() {
            files += 1;
            bytes += metadata.len();
        }
    }
    Ok((files, bytes))
}

fn verify_json_cache(directory: &Path) -> Result<usize> {
    if !directory.is_dir() {
        return Ok(0);
    }
    let mut verified = 0usize;
    for entry in std::fs::read_dir(directory).map_err(|error| {
        crate::aco_error!(
            31273,
            "cannot read cache metadata '{}': {error}",
            directory.display()
        )
    })? {
        let entry = entry.map_err(|error| {
            crate::aco_error!(31279, "cannot read cache metadata entry: {error}")
        })?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            crate::aco_error!(
                31282,
                "cannot inspect cache metadata '{}': {error}",
                path.display()
            )
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            verified += verify_json_cache(&path)?;
        } else if metadata.is_file()
            && path.extension().and_then(|extension| extension.to_str()) == Some("json")
        {
            let bytes = std::fs::read(&path).map_err(|error| {
                crate::aco_error!(31296, "cannot read cached metadata: {error}")
            })?;
            let _: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
                crate::aco_error!(
                    31298,
                    "cached metadata '{}' is invalid: {error}",
                    path.display()
                )
            })?;
            verified += 1;
        }
    }
    Ok(verified)
}

fn workspace_command(command: WorkspaceCommand) -> Result<ExitCode> {
    let cwd = std::env::current_dir()
        .map_err(|error| crate::aco_error!(31308, "cannot determine current directory: {error}"))?;
    let Some((root, manifest)) = workspace::discover(&cwd)? else {
        return Err(crate::aco_error!(
            31310,
            "no [workspace] manifest found in this directory or its parents"
        ));
    };
    let config = manifest.workspace.expect("discovery requires a workspace");
    let members = workspace::members(&root, &config)?;
    match command {
        WorkspaceCommand::List => {
            println!("Workspace {} (resolver {})", manifest.name, config.resolver);
            if !config.default_members.is_empty() {
                println!("Default members: {}", config.default_members.join(", "));
            }
            for (path, member) in &members {
                println!(
                    "  {} v{} ({})",
                    member.name,
                    member.version,
                    path.strip_prefix(&root).unwrap_or(path).display()
                );
            }
        }
        WorkspaceCommand::Check => {
            let member_paths = members
                .iter()
                .filter_map(|(path, _)| {
                    path.strip_prefix(&root)
                        .ok()
                        .map(|path| path.to_string_lossy().into_owned())
                })
                .collect::<HashSet<_>>();
            for default_member in &config.default_members {
                if !member_paths.contains(default_member) {
                    return Err(crate::aco_error!(
                        31342,
                        "default workspace member '{default_member}' is not listed in workspace.members"
                    ));
                }
            }
            for (_, member) in &members {
                println!("  OK  {} v{}", member.name, member.version);
            }
            println!(
                "Validated {} workspace member(s) with resolver {}.",
                members.len(),
                config.resolver
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn registry_config_path() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
        crate::aco_error!(31363, "HOME is not set; cannot locate Alaco configuration")
    })?;
    Ok(home.join(".config/alaco/config.toml"))
}

pub(super) fn valid_registry_url(url: &str) -> bool {
    if is_loopback_http(url) {
        return true;
    }
    let Some(authority) = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
    else {
        return false;
    };
    !authority.is_empty()
        && !authority.contains('@')
        && !authority.contains('?')
        && !authority.contains('#')
        && !authority.chars().any(char::is_whitespace)
}

fn is_loopback_http(url: &str) -> bool {
    url.strip_prefix("http://").is_some_and(|authority| {
        let authority = authority.split('/').next().unwrap_or("");
        if authority
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|address| address.ip().is_loopback())
        {
            return true;
        }
        let host = authority
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(authority);
        if host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
        {
            return true;
        }
        if authority == "localhost" {
            return true;
        }
        authority
            .strip_prefix("localhost:")
            .is_some_and(|port| port.parse::<u16>().is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::remove_dependency_declaration;

    #[test]
    fn removing_dependency_preserves_other_manifest_sections() {
        let source = "[package]\nname='demo'\nversion='1.0.0'\n\n[dependencies]\nalpha = { path = '../alpha' }\nbeta = { git = 'https://example.invalid/beta' }\n\n[build]\ncache = true\n";
        let updated = remove_dependency_declaration(source, "alpha", "dependencies").unwrap();
        assert!(!updated.contains("alpha ="));
        assert!(updated.contains("beta ="));
        assert!(updated.contains("[build]"));
    }
}
