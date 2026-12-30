//! HTTP package-registry client. The protocol is intentionally small and
//! content-addressed so registries can be self-hosted independently of Alaco.

use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{Cursor, IsTerminal, Read, Write},
    net::{TcpListener, TcpStream, ToSocketAddrs},
    path::{Component, Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use miette::Result;
use sha2::{Digest, Sha256};
use tar::{Archive, Builder};

use crate::manifest::{DependencySpec, Manifest};

#[derive(Debug, Clone)]
pub struct Registry {
    pub name: String,
    pub url: String,
}

const GITHUB_REGISTRY: &str = "alaco-lang/pkg-registry";
const GITHUB_REGISTRY_URL: &str = "https://raw.githubusercontent.com/alaco-lang/pkg-registry/main";

#[derive(Debug, Clone, Default)]
struct Config {
    default: Option<String>,
    registries: BTreeMap<String, String>,
}

pub fn search(query: &str) -> Result<()> {
    if std::env::var_os("ALACO_OFFLINE").is_some() {
        return Err(crate::aco_error!(
            20035,
            "offline mode: package search requires a registry request"
        ));
    }
    let (selected, query) = query
        .split_once("::")
        .map(|(name, query)| (Some(name), query))
        .unwrap_or((None, query));
    let registries = if let Some(name) = selected {
        vec![registry_by_name(name)?]
    } else {
        let config = load_config()?;
        let mut registries = vec![Registry {
            name: "github".into(),
            url: GITHUB_REGISTRY_URL.into(),
        }];
        registries.extend(
            config
                .registries
                .into_iter()
                .map(|(name, url)| Registry { name, url }),
        );
        registries
    };
    let mut found = 0usize;
    for registry in registries {
        let token = match token_for(&registry) {
            Ok(token) => token,
            Err(error) => {
                eprintln!("registry '{}' unavailable: {error}", registry.name);
                continue;
            }
        };
        let data_result = if is_github_registry(&registry) {
            get_json(&format!("{}/index.json", registry.url), None)
        } else {
            get_json(
                &format!("{}/packages?q={}", registry.url, encode(query)),
                token.as_deref(),
            )
            .and_then(response_data)
        };
        let data = match data_result {
            Ok(data) => data,
            Err(error) => {
                eprintln!("registry '{}' unavailable: {error}", registry.name);
                continue;
            }
        };
        let packages = data
            .get("packages")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                crate::aco_error!(
                    20082,
                    "registry '{}' returned an invalid search response",
                    registry.name
                )
            })?;
        for package in packages {
            let package_name = package
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let description_text = package
                .get("description")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if is_github_registry(&registry)
                && !package_name.to_lowercase().contains(&query.to_lowercase())
                && !description_text
                    .to_lowercase()
                    .contains(&query.to_lowercase())
            {
                continue;
            }
            found += 1;
            let name = package
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<unnamed>");
            let version = package
                .get("latest")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("-");
            let description = package
                .get("description")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            println!("{}::{name:<24} {version:<14} {description}", registry.name);
        }
    }
    if found == 0 {
        println!("No packages found for '{query}'.");
    }
    Ok(())
}

pub fn info(name: &str, version: Option<&str>) -> Result<()> {
    if std::env::var_os("ALACO_OFFLINE").is_some() {
        return Err(crate::aco_error!(
            20112,
            "offline mode: package info requires a registry request"
        ));
    }
    let (registry, name) = if let Some((registry_name, package_name)) = name.split_once("::") {
        (registry_by_name(registry_name)?, package_name)
    } else {
        (default_registry()?, name)
    };
    if is_github_registry(&registry) {
        let data = github_package_metadata(name)?;
        if let Some(version) = version {
            let release = data
                .get("versions")
                .and_then(serde_json::Value::as_array)
                .and_then(|versions| {
                    versions.iter().find(|release| {
                        release.get("version").and_then(serde_json::Value::as_str) == Some(version)
                    })
                })
                .cloned()
                .ok_or_else(|| {
                    crate::aco_error!(20127, "package '{name}' has no release {version}")
                })?;
            println!(
                "{}",
                serde_json::to_string_pretty(&release).expect("JSON serializes")
            );
        } else {
            println!(
                "{}",
                serde_json::to_string_pretty(&data).expect("JSON serializes")
            );
        }
        return Ok(());
    }
    let endpoint = match version {
        Some(version) => format!(
            "{}/packages/{}/{}",
            registry.url,
            encode(name),
            encode(version)
        ),
        None => format!("{}/packages/{}", registry.url, encode(name)),
    };
    let token = token_for(&registry)?;
    let data = response_data(get_json(&endpoint, token.as_deref())?)?;
    let formatted = serde_json::to_string_pretty(&data)
        .map_err(|error| crate::aco_error!(20133, "cannot format registry metadata: {error}"))?;
    println!("{formatted}");
    Ok(())
}

pub fn login() -> Result<()> {
    if std::env::var_os("ALACO_OFFLINE").is_some() {
        return Err(crate::aco_error!(
            20140,
            "offline mode: registry login requires a network request"
        ));
    }
    let registry = default_registry()?;
    let token = if let Some(token) = std::env::var_os("ALACO_TOKEN") {
        token.to_string_lossy().into_owned()
    } else if is_github_registry(&registry) {
        gh_output(&["auth", "token"])?
    } else {
        read_hidden_token()?
    };
    if token.trim().is_empty() {
        return Err(crate::aco_error!(20151, "registry token must not be empty"));
    }
    let username = if is_github_registry(&registry) {
        get_json("https://api.github.com/user", Some(&token))?
            .get("login")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| crate::aco_error!(20158, "GitHub rejected the supplied token"))?
            .to_owned()
    } else {
        let response = get_json(&format!("{}/whoami", registry.url), Some(&token))?;
        response_data(response)?
            .get("username")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("authenticated user")
            .to_owned()
    };
    save_token(&registry.name, &token)?;
    println!("  Logged in to {} as {username}", registry.name);
    Ok(())
}

pub fn owner_action(action: super::OwnerCommand) -> Result<()> {
    if std::env::var_os("ALACO_OFFLINE").is_some() {
        return Err(crate::aco_error!(
            20166,
            "offline mode: registry owner management requires a network request"
        ));
    }
    let registry = default_registry()?;
    if is_github_registry(&registry) {
        match action {
            super::OwnerCommand::List { package } => {
                github_package_metadata(&package)?;
                let output = gh_output(&[
                    "api",
                    &format!("repos/{GITHUB_REGISTRY}/collaborators"),
                    "--paginate",
                    "--jq",
                    ".[].login",
                ])?;
                if output.is_empty() {
                    println!("No repository collaborators found.");
                } else {
                    println!("{output}");
                }
            }
            super::OwnerCommand::Add { package, user } => {
                github_package_metadata(&package)?;
                gh_output(&[
                    "api",
                    "--method",
                    "PUT",
                    &format!("repos/{GITHUB_REGISTRY}/collaborators/{user}"),
                ])?;
                println!("  Invited {user} to maintain the GitHub registry");
            }
            super::OwnerCommand::Remove { package, user } => {
                github_package_metadata(&package)?;
                gh_output(&[
                    "api",
                    "--method",
                    "DELETE",
                    &format!("repos/{GITHUB_REGISTRY}/collaborators/{user}"),
                ])?;
                println!("  Removed {user} from the GitHub registry");
            }
        }
        return Ok(());
    }
    let token = token_for(&registry)?
        .ok_or_else(|| crate::aco_error!(20172, "not logged in; run `alaco pkg login`"))?;
    match action {
        super::OwnerCommand::List { package } => {
            let data = response_data(get_json(
                &format!("{}/packages/{}/owners", registry.url, encode(&package)),
                Some(&token),
            )?)?;
            let owners = data
                .get("owners")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| {
                    crate::aco_error!(20182, "registry returned an invalid owner list")
                })?;
            for owner in owners {
                println!("{}", owner.as_str().unwrap_or("<invalid>"));
            }
        }
        super::OwnerCommand::Add { package, user } => {
            let body = serde_json::json!({"username": user});
            request_json(
                "POST",
                &format!("{}/packages/{}/owners", registry.url, encode(&package)),
                Some(&token),
                Some(&body),
            )?;
            println!("  Added {user} as an owner of {package}");
        }
        super::OwnerCommand::Remove { package, user } => {
            request_json(
                "DELETE",
                &format!(
                    "{}/packages/{}/owners/{}",
                    registry.url,
                    encode(&package),
                    encode(&user)
                ),
                Some(&token),
                None,
            )?;
            println!("  Removed {user} from the owners of {package}");
        }
    }
    Ok(())
}

pub fn publish() -> Result<()> {
    if std::env::var_os("ALACO_OFFLINE").is_some() {
        return Err(crate::aco_error!(
            20217,
            "offline mode: package publishing requires a network request"
        ));
    }
    let registry = default_registry()?;
    let token = token_for(&registry)?
        .ok_or_else(|| crate::aco_error!(20223, "not logged in; run `alaco pkg login`"))?;
    let root = std::env::current_dir()
        .map_err(|error| crate::aco_error!(20225, "cannot determine current directory: {error}"))?;
    let manifest = Manifest::load(&root.join("Alaco.toml"))?;
    let archive_path = create_source_archive(&root, &manifest.name, &manifest.version)?;
    let checksum = sha256_file(&archive_path)?;
    if is_github_registry(&registry) {
        let result = publish_to_github(&manifest, &archive_path, &checksum);
        let _ = fs::remove_file(&archive_path);
        let pull_request = result?;
        println!(
            "  Submitted {} v{} for registry review ({checksum})",
            manifest.name, manifest.version
        );
        println!("  Review registry changes: {pull_request}");
        return Ok(());
    }
    let url = format!(
        "{}/packages/{}/{}",
        registry.url,
        encode(&manifest.name),
        encode(&manifest.version)
    );
    let output = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--location",
            "--fail-with-body",
            "--request",
            "POST",
        ])
        .arg("--header")
        .arg(format!("Authorization: Bearer {token}"))
        .arg("--header")
        .arg("Content-Type: application/gzip")
        .arg("--header")
        .arg(format!("Digest: sha-256={checksum}"))
        .arg("--data-binary")
        .arg(format!("@{}", archive_path.display()))
        .arg(url)
        .output()
        .map_err(|error| crate::aco_error!(20254, "cannot run curl to publish package: {error}"))?;
    let _ = fs::remove_file(&archive_path);
    if !output.status.success() {
        return Err(crate::aco_error!(
            20257,
            "registry rejected package publication: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    println!(
        "  Published {} v{} ({checksum})",
        manifest.name, manifest.version
    );
    Ok(())
}

pub fn install_dependency(
    package_root: &Path,
    name: &str,
    spec: &DependencySpec,
    active: &mut Vec<String>,
) -> Result<PathBuf> {
    let registry = match &spec.registry {
        Some(name) => registry_by_name(name)?,
        None => default_registry()?,
    };
    let requirement = spec.version.as_deref().unwrap_or("*");
    let release = resolve_release(&registry, name, requirement)?;
    let version = release
        .get("version")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            crate::aco_error!(
                20285,
                "registry release metadata for '{name}' has no version"
            )
        })?;
    let checksum = release
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            crate::aco_error!(
                20291,
                "registry release metadata for '{name}' has no SHA-256 checksum"
            )
        })?;
    if checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(crate::aco_error!(
            20294,
            "registry returned an invalid checksum for '{name}'"
        ));
    }
    let download = release
        .get("download")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            crate::aco_error!(
                20302,
                "registry release metadata for '{name}' has no download URL"
            )
        })?;
    let download = if download.starts_with("https://") || download.starts_with("http://") {
        download.to_owned()
    } else if download.starts_with('/') {
        format!("{}{download}", registry.url)
    } else {
        return Err(crate::aco_error!(
            20309,
            "registry returned an invalid download URL for '{name}'"
        ));
    };
    let identity = format!("registry:{}:{name}@{version}", registry.name);
    if active.contains(&identity) {
        return Err(crate::aco_error!(
            20315,
            "cyclic package dependency detected: {} -> {name}",
            active.join(" -> ")
        ));
    }
    let cache = cache_root()?.join("archives").join(checksum);
    if !cache.is_file() {
        if std::env::var_os("ALACO_OFFLINE").is_some() {
            return Err(crate::aco_error!(
                20323,
                "offline mode: package archive for {name} v{version} is not cached"
            ));
        }
        if let Some(parent) = cache.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                crate::aco_error!(20329, "cannot create package cache: {error}")
            })?;
        }
        let temporary = cache.with_extension(format!("download-{}", std::process::id()));
        let download_status = Command::new("curl")
            .args(["--silent", "--show-error", "--location", "--fail"])
            .arg("--output")
            .arg(&temporary)
            .arg(&download)
            .status()
            .map_err(|error| {
                crate::aco_error!(20338, "cannot download package '{name}': {error}")
            })?;
        if !download_status.success() {
            let _ = fs::remove_file(&temporary);
            return Err(crate::aco_error!(
                20341,
                "failed to download {name} v{version}"
            ));
        }
        let actual = sha256_file(&temporary)?;
        if !actual.eq_ignore_ascii_case(checksum) {
            let _ = fs::remove_file(&temporary);
            return Err(crate::aco_error!(
                20346,
                "checksum mismatch for {name} v{version}: expected {checksum}, got {actual}"
            ));
        }
        fs::rename(&temporary, &cache)
            .map_err(|error| crate::aco_error!(20351, "cannot cache package archive: {error}"))?;
    } else if !sha256_file(&cache)?.eq_ignore_ascii_case(checksum) {
        return Err(crate::aco_error!(
            20353,
            "cached archive for {name} v{version} failed its checksum; run `alaco pkg cache clean`"
        ));
    }

    let destination = package_root
        .join(".alaco/packages")
        .join(name.replace('-', "_"));
    if destination.exists() {
        let installed = Manifest::load(&destination.join("Alaco.toml"))?;
        if installed.version == version {
            let metadata_path = destination.join(".alaco-source.json");
            let metadata: serde_json::Value = serde_json::from_slice(
                &fs::read(&metadata_path).map_err(|error| {
                    crate::aco_error!(20367, "package '{name}' v{version} is installed from a different source or has missing registry metadata: {error}")
                })?,
            )
            .map_err(|error| crate::aco_error!(20370, "invalid installed registry metadata for '{name}': {error}"))?;
            if metadata.get("url").and_then(serde_json::Value::as_str)
                != Some(registry.url.as_str())
                || metadata.get("sha256").and_then(serde_json::Value::as_str) != Some(checksum)
            {
                return Err(crate::aco_error!(
                    20375,
                    "package '{name}' v{version} is already installed from a different registry release; remove it before adding this source"
                ));
            }
            verify_installed_integrity(&destination)?;
            super::write_dependency_features(&destination, spec)?;
            return Ok(destination);
        }
        return Err(crate::aco_error!(
            20383,
            "package '{name}' is already installed at version {}; run `alaco pkg update {name}`",
            installed.version
        ));
    }
    let staging = package_root.join(".alaco/packages").join(format!(
        ".stage-{}-{}",
        name.replace('-', "_"),
        std::process::id()
    ));
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|error| {
            crate::aco_error!(
                20395,
                "cannot clear stale package staging directory: {error}"
            )
        })?;
    }
    fs::create_dir_all(&staging).map_err(|error| {
        crate::aco_error!(20399, "cannot create package staging directory: {error}")
    })?;
    if let Err(error) = unpack_archive(&cache, &staging) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    let package_manifest = Manifest::load(&staging.join("Alaco.toml"))?;
    if package_manifest.name.replace('-', "_") != name.replace('-', "_")
        || package_manifest.version != version
    {
        let _ = fs::remove_dir_all(&staging);
        return Err(crate::aco_error!(
            20409,
            "registry archive identity does not match requested package {name} v{version}"
        ));
    }
    fs::create_dir_all(
        destination
            .parent()
            .expect("package destination has parent"),
    )
    .map_err(|error| {
        crate::aco_error!(20418, "cannot create package install directory: {error}")
    })?;
    fs::rename(&staging, &destination)
        .map_err(|error| crate::aco_error!(20420, "cannot install package '{name}': {error}"))?;
    if let Err(error) = super::write_dependency_features(&destination, spec) {
        let _ = fs::remove_dir_all(&destination);
        return Err(error);
    }
    let source_metadata = serde_json::json!({
        "kind": "registry",
        "registry": registry.name,
        "url": registry.url,
        "version": version,
        "sha256": checksum,
        "files": installed_file_checksums(&destination)?,
    });
    if let Err(error) = fs::write(
        destination.join(".alaco-source.json"),
        serde_json::to_vec_pretty(&source_metadata).expect("source metadata serializes"),
    ) {
        let _ = fs::remove_dir_all(&destination);
        return Err(crate::aco_error!(
            20438,
            "cannot write installed package metadata: {error}"
        ));
    }
    active.push(identity);
    let nested_result = super::super::install_git_dependency_tree(&destination, active);
    active.pop();
    if let Err(error) = nested_result {
        let _ = fs::remove_dir_all(&destination);
        return Err(error);
    }
    Ok(destination)
}

pub fn stage_update_dependency(
    package_root: &Path,
    name: &str,
    spec: &DependencySpec,
) -> Result<(String, PathBuf)> {
    let destination = package_root
        .join(".alaco/packages")
        .join(name.replace('-', "_"));
    if !destination.exists() {
        return Err(crate::aco_error!(
            20461,
            "registry dependency '{name}' is not installed"
        ));
    }
    let backup = destination.with_file_name(format!(
        ".backup-{}-{}",
        name.replace('-', "_"),
        std::process::id()
    ));
    if backup.exists() {
        fs::remove_dir_all(&backup).map_err(|error| {
            crate::aco_error!(20472, "cannot clear stale package backup: {error}")
        })?;
    }
    fs::rename(&destination, &backup).map_err(|error| {
        crate::aco_error!(
            20475,
            "cannot stage current package '{name}' for update: {error}"
        )
    })?;
    match install_dependency(package_root, name, spec, &mut Vec::new()) {
        Ok(updated) => match Manifest::load(&updated.join("Alaco.toml")) {
            Ok(manifest) => Ok((manifest.version, backup)),
            Err(error) => {
                let _ = fs::remove_dir_all(&destination);
                let _ = fs::rename(&backup, &destination);
                Err(error)
            }
        },
        Err(error) => {
            let _ = fs::remove_dir_all(&destination);
            let _ = fs::rename(&backup, &destination);
            Err(error)
        }
    }
}

pub fn finish_staged_update(backup: &Path) -> Result<()> {
    if backup.exists() {
        fs::remove_dir_all(backup).map_err(|error| {
            crate::aco_error!(
                20497,
                "cannot remove updated package backup '{}': {error}",
                backup.display()
            )
        })?;
    }
    Ok(())
}

pub fn rollback_staged_update(destination: &Path, backup: &Path) {
    let _ = fs::remove_dir_all(destination);
    if backup.exists() {
        let _ = fs::rename(backup, destination);
    }
}

pub fn latest_satisfying_version(name: &str, spec: &DependencySpec) -> Result<String> {
    let registry = match &spec.registry {
        Some(name) => registry_by_name(name)?,
        None => default_registry()?,
    };
    let requirement = spec.version.as_deref().unwrap_or("*");
    let release = resolve_release(&registry, name, requirement)?;
    release
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            crate::aco_error!(
                20524,
                "registry release metadata for '{name}' has no version"
            )
        })
}

fn resolve_release(
    registry: &Registry,
    name: &str,
    requirement: &str,
) -> Result<serde_json::Value> {
    let index_directory = cache_root()?.join("index").join(sha256_text(&registry.url));
    let index_path = index_directory.join(format!("{}.json", encode(name)));
    let data = if std::env::var_os("ALACO_OFFLINE").is_some() {
        if !index_path.is_file() {
            return Err(crate::aco_error!(
                20536,
                "offline mode: registry metadata for '{name}' is not cached"
            ));
        }
        read_release(&index_path)?
    } else if is_github_registry(registry) {
        let response = github_package_metadata(name)?;
        fs::create_dir_all(&index_directory).map_err(|error| {
            crate::aco_error!(20589, "cannot create registry index cache: {error}")
        })?;
        fs::write(
            &index_path,
            serde_json::to_vec(&response).expect("metadata serializes"),
        )
        .map_err(|error| crate::aco_error!(20592, "cannot cache registry metadata: {error}"))?;
        response
    } else {
        let token = token_for(registry)?;
        let response = response_data(get_json(
            &format!("{}/packages/{}", registry.url, encode(name)),
            token.as_deref(),
        )?)?;
        fs::create_dir_all(&index_directory).map_err(|error| {
            crate::aco_error!(20548, "cannot create registry index cache: {error}")
        })?;
        fs::write(
            &index_path,
            serde_json::to_vec(&response).expect("registry metadata serializes"),
        )
        .map_err(|error| crate::aco_error!(20553, "cannot cache registry metadata: {error}"))?;
        response
    };
    let versions = data
        .get("versions")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            crate::aco_error!(
                20560,
                "registry package metadata for '{name}' has no versions list"
            )
        })?;
    let requirement = semver::VersionReq::parse(requirement).map_err(|error| {
        crate::aco_error!(
            20563,
            "invalid version requirement '{requirement}': {error}"
        )
    })?;
    let mut matching = versions
        .iter()
        .filter_map(|release| {
            let version = release.get("version")?.as_str()?;
            if release
                .get("yanked")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
            {
                return None;
            }
            let parsed = semver::Version::parse(version).ok()?;
            requirement.matches(&parsed).then_some((parsed, release))
        })
        .collect::<Vec<_>>();
    matching.sort_by(|left, right| left.0.cmp(&right.0));
    matching
        .last()
        .map(|(_, release)| (*release).clone())
        .ok_or_else(|| crate::aco_error!(20584, "no release of '{name}' satisfies '{requirement}'"))
}

fn create_source_archive(root: &Path, name: &str, version: &str) -> Result<PathBuf> {
    let output = std::env::temp_dir().join(format!(
        "alaco-{name}-{version}-{}.tar.gz",
        std::process::id()
    ));
    let file = File::create(&output)
        .map_err(|error| crate::aco_error!(20593, "cannot create package archive: {error}"))?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut archive = Builder::new(encoder);
    append_package_files(&mut archive, root, root)?;
    let encoder = archive
        .into_inner()
        .map_err(|error| crate::aco_error!(20599, "cannot finish package archive: {error}"))?;
    encoder
        .finish()
        .map_err(|error| crate::aco_error!(20602, "cannot compress package archive: {error}"))?;
    Ok(output)
}

fn append_package_files<W: Write>(
    archive: &mut Builder<W>,
    root: &Path,
    directory: &Path,
) -> Result<()> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| {
            crate::aco_error!(
                20613,
                "cannot read package directory '{}': {error}",
                directory.display()
            )
        })?
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|error| crate::aco_error!(20619, "cannot enumerate package files: {error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            ".git"
                | ".alaco"
                | ".alaco-cache"
                | "target"
                | "node_modules"
                | ".DS_Store"
                | ".env"
                | ".npmrc"
                | ".pypirc"
                | ".netrc"
                | ".ssh"
                | ".aws"
                | ".config"
        ) || name.starts_with(".env.")
            || name.ends_with(".pem")
            || name.ends_with(".key")
            || name.ends_with(".p12")
            || name.ends_with(".secret")
            || name.starts_with("credentials.")
        {
            continue;
        }
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            crate::aco_error!(
                20650,
                "cannot inspect package file '{}': {error}",
                path.display()
            )
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            append_package_files(archive, root, &path)?;
        } else if metadata.is_file() {
            let relative = path
                .strip_prefix(root)
                .expect("walked beneath package root");
            let bytes = fs::read(&path).map_err(|error| {
                crate::aco_error!(
                    20662,
                    "cannot read package file '{}': {error}",
                    path.display()
                )
            })?;
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_cksum();
            archive
                .append_data(&mut header, relative, Cursor::new(bytes))
                .map_err(|error| {
                    crate::aco_error!(20675, "cannot archive '{}': {error}", path.display())
                })?;
        }
    }
    Ok(())
}

fn unpack_archive(path: &Path, destination: &Path) -> Result<()> {
    let file = File::open(path)
        .map_err(|error| crate::aco_error!(20684, "cannot open cached package archive: {error}"))?;
    let mut archive = Archive::new(GzDecoder::new(file));
    let entries = archive
        .entries()
        .map_err(|error| crate::aco_error!(20688, "invalid package archive: {error}"))?;
    let mut total_bytes = 0u64;
    let mut entry_count = 0usize;
    let mut seen = std::collections::HashSet::new();
    for entry in entries {
        let mut entry = entry
            .map_err(|error| crate::aco_error!(20694, "invalid package archive entry: {error}"))?;
        entry_count += 1;
        if entry_count > 20_000 {
            return Err(crate::aco_error!(
                20697,
                "package archive contains too many entries (limit: 20,000)"
            ));
        }
        let entry_type = entry.header().entry_type();
        if !(entry_type.is_file() || entry_type.is_dir()) {
            return Err(crate::aco_error!(
                20703,
                "package archive contains an unsupported link or special file"
            ));
        }
        let relative = entry
            .path()
            .map_err(|error| crate::aco_error!(20709, "invalid package archive path: {error}"))?
            .into_owned();
        if relative.is_absolute()
            || relative.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(crate::aco_error!(
                20719,
                "package archive contains an unsafe path"
            ));
        }
        if !seen.insert(relative.clone()) {
            return Err(crate::aco_error!(
                20722,
                "package archive contains duplicate path '{}'",
                relative.display()
            ));
        }
        let size = entry.header().size().map_err(|error| {
            crate::aco_error!(20730, "invalid package archive entry size: {error}")
        })?;
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > 256 * 1024 * 1024 {
            return Err(crate::aco_error!(
                20733,
                "package archive expands beyond the 256 MiB extraction limit"
            ));
        }
        let output = destination.join(&relative);
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                crate::aco_error!(20740, "cannot create package archive directory: {error}")
            })?;
        }
        entry.unpack(&output).map_err(|error| {
            crate::aco_error!(
                20744,
                "cannot extract package file '{}': {error}",
                relative.display()
            )
        })?;
    }
    Ok(())
}

fn sha256_file_inner(path: &Path) -> Result<String> {
    let mut file = File::open(path)
        .map_err(|error| crate::aco_error!(20755, "cannot read '{}': {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            crate::aco_error!(20761, "cannot hash '{}': {error}", path.display())
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    sha256_file_inner(path)
}

fn sha256_text(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn get_json(url: &str, token: Option<&str>) -> Result<serde_json::Value> {
    let output = request("GET", url, token, None, None)?;
    parse_json_response(output)
}

fn request_json(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<&serde_json::Value>,
) -> Result<serde_json::Value> {
    let body_text = body.map(serde_json::Value::to_string);
    let output = request(method, url, token, body_text.as_deref(), None)?;
    parse_json_response(output)
}

fn request(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<&str>,
    upload: Option<&Path>,
) -> Result<Vec<u8>> {
    let mut command = Command::new("curl");
    command.args([
        "--silent",
        "--show-error",
        "--location",
        "--fail-with-body",
        "--request",
        method,
    ]);
    if let Some(token) = token {
        // Curl keeps authentication options scoped to the original host when
        // following redirects. A custom Authorization header would be copied
        // to redirected hosts and could disclose registry credentials.
        command.arg("--oauth2-bearer").arg(token);
    }
    if let Some(body) = body {
        command
            .arg("--header")
            .arg("Content-Type: application/json")
            .arg("--data")
            .arg(body);
    }
    if let Some(path) = upload {
        command
            .arg("--header")
            .arg("Content-Type: application/octet-stream")
            .arg("--data-binary")
            .arg(format!("@{}", path.display()));
    }
    let output = command
        .arg(url)
        .output()
        .map_err(|error| crate::aco_error!(20833, "cannot run curl: {error}"))?;
    if !output.status.success() {
        return Err(crate::aco_error!(
            20835,
            "registry request failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

fn parse_json_response(body: Vec<u8>) -> Result<serde_json::Value> {
    if body.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_slice(&body)
        .map_err(|error| crate::aco_error!(20848, "registry returned invalid JSON: {error}"))
}

fn response_data(value: serde_json::Value) -> Result<serde_json::Value> {
    if let Some(error) = value.get("error") {
        return Err(crate::aco_error!(
            20853,
            "registry error: {}",
            error
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown error")
        ));
    }
    Ok(value.get("data").cloned().unwrap_or(value))
}

fn is_github_registry(registry: &Registry) -> bool {
    registry.name == "github" && registry.url == GITHUB_REGISTRY_URL
}

fn github_package_metadata(name: &str) -> Result<serde_json::Value> {
    let url = format!("{GITHUB_REGISTRY_URL}/packages/{}.json", encode(name));
    let body = request("GET", &url, None, None, None)?;
    serde_json::from_slice(&body)
        .map_err(|error| crate::aco_error!(20861, "invalid metadata for package '{name}': {error}"))
}

fn gh_output(args: &[&str]) -> Result<String> {
    let output = Command::new("gh")
        .args(args)
        .output()
        .map_err(|error| crate::aco_error!(20864, "cannot run GitHub CLI (`gh`): {error}"))?;
    if !output.status.success() {
        return Err(crate::aco_error!(
            20866,
            "GitHub CLI failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn publish_to_github(manifest: &Manifest, archive: &Path, checksum: &str) -> Result<String> {
    let tag = format!("{}-v{}", manifest.name, manifest.version);
    let release = serde_json::json!({
        "tag_name": tag,
        "name": format!("{} v{}", manifest.name, manifest.version),
        "body": format!("Alaco package {} v{}\n\nSHA-256: {checksum}", manifest.name, manifest.version),
        "draft": false,
        "prerelease": manifest.version.contains('-')
    });
    let token = token_for(&Registry {
        name: "github".into(),
        url: GITHUB_REGISTRY_URL.into(),
    })?
    .ok_or_else(|| {
        crate::aco_error!(
            20869,
            "GitHub authentication is required; run `gh auth login`"
        )
    })?;
    let mut metadata = match github_package_metadata(&manifest.name) {
        Ok(metadata) => metadata,
        Err(error) if is_not_found(&error) => serde_json::json!({
            "name": manifest.name,
            "description": manifest.metadata.description,
            "repository": manifest.metadata.repository,
            "versions": []
        }),
        Err(error) => return Err(error),
    };
    let versions = metadata
        .get_mut("versions")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(|| crate::aco_error!(20874, "package metadata has an invalid versions list"))?;
    if versions.iter().any(|version| {
        version.get("version").and_then(serde_json::Value::as_str)
            == Some(manifest.version.as_str())
    }) {
        return Err(crate::aco_error!(
            20877,
            "{} v{} is already published",
            manifest.name,
            manifest.version
        ));
    }
    let branch = format!("publish/{}-{}", manifest.name, manifest.version);
    let main_ref = get_json(
        &format!("https://api.github.com/repos/{GITHUB_REGISTRY}/git/ref/heads/main"),
        Some(&token),
    )?;
    let main_sha = main_ref
        .get("object")
        .and_then(|object| object.get("sha"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            crate::aco_error!(20893, "GitHub did not return the registry main commit")
        })?;
    request_json(
        "POST",
        &format!("https://api.github.com/repos/{GITHUB_REGISTRY}/git/refs"),
        Some(&token),
        Some(&serde_json::json!({"ref": format!("refs/heads/{branch}"), "sha": main_sha})),
    )?;
    let api = format!("https://api.github.com/repos/{GITHUB_REGISTRY}/releases");
    let release_response = request_json("POST", &api, Some(&token), Some(&release))?;
    let release_id = release_response
        .get("id")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| crate::aco_error!(20871, "GitHub did not return a release ID"))?;
    let asset_name = format!("{}-{}.tar.gz", manifest.name, manifest.version);
    let asset_path = archive.with_file_name(&asset_name);
    fs::copy(archive, &asset_path).map_err(|error| {
        crate::aco_error!(20895, "cannot prepare GitHub release asset: {error}")
    })?;
    let upload_url = format!(
        "https://uploads.github.com/repos/{GITHUB_REGISTRY}/releases/{release_id}/assets?name={}",
        encode(&asset_name)
    );
    let upload_result = request("POST", &upload_url, Some(&token), None, Some(&asset_path));
    let _ = fs::remove_file(&asset_path);
    upload_result?;
    let download =
        format!("https://github.com/{GITHUB_REGISTRY}/releases/download/{tag}/{asset_name}");
    versions.push(serde_json::json!({
        "version": manifest.version,
        "sha256": checksum,
        "download": download,
        "yanked": false
    }));
    versions.sort_by(|left, right| {
        let left = left
            .get("version")
            .and_then(serde_json::Value::as_str)
            .and_then(|version| semver::Version::parse(version).ok());
        let right = right
            .get("version")
            .and_then(serde_json::Value::as_str)
            .and_then(|version| semver::Version::parse(version).ok());
        left.cmp(&right)
    });
    let latest = versions
        .iter()
        .filter_map(|version| {
            let raw = version.get("version")?.as_str()?;
            Some((semver::Version::parse(raw).ok()?, raw))
        })
        .max_by(|left, right| left.0.cmp(&right.0))
        .map(|(_, version)| version.to_owned())
        .ok_or_else(|| crate::aco_error!(20890, "package metadata has no valid releases"))?;
    metadata["latest"] = serde_json::Value::String(latest.clone());
    metadata["description"] =
        serde_json::Value::String(manifest.metadata.description.clone().unwrap_or_default());
    metadata["repository"] =
        serde_json::Value::String(manifest.metadata.repository.clone().unwrap_or_default());
    let package_json = serde_json::to_string_pretty(&metadata)
        .map_err(|error| crate::aco_error!(20879, "cannot serialize package metadata: {error}"))?;
    github_write_file(
        &format!("packages/{}.json", manifest.name),
        &package_json,
        &format!("Publish {} v{}", manifest.name, manifest.version),
        &branch,
        &token,
    )?;

    let mut index = match request(
        "GET",
        &format!("{GITHUB_REGISTRY_URL}/index.json"),
        None,
        None,
        None,
    ) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap_or_else(|_| serde_json::json!({"packages": []})),
        Err(error) if error.to_string().contains("404") => serde_json::json!({"packages": []}),
        Err(error) => return Err(error),
    };
    let packages = index["packages"].as_array_mut().ok_or_else(|| {
        crate::aco_error!(20882, "GitHub registry index has an invalid packages list")
    })?;
    let summary = serde_json::json!({
        "name": manifest.name,
        "latest": latest,
        "description": manifest.metadata.description.clone().unwrap_or_default()
    });
    if let Some(existing) = packages.iter_mut().find(|entry| {
        entry.get("name").and_then(serde_json::Value::as_str) == Some(manifest.name.as_str())
    }) {
        *existing = summary;
    } else {
        packages.push(summary);
    }
    packages.sort_by(|left, right| {
        left.get("name")
            .and_then(serde_json::Value::as_str)
            .cmp(&right.get("name").and_then(serde_json::Value::as_str))
    });
    let index_json = serde_json::to_string_pretty(&index)
        .map_err(|error| crate::aco_error!(20885, "cannot serialize registry index: {error}"))?;
    github_write_file(
        "index.json",
        &index_json,
        "Update package index",
        &branch,
        &token,
    )?;
    let pull_request = request_json(
        "POST",
        &format!("https://api.github.com/repos/{GITHUB_REGISTRY}/pulls"),
        Some(&token),
        Some(&serde_json::json!({
            "title": format!("Publish {} v{}", manifest.name, manifest.version),
            "head": branch,
            "base": "main",
            "body": format!("Publish {} v{} to the Alaco package registry.\n\nSHA-256: {checksum}", manifest.name, manifest.version)
        })),
    )?;
    pull_request
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            crate::aco_error!(20896, "GitHub did not return the registry pull request URL")
        })
}

fn github_write_file(
    path: &str,
    content: &str,
    message: &str,
    branch: &str,
    token: &str,
) -> Result<()> {
    let url = format!("https://api.github.com/repos/{GITHUB_REGISTRY}/contents/{path}");
    let read_url = format!("{url}?ref={}", encode(branch));
    let existing = match get_json(&read_url, Some(token)) {
        Ok(value) => Some(value),
        Err(error) if is_not_found(&error) => None,
        Err(error) => return Err(error),
    };
    let encoded = Command::new("base64")
        .arg("-i")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            child
                .stdin
                .take()
                .expect("base64 stdin")
                .write_all(content.as_bytes())?;
            child.wait_with_output()
        })
        .map_err(|error| crate::aco_error!(20888, "cannot encode registry metadata: {error}"))?;
    if !encoded.status.success() {
        return Err(crate::aco_error!(
            20897,
            "base64 could not encode registry metadata: {}",
            String::from_utf8_lossy(&encoded.stderr).trim()
        ));
    }
    let mut body = serde_json::json!({"message": message, "content": String::from_utf8_lossy(&encoded.stdout).trim(), "branch": branch});
    if let Some(sha) = existing.and_then(|value| {
        value
            .get("sha")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    }) {
        body["sha"] = serde_json::Value::String(sha);
    }
    request_json("PUT", &url, Some(token), Some(&body))?;
    Ok(())
}

fn is_not_found(error: &miette::Report) -> bool {
    error.to_string().contains("404")
}

fn default_registry() -> Result<Registry> {
    if let Some(name) = std::env::var_os("ALACO_REGISTRY") {
        return registry_by_name(&name.to_string_lossy());
    }
    let config = load_config()?;
    registry_by_name(config.default.as_deref().unwrap_or("github"))
}

pub fn default_registry_name() -> Result<String> {
    Ok(default_registry()?.name)
}

fn registry_by_name(name: &str) -> Result<Registry> {
    if name == "github" {
        return Ok(Registry {
            name: "github".into(),
            url: GITHUB_REGISTRY_URL.into(),
        });
    }
    let config = load_config()?;
    let url = config.registries.get(name).ok_or_else(|| {
        crate::aco_error!(
            20881,
            "registry '{name}' is not configured; run `alaco pkg registry add {name} <https-url>`"
        )
    })?;
    if !super::valid_registry_url(url) {
        return Err(crate::aco_error!(
            20886,
            "registry '{name}' has an invalid URL; use HTTPS or a loopback HTTP URL"
        ));
    }
    Ok(Registry {
        name: name.to_owned(),
        url: url.clone(),
    })
}

fn load_config() -> Result<Config> {
    let path = config_path()?;
    if !path.is_file() {
        return Ok(Config::default());
    }
    let source = fs::read_to_string(&path).map_err(|error| {
        crate::aco_error!(
            20902,
            "cannot read registry config '{}': {error}",
            path.display()
        )
    })?;
    let value: toml::Value = toml::from_str(&source)
        .map_err(|error| crate::aco_error!(20905, "invalid registry config: {error}"))?;
    let registries = value
        .get("registries")
        .and_then(toml::Value::as_table)
        .map(|table| {
            table
                .iter()
                .filter_map(|(name, value)| {
                    value.as_str().map(|url| (name.clone(), url.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Config {
        default: value
            .get("default-registry")
            .and_then(toml::Value::as_str)
            .map(str::to_owned),
        registries,
    })
}

fn config_path() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
        crate::aco_error!(20930, "HOME is not set; cannot locate Alaco configuration")
    })?;
    Ok(home.join(".config/alaco/config.toml"))
}

fn cache_root() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("XDG_CACHE_HOME") {
        return Ok(PathBuf::from(path).join("alaco"));
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| crate::aco_error!(20940, "HOME is not set; cannot locate package cache"))?;
    #[cfg(target_os = "macos")]
    {
        Ok(home.join("Library/Caches/alaco"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(home.join(".cache/alaco"))
    }
}

pub fn cache_directory() -> Result<PathBuf> {
    cache_root()
}

pub fn verify_installed_integrity(package_root: &Path) -> Result<()> {
    let metadata_path = package_root.join(".alaco-source.json");
    if !metadata_path.is_file() {
        return Ok(());
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(&metadata_path).map_err(|error| {
            crate::aco_error!(20962, "cannot read package source metadata: {error}")
        })?)
        .map_err(|error| crate::aco_error!(20964, "invalid package source metadata: {error}"))?;
    let expected = metadata
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| crate::aco_error!(20968, "package source metadata has no checksum"))?;
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(crate::aco_error!(
            20970,
            "package source metadata contains an invalid SHA-256 checksum"
        ));
    }
    let expected_files = metadata
        .get("files")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| {
            crate::aco_error!(20978,
                "installed package has no file integrity manifest; reinstall it with `alaco pkg update`"
            )
        })?;
    let actual_files = installed_file_checksums(package_root)?;
    if expected_files.len() != actual_files.len()
        || expected_files.iter().any(|(path, digest)| {
            actual_files.get(path).is_none_or(|actual| {
                digest
                    .as_str()
                    .is_none_or(|expected| !actual.eq_ignore_ascii_case(expected))
            })
        })
    {
        return Err(crate::aco_error!(
            20992,
            "installed package '{}' failed file integrity verification",
            package_root.display()
        ));
    }
    let archive = cache_root()?.join("archives").join(expected);
    if archive.is_file() {
        let actual = sha256_file(&archive)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(crate::aco_error!(
                21001,
                "cached archive for '{}' failed SHA-256 verification",
                package_root.display()
            ));
        }
    }
    let manifest = Manifest::load(&package_root.join("Alaco.toml"))?;
    if metadata.get("version").and_then(serde_json::Value::as_str)
        != Some(manifest.version.as_str())
    {
        return Err(crate::aco_error!(
            21011,
            "installed package version does not match its registry source metadata"
        ));
    }
    Ok(())
}

fn installed_file_checksums(package_root: &Path) -> Result<BTreeMap<String, String>> {
    fn collect(root: &Path, directory: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
        let mut entries = fs::read_dir(directory)
            .map_err(|error| {
                crate::aco_error!(21021, "cannot read installed package files: {error}")
            })?
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|error| {
                crate::aco_error!(21024, "cannot enumerate installed package files: {error}")
            })?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name();
            if (directory == root && name == ".alaco-source.json") || name == ".alaco" {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).map_err(|error| {
                crate::aco_error!(21034, "cannot inspect installed package file: {error}")
            })?;
            if metadata.file_type().is_symlink() {
                return Err(crate::aco_error!(
                    21037,
                    "installed package contains an unexpected symbolic link: '{}'",
                    path.display()
                ));
            }
            if metadata.is_dir() {
                collect(root, &path, files)?;
            } else if metadata.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .expect("walked beneath installed package root")
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&path).map_err(|error| {
                    crate::aco_error!(
                        21051,
                        "cannot read installed package file '{}': {error}",
                        path.display()
                    )
                })?;
                files.insert(relative, format!("{:x}", Sha256::digest(bytes)));
            }
        }
        Ok(())
    }

    let mut files = BTreeMap::new();
    collect(package_root, package_root, &mut files)?;
    Ok(files)
}

/// Check installed package versions against advisory feeds exposed by the
/// configured registries. Returns `None` when no feed is available.
pub fn audit_advisories(packages: &[(String, String)]) -> Result<Option<bool>> {
    let config = load_config()?;
    if config.registries.is_empty() {
        return Ok(None);
    }
    let mut feed_available = false;
    let mut high_severity = false;
    for (name, url) in config.registries {
        let registry = Registry { name, url };
        let cache = cache_root()?.join("advisories");
        fs::create_dir_all(&cache)
            .map_err(|error| crate::aco_error!(21080, "cannot create advisory cache: {error}"))?;
        let cache_file = cache.join(format!("{}.json", sha256_text(&registry.url)));
        let feed = if std::env::var_os("ALACO_OFFLINE").is_some() {
            if !cache_file.is_file() {
                continue;
            }
            read_release(&cache_file)?
        } else {
            match get_json(
                &format!("{}/advisories", registry.url),
                token_for(&registry)?.as_deref(),
            ) {
                Ok(value) => {
                    let data = response_data(value)?;
                    fs::write(
                        &cache_file,
                        serde_json::to_vec(&data).expect("advisory JSON serializes"),
                    )
                    .map_err(|error| {
                        crate::aco_error!(21098, "cannot cache advisory feed: {error}")
                    })?;
                    data
                }
                Err(_) if cache_file.is_file() => read_release(&cache_file)?,
                Err(_) => continue,
            }
        };
        let advisories = feed
            .get("advisories")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                crate::aco_error!(
                    21109,
                    "registry '{}' returned an invalid advisory feed",
                    registry.name
                )
            })?;
        feed_available = true;
        for advisory in advisories {
            let Some(package) = advisory.get("package").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(affected) = advisory.get("affected").and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let Ok(requirement) = semver::VersionReq::parse(affected) else {
                continue;
            };
            for (installed_name, installed_version) in packages {
                if installed_name != package {
                    continue;
                }
                let Ok(version) = semver::Version::parse(installed_version) else {
                    continue;
                };
                if !requirement.matches(&version) {
                    continue;
                }
                let id = advisory
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("ALACO-UNKNOWN");
                let severity = advisory
                    .get("severity")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown");
                let summary = advisory
                    .get("summary")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("No summary provided");
                println!("  {severity:<8} {id}: {package} {installed_version} — {summary}");
                if matches!(severity.to_ascii_lowercase().as_str(), "critical" | "high") {
                    high_severity = true;
                }
            }
        }
    }
    Ok(feed_available.then_some(high_severity))
}

/// Start a small self-hosted registry service. Production deployments should
/// terminate TLS at a reverse proxy and set ALACO_REGISTRY_TOKEN securely.
pub fn serve(root: &Path, bind: &str) -> Result<()> {
    let token = std::env::var("ALACO_REGISTRY_TOKEN").map_err(|_| {
        crate::aco_error!(
            21162,
            "set ALACO_REGISTRY_TOKEN before starting the registry"
        )
    })?;
    if token.len() < 24 {
        return Err(crate::aco_error!(
            21164,
            "ALACO_REGISTRY_TOKEN must contain at least 24 characters"
        ));
    }
    let addresses = bind
        .to_socket_addrs()
        .map_err(|error| {
            crate::aco_error!(21170, "invalid registry bind address '{bind}': {error}")
        })?
        .collect::<Vec<_>>();
    if addresses.is_empty() || addresses.iter().any(|address| !address.ip().is_loopback()) {
        return Err(crate::aco_error!(
            21173,
            "the built-in registry only binds to loopback addresses; use a local TLS reverse proxy for remote access"
        ));
    }
    fs::create_dir_all(root.join("packages"))
        .and_then(|()| fs::create_dir_all(root.join("archives")))
        .and_then(|()| fs::create_dir_all(root.join("owners")))
        .map_err(|error| {
            crate::aco_error!(
                21181,
                "cannot initialize registry storage '{}': {error}",
                root.display()
            )
        })?;
    let listener = TcpListener::bind(bind)
        .map_err(|error| crate::aco_error!(21187, "cannot bind registry to '{bind}': {error}"))?;
    println!("Alaco registry listening on http://{bind}/api/v1");
    println!("Storage: {}", root.display());
    println!("Use a TLS reverse proxy before exposing this service outside localhost.");
    for connection in listener.incoming() {
        match connection {
            Ok(stream) => {
                if let Err(error) = handle_registry_connection(stream, root, &token) {
                    eprintln!("registry request error: {error}");
                }
            }
            Err(error) => eprintln!("registry connection error: {error}"),
        }
    }
    Ok(())
}

fn handle_registry_connection(
    mut stream: TcpStream,
    root: &Path,
    token: &str,
) -> std::io::Result<()> {
    use std::io::Read;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut request = Vec::new();
    let mut buffer = [0u8; 8192];
    let header_end = loop {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        request.extend_from_slice(&buffer[..read]);
        if request.len() > 64 * 1024 {
            return write_http(
                &mut stream,
                431,
                "application/json",
                br#"{"error":{"message":"request headers too large"}}"#,
            );
        }
        if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let header_text = String::from_utf8_lossy(&request[..header_end]).into_owned();
    let mut lines = header_text.split("\r\n");
    let Some(request_line) = lines.next() else {
        return write_http(&mut stream, 400, "application/json", b"{}");
    };
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or("");
    let target = request_parts.next().unwrap_or("");
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > 64 * 1024 * 1024 {
        return write_http(
            &mut stream,
            413,
            "application/json",
            br#"{"error":{"message":"package archive exceeds 64 MiB"}}"#,
        );
    }
    let body_start = header_end;
    while request.len().saturating_sub(body_start) < content_length {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return write_http(
                &mut stream,
                400,
                "application/json",
                br#"{"error":{"message":"incomplete request body"}}"#,
            );
        }
        request.extend_from_slice(&buffer[..read]);
    }
    let body = &request[body_start..body_start + content_length];
    let authenticated = headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        == Some(token);
    let path_and_query = target.strip_prefix("/api/v1").unwrap_or(target);
    let (path, query) = path_and_query
        .split_once('?')
        .unwrap_or((path_and_query, ""));
    let segments = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(decode)
        .collect::<Vec<_>>();

    if method == "GET" && segments.as_slice() == ["whoami"] {
        if !authenticated {
            return json_error(&mut stream, 401, "invalid or missing registry token");
        }
        let username =
            std::env::var("ALACO_REGISTRY_USER").unwrap_or_else(|_| "registry-user".to_owned());
        return json_ok(&mut stream, 200, serde_json::json!({"username": username}));
    }
    if method == "GET" && segments.as_slice() == ["advisories"] {
        let path = root.join("advisories.json");
        let advisories = match read_release(&path) {
            Ok(value) => value,
            Err(_) => return json_error(&mut stream, 404, "no advisory database is configured"),
        };
        return json_ok(&mut stream, 200, advisories);
    }
    if method == "GET" && segments.as_slice() == ["packages"] {
        let query = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("q="))
            .map(decode)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut packages = Vec::new();
        let package_dir = root.join("packages");
        if let Ok(entries) = fs::read_dir(package_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let versions = release_files(&entry.path());
                let Some(latest) = versions.last() else {
                    continue;
                };
                let metadata =
                    read_release(&entry.path().join(format!("{latest}.json"))).unwrap_or_default();
                let description = metadata
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if query.is_empty()
                    || name.to_ascii_lowercase().contains(&query)
                    || description.to_ascii_lowercase().contains(&query)
                {
                    packages.push(serde_json::json!({"name": name, "latest": latest, "description": description}));
                }
            }
        }
        return json_ok(&mut stream, 200, serde_json::json!({"packages": packages}));
    }
    if segments.len() >= 2 && segments[0] == "packages" {
        let name = &segments[1];
        if !valid_segment(name) {
            return json_error(&mut stream, 400, "invalid package name");
        }
        let package_dir = root.join("packages").join(name);
        if segments.len() == 2 && method == "GET" {
            if !package_dir.is_dir() {
                return json_error(&mut stream, 404, "package not found");
            }
            let versions = release_files(&package_dir);
            let releases = versions
                .iter()
                .filter_map(|version| {
                    read_release(&package_dir.join(format!("{version}.json"))).ok()
                })
                .collect::<Vec<_>>();
            let latest = releases
                .last()
                .and_then(|release| release.get("version"))
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let description = releases
                .last()
                .and_then(|release| release.get("description"))
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            return json_ok(
                &mut stream,
                200,
                serde_json::json!({"name": name, "latest": latest, "description": description, "versions": releases}),
            );
        }
        if segments.len() == 3 && segments[2] == "owners" {
            if !package_dir.is_dir() {
                return json_error(&mut stream, 404, "package not found");
            }
            let owners_path = root.join("owners").join(format!("{name}.json"));
            if method == "GET" {
                if !authenticated {
                    return json_error(&mut stream, 401, "authentication required");
                }
                let owners = read_release(&owners_path)
                    .unwrap_or_else(|_| serde_json::json!({"owners": []}));
                return json_ok(&mut stream, 200, owners);
            }
            if method == "POST" {
                if !authenticated {
                    return json_error(&mut stream, 401, "authentication required");
                }
                let value: serde_json::Value = match serde_json::from_slice(body) {
                    Ok(value) => value,
                    Err(_) => return json_error(&mut stream, 400, "invalid JSON body"),
                };
                let Some(user) = value
                    .get("username")
                    .and_then(serde_json::Value::as_str)
                    .filter(|user| valid_segment(user))
                else {
                    return json_error(&mut stream, 400, "invalid owner username");
                };
                let mut owners = read_release(&owners_path)
                    .unwrap_or_else(|_| serde_json::json!({"owners": []}));
                let list = owners["owners"]
                    .as_array_mut()
                    .expect("owners array initialized");
                if !list.iter().any(|entry| entry.as_str() == Some(user)) {
                    list.push(serde_json::Value::String(user.to_owned()));
                }
                if let Err(error) = write_json(&owners_path, &owners) {
                    return json_error(&mut stream, 500, &error.to_string());
                }
                return json_ok(&mut stream, 200, owners);
            }
        }
        if segments.len() == 4 && segments[2] == "owners" && method == "DELETE" {
            if !authenticated {
                return json_error(&mut stream, 401, "authentication required");
            }
            if !package_dir.is_dir() {
                return json_error(&mut stream, 404, "package not found");
            }
            let owners_path = root.join("owners").join(format!("{name}.json"));
            let mut owners =
                read_release(&owners_path).unwrap_or_else(|_| serde_json::json!({"owners": []}));
            let list = owners["owners"]
                .as_array_mut()
                .expect("owners array initialized");
            if list.len() <= 1 {
                return json_error(&mut stream, 409, "cannot remove the final package owner");
            }
            if !list
                .iter()
                .any(|entry| entry.as_str() == Some(segments[3].as_str()))
            {
                return json_error(&mut stream, 404, "package owner not found");
            }
            list.retain(|entry| entry.as_str() != Some(segments[3].as_str()));
            if let Err(error) = write_json(&owners_path, &owners) {
                return json_error(&mut stream, 500, &error.to_string());
            }
            return json_ok(&mut stream, 200, owners);
        }
        if segments.len() == 4 && segments[3] == "download" && method == "GET" {
            if semver::Version::parse(&segments[2]).is_err() {
                return json_error(&mut stream, 400, "invalid semantic version");
            }
            let release_path = package_dir.join(format!("{}.json", segments[2]));
            let metadata = match read_release(&release_path) {
                Ok(value) => value,
                Err(_) => return json_error(&mut stream, 404, "release not found"),
            };
            let Some(checksum) = metadata.get("sha256").and_then(serde_json::Value::as_str) else {
                return json_error(&mut stream, 500, "release checksum missing");
            };
            let archive_path = root.join("archives").join(format!("{checksum}.tar.gz"));
            let bytes = match fs::read(archive_path) {
                Ok(bytes) => bytes,
                Err(_) => return json_error(&mut stream, 404, "release archive missing"),
            };
            return write_http(&mut stream, 200, "application/gzip", &bytes);
        }
        if segments.len() == 3 && method == "GET" {
            if semver::Version::parse(&segments[2]).is_err() {
                return json_error(&mut stream, 400, "invalid semantic version");
            }
            let release_path = package_dir.join(format!("{}.json", segments[2]));
            return match read_release(&release_path) {
                Ok(metadata) => json_ok(&mut stream, 200, metadata),
                Err(_) => json_error(&mut stream, 404, "release not found"),
            };
        }
        if segments.len() == 3 && method == "POST" {
            if !authenticated {
                return json_error(&mut stream, 401, "authentication required");
            }
            let version = &segments[2];
            if semver::Version::parse(version).is_err() {
                return json_error(&mut stream, 400, "invalid semantic version");
            }
            let Some(digest_header) = headers
                .get("digest")
                .and_then(|value| value.strip_prefix("sha-256="))
            else {
                return json_error(&mut stream, 400, "Digest: sha-256 header is required");
            };
            let actual = format!("{:x}", Sha256::digest(body));
            if !actual.eq_ignore_ascii_case(digest_header) {
                return json_error(&mut stream, 400, "archive digest mismatch");
            }
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let staging = std::env::temp_dir().join(format!("alaco-registry-{stamp}"));
            if let Err(error) = fs::create_dir_all(&staging)
                .and_then(|()| fs::write(staging.join("upload.tar.gz"), body))
            {
                return json_error(&mut stream, 500, &error.to_string());
            }
            if let Err(error) =
                unpack_archive(&staging.join("upload.tar.gz"), &staging.join("package"))
            {
                let _ = fs::remove_dir_all(&staging);
                return json_error(&mut stream, 400, &error.to_string());
            }
            let manifest = match Manifest::load(&staging.join("package/Alaco.toml")) {
                Ok(manifest) => manifest,
                Err(error) => {
                    let _ = fs::remove_dir_all(&staging);
                    return json_error(&mut stream, 400, &error.to_string());
                }
            };
            if manifest.name != *name || manifest.version != *version {
                let _ = fs::remove_dir_all(&staging);
                return json_error(
                    &mut stream,
                    400,
                    "archive package identity does not match release URL",
                );
            }
            let destination = package_dir.join(format!("{version}.json"));
            if destination.exists() {
                let previous = read_release(&destination).unwrap_or_default();
                let _ = fs::remove_dir_all(&staging);
                if previous.get("sha256").and_then(serde_json::Value::as_str)
                    == Some(actual.as_str())
                {
                    return json_ok(&mut stream, 200, previous);
                }
                return json_error(
                    &mut stream,
                    409,
                    "published releases are immutable; this version already exists with different bytes",
                );
            }
            if let Err(error) = fs::create_dir_all(&package_dir)
                .and_then(|()| fs::create_dir_all(root.join("archives")))
            {
                let _ = fs::remove_dir_all(&staging);
                return json_error(&mut stream, 500, &error.to_string());
            }
            let archive_path = root.join("archives").join(format!("{actual}.tar.gz"));
            if !archive_path.exists()
                && let Err(error) = fs::copy(staging.join("upload.tar.gz"), &archive_path)
            {
                let _ = fs::remove_dir_all(&staging);
                return json_error(&mut stream, 500, &error.to_string());
            }
            let metadata = serde_json::json!({
                "name": manifest.name,
                "version": manifest.version,
                "sha256": actual,
                "download": format!("/packages/{name}/{version}/download"),
                "description": manifest.metadata.description,
                "license": manifest.metadata.license,
                "repository": manifest.metadata.repository,
                "authors": manifest.metadata.authors,
                "keywords": manifest.metadata.keywords,
                "readme": manifest.metadata.readme,
            });
            if let Err(error) = write_json(&destination, &metadata) {
                let _ = fs::remove_dir_all(&staging);
                return json_error(&mut stream, 500, &error.to_string());
            }
            let owners_path = root.join("owners").join(format!("{name}.json"));
            if !owners_path.exists() {
                let username = std::env::var("ALACO_REGISTRY_USER")
                    .unwrap_or_else(|_| "registry-user".to_owned());
                let _ = write_json(&owners_path, &serde_json::json!({"owners": [username]}));
            }
            let _ = fs::remove_dir_all(&staging);
            return json_ok(&mut stream, 201, metadata);
        }
    }
    json_error(&mut stream, 404, "route not found")
}

fn release_files(directory: &Path) -> Vec<String> {
    let mut versions = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            entry
                .path()
                .file_stem()
                .and_then(|value| value.to_str())
                .map(str::to_owned)
        })
        .filter(|version| semver::Version::parse(version).is_ok())
        .collect::<Vec<_>>();
    versions.sort_by(|left, right| {
        semver::Version::parse(left)
            .ok()
            .cmp(&semver::Version::parse(right).ok())
    });
    versions
}

fn read_release(path: &Path) -> Result<serde_json::Value> {
    let bytes = fs::read(path).map_err(|error| {
        crate::aco_error!(
            21595,
            "cannot read registry metadata '{}': {error}",
            path.display()
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        crate::aco_error!(
            21601,
            "invalid registry metadata '{}': {error}",
            path.display()
        )
    })
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            crate::aco_error!(21608, "cannot create registry directory: {error}")
        })?;
    }
    fs::write(
        path,
        serde_json::to_vec_pretty(value).expect("registry metadata serializes"),
    )
    .map_err(|error| {
        crate::aco_error!(
            21615,
            "cannot write registry metadata '{}': {error}",
            path.display()
        )
    })
}

fn json_ok(stream: &mut TcpStream, status: u16, data: serde_json::Value) -> std::io::Result<()> {
    let body = serde_json::json!({"data": data}).to_string();
    write_http(stream, status, "application/json", body.as_bytes())
}

fn json_error(stream: &mut TcpStream, status: u16, message: &str) -> std::io::Result<()> {
    let body = serde_json::json!({"error": {"message": message}}).to_string();
    write_http(stream, status, "application/json", body.as_bytes())
}

fn write_http(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && value != "."
        && value != ".."
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(hex) = u8::from_str_radix(&value[index + 1..index + 3], 16)
        {
            output.push(hex);
            index += 3;
            continue;
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn credentials_path() -> Result<PathBuf> {
    Ok(config_path()?.with_file_name("credentials.toml"))
}

fn token_for(registry: &Registry) -> Result<Option<String>> {
    if let Some(token) = std::env::var_os("ALACO_TOKEN") {
        return Ok(Some(token.to_string_lossy().into_owned()));
    }
    if is_github_registry(registry) {
        let output = Command::new("gh").args(["auth", "token"]).output();
        return match output {
            Ok(output) if output.status.success() => {
                let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                Ok((!token.is_empty()).then_some(token))
            }
            Ok(_) => Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(crate::aco_error!(
                21761,
                "cannot read GitHub authentication: {error}"
            )),
        };
    }
    let path = credentials_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let source = fs::read_to_string(&path)
        .map_err(|error| crate::aco_error!(21700, "cannot read registry credentials: {error}"))?;
    let value: toml::Value = toml::from_str(&source)
        .map_err(|error| crate::aco_error!(21702, "invalid registry credentials: {error}"))?;
    Ok(value
        .get(&registry.name)
        .and_then(toml::Value::as_str)
        .map(str::to_owned))
}

fn save_token(registry: &str, token: &str) -> Result<()> {
    let path = credentials_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            crate::aco_error!(21713, "cannot create credential directory: {error}")
        })?;
    }
    let mut values = if path.is_file() {
        let source = fs::read_to_string(&path).map_err(|error| {
            crate::aco_error!(21717, "cannot read registry credentials: {error}")
        })?;
        toml::from_str::<toml::Value>(&source)
            .map_err(|error| crate::aco_error!(21719, "invalid registry credentials: {error}"))?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };
    values
        .as_table_mut()
        .ok_or_else(|| crate::aco_error!(21725, "registry credentials must be a TOML table"))?
        .insert(registry.to_owned(), toml::Value::String(token.to_owned()));
    super::write_atomic(
        &path,
        toml::to_string(&values)
            .expect("credential TOML serializes")
            .as_bytes(),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|error| {
            crate::aco_error!(21737, "cannot protect registry credentials: {error}")
        })?;
    }
    Ok(())
}

fn read_hidden_token() -> Result<String> {
    print!("Registry token: ");
    std::io::stdout()
        .flush()
        .map_err(|error| crate::aco_error!(21746, "cannot flush terminal: {error}"))?;
    let interactive = std::io::stdin().is_terminal();
    if interactive {
        let _ = Command::new("stty").arg("-echo").status();
    }
    let mut token = String::new();
    let read = std::io::stdin().read_line(&mut token);
    if interactive {
        let _ = Command::new("stty").arg("echo").status();
        println!();
    }
    read.map_err(|error| crate::aco_error!(21757, "cannot read registry token: {error}"))?;
    Ok(token.trim().to_owned())
}

fn encode(value: &str) -> String {
    let mut output = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::{
        create_source_archive, decode, encode, handle_registry_connection, is_github_registry,
        registry_by_name, request, sha256_file, valid_segment, verify_installed_integrity,
    };

    #[test]
    fn github_registry_is_builtin_and_uses_the_official_repository() {
        let registry = registry_by_name("github").unwrap();
        assert!(is_github_registry(&registry));
        assert_eq!(
            registry.url,
            "https://raw.githubusercontent.com/alaco-lang/pkg-registry/main"
        );
    }
    use sha2::Digest;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        thread,
    };

    #[test]
    fn url_encoding_keeps_unreserved_bytes_and_escapes_others() {
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
        assert_eq!(encode("geometry-1.2"), "geometry-1.2");
    }

    #[test]
    fn encoded_segments_round_trip_and_reject_path_traversal() {
        assert_eq!(decode("a%20b%2Fc"), "a b/c");
        assert!(valid_segment("alaco-utils"));
        assert!(!valid_segment(".."));
        assert!(!valid_segment("../outside"));
    }

    #[test]
    fn release_metadata_rejects_encoded_path_traversal() {
        let root = std::env::temp_dir().join(format!("alaco-registry-path-{}", std::process::id()));
        std::fs::create_dir_all(root.join("packages/foo")).unwrap();
        let response = send_request(
            &root,
            b"GET /api/v1/packages/foo/..%2F..%2Fowners%2Ffoo HTTP/1.1\r\nHost: localhost\r\n\r\n"
                .to_vec(),
            &[],
        );
        assert!(
            response.starts_with("HTTP/1.1 400 Bad Request"),
            "{response}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn installed_registry_package_files_are_verified_without_the_archive_cache() {
        let root =
            std::env::temp_dir().join(format!("alaco-registry-integrity-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Alaco.toml"),
            "[package]\nname='fixture'\nversion='1.0.0'\nentry='src/lib.aco'\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.aco"), "fn answer() { return 42; }\n").unwrap();
        let digest = format!(
            "{:x}",
            sha2::Sha256::digest(b"fn answer() { return 42; }\n")
        );
        std::fs::write(
            root.join(".alaco-source.json"),
            serde_json::json!({
                "kind": "registry",
                "version": "1.0.0",
                "sha256": "0".repeat(64),
                "files": {"Alaco.toml": format!("{:x}", sha2::Sha256::digest(std::fs::read(root.join("Alaco.toml")).unwrap())), "src/lib.aco": digest}
            })
            .to_string(),
        )
        .unwrap();
        verify_installed_integrity(&root).expect("original installed files should verify");
        std::fs::write(root.join("src/lib.aco"), "fn answer() { return 0; }\n").unwrap();
        assert!(verify_installed_integrity(&root).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registry_whoami_requires_and_accepts_bearer_authentication() {
        let root = std::env::temp_dir().join(format!("alaco-registry-http-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_registry_connection(stream, &server_root, "a-test-token-that-is-long-enough")
                .unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        client.write_all(b"GET /api/v1/whoami HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer a-test-token-that-is-long-enough\r\n\r\n").unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        server.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.contains("registry-user"), "{response}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registry_credentials_are_not_forwarded_to_redirect_hosts() {
        let destination = TcpListener::bind("127.0.0.1:0").unwrap();
        let destination_address = destination.local_addr().unwrap();
        let destination_server = thread::spawn(move || {
            let (mut stream, _) = destination.accept().unwrap();
            let mut request = [0u8; 4096];
            let read = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(!request.to_ascii_lowercase().contains("authorization:"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
        });

        let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
        let redirect_address = redirect.local_addr().unwrap();
        let redirect_server = thread::spawn(move || {
            let (mut stream, _) = redirect.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: http://{destination_address}/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });

        let body = request(
            "GET",
            &format!("http://{redirect_address}/start"),
            Some("registry-secret-token"),
            None,
            None,
        )
        .expect("redirected request should succeed");
        assert_eq!(body, b"ok");
        redirect_server.join().unwrap();
        destination_server.join().unwrap();
    }

    #[test]
    fn registry_rejects_mutable_republication_of_an_existing_release() {
        let root =
            std::env::temp_dir().join(format!("alaco-registry-publish-{}", std::process::id()));
        let source = root.join("source");
        std::fs::create_dir_all(source.join("src")).unwrap();
        std::fs::write(
            source.join("Alaco.toml"),
            "[package]\nname='fixture'\nversion='1.0.0'\nentry='src/lib.aco'\n",
        )
        .unwrap();
        std::fs::write(source.join("src/lib.aco"), "fn answer() { return 42; }\n").unwrap();
        let archive = create_source_archive(&source, "fixture", "1.0.0").unwrap();
        let first_bytes = std::fs::read(&archive).unwrap();
        let first_digest = sha256_file(&archive).unwrap();
        let repeated_archive = create_source_archive(&source, "fixture", "1.0.0").unwrap();
        assert_eq!(sha256_file(&repeated_archive).unwrap(), first_digest);
        let data = root.join("registry");
        let first = send_request(
            &data,
            format!(
                "POST /api/v1/packages/fixture/1.0.0 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer test-token\r\nContent-Type: application/gzip\r\nDigest: sha-256={first_digest}\r\nContent-Length: {}\r\n\r\n",
                first_bytes.len()
            )
            .into_bytes(),
            &first_bytes,
        );
        assert!(first.starts_with("HTTP/1.1 201 Created"), "{first}");

        std::fs::write(source.join("src/lib.aco"), "fn answer() { return 43; }\n").unwrap();
        let second_archive = create_source_archive(&source, "fixture", "1.0.0").unwrap();
        let second_bytes = std::fs::read(&second_archive).unwrap();
        let second_digest = sha256_file(&second_archive).unwrap();
        let second = send_request(
            &data,
            format!(
                "POST /api/v1/packages/fixture/1.0.0 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer test-token\r\nContent-Type: application/gzip\r\nDigest: sha-256={second_digest}\r\nContent-Length: {}\r\n\r\n",
                second_bytes.len()
            )
            .into_bytes(),
            &second_bytes,
        );
        assert!(second.starts_with("HTTP/1.1 409 Conflict"), "{second}");
        std::fs::remove_file(second_archive).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    fn send_request(root: &std::path::Path, mut headers: Vec<u8>, body: &[u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let root = root.to_path_buf();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_registry_connection(stream, &root, "test-token").unwrap();
        });
        headers.extend_from_slice(body);
        let mut client = TcpStream::connect(address).unwrap();
        client.write_all(&headers).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        server.join().unwrap();
        response
    }
}
