use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use miette::Result;

#[derive(Debug, Clone)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub entry: PathBuf,
    pub dependencies: BTreeMap<String, DependencySpec>,
    pub dev_dependencies: BTreeMap<String, DependencySpec>,
    pub features: BTreeMap<String, Vec<String>>,
    pub metadata: PackageMetadata,
    pub workspace: Option<WorkspaceConfig>,
    pub patches: BTreeMap<String, BTreeMap<String, DependencySpec>>,
    pub overrides: BTreeMap<String, DependencySpec>,
    pub activated_features: Vec<String>,
    pub use_default_features: bool,
    pub build: BuildConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencySpec {
    pub version: Option<String>,
    pub path: Option<String>,
    pub git: Option<String>,
    pub rev: Option<String>,
    pub branch: Option<String>,
    pub tag: Option<String>,
    pub registry: Option<String>,
    pub optional: bool,
    pub default_features: bool,
    pub features: Vec<String>,
    pub workspace: bool,
}

impl Default for DependencySpec {
    fn default() -> Self {
        Self {
            version: None,
            path: None,
            git: None,
            rev: None,
            branch: None,
            tag: None,
            registry: None,
            optional: false,
            default_features: true,
            features: Vec::new(),
            workspace: false,
        }
    }
}

impl DependencySpec {
    pub fn display_description(&self) -> String {
        let mut fields = Vec::new();
        for (key, value) in [
            ("git", self.git.as_ref()),
            ("path", self.path.as_ref()),
            ("version", self.version.as_ref()),
            ("registry", self.registry.as_ref()),
            ("branch", self.branch.as_ref()),
            ("tag", self.tag.as_ref()),
            ("rev", self.rev.as_ref()),
        ] {
            if let Some(value) = value {
                fields.push(format!("{key} = {}", toml::Value::String(value.clone())));
            }
        }
        if self.optional {
            fields.push("optional = true".to_owned());
        }
        if !self.default_features {
            fields.push("default-features = false".to_owned());
        }
        if !self.features.is_empty() {
            fields.push(format!("features = {:?}", self.features));
        }
        if self.workspace {
            fields.push("workspace = true".to_owned());
        }
        if fields.len() == 1 && self.version.is_some() && self.registry.is_none() && !self.optional
        {
            return toml::Value::String(self.version.clone().unwrap()).to_string();
        }
        if fields.is_empty() {
            return String::new();
        }
        format!("{{ {} }}", fields.join(", "))
    }
}

#[derive(Debug, Clone, Default)]
pub struct PackageMetadata {
    pub description: Option<String>,
    pub license: Option<String>,
    pub repository: Option<String>,
    pub readme: Option<String>,
    pub authors: Vec<String>,
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceConfig {
    pub members: Vec<String>,
    pub exclude: Vec<String>,
    pub default_members: Vec<String>,
    pub resolver: String,
    pub dependencies: BTreeMap<String, DependencySpec>,
}

#[derive(Debug, Clone)]
pub struct BuildConfig {
    pub target: String,
    pub backend: String,
    pub compiler: String,
    pub flags: Vec<String>,
    pub cache: bool,
    pub source_map: bool,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            target: "native".to_owned(),
            backend: "cpp".to_owned(),
            compiler: "clang++".to_owned(),
            flags: Vec::new(),
            cache: true,
            source_map: false,
        }
    }
}

impl Manifest {
    /// Return dependencies after applying package-local patches and overrides.
    pub fn effective_dependencies(&self) -> BTreeMap<String, DependencySpec> {
        self.active_dependencies(self.apply_patches(self.dependencies.clone()))
    }

    pub fn effective_dev_dependencies(&self) -> BTreeMap<String, DependencySpec> {
        self.active_dependencies(self.apply_patches(self.dev_dependencies.clone()))
    }

    pub fn effective_all_dependencies(&self) -> BTreeMap<String, DependencySpec> {
        let mut dependencies = self.apply_patches(self.dependencies.clone());
        dependencies.extend(self.apply_patches(self.dev_dependencies.clone()));
        dependencies
    }

    pub fn validate_requested_features(&self, requested: &[String]) -> Result<()> {
        for feature in requested {
            if !self.features.contains_key(feature)
                && !self
                    .dependencies
                    .get(feature)
                    .is_some_and(|spec| spec.optional)
                && !self
                    .dev_dependencies
                    .get(feature)
                    .is_some_and(|spec| spec.optional)
            {
                return Err(crate::aco_error!(
                    70169,
                    "package '{}' does not define feature '{feature}'",
                    self.name
                ));
            }
        }
        Ok(())
    }

    fn active_dependencies(
        &self,
        dependencies: BTreeMap<String, DependencySpec>,
    ) -> BTreeMap<String, DependencySpec> {
        let suffix = self.name.replace('-', "_").to_ascii_uppercase();
        let requested = std::env::var_os(format!("ALACO_FEATURES_{suffix}"))
            .map(|value| {
                value
                    .to_string_lossy()
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| self.activated_features.clone());
        self.active_dependencies_for(
            dependencies,
            &requested,
            std::env::var_os(format!("ALACO_ALL_FEATURES_{suffix}")).is_some(),
            std::env::var_os(format!("ALACO_NO_DEFAULT_FEATURES_{suffix}")).is_some()
                || !self.use_default_features,
        )
    }

    fn active_dependencies_for(
        &self,
        mut dependencies: BTreeMap<String, DependencySpec>,
        requested_features: &[String],
        all_features: bool,
        no_default_features: bool,
    ) -> BTreeMap<String, DependencySpec> {
        let mut enabled = BTreeSet::new();
        if all_features {
            enabled.extend(self.features.keys().cloned());
        } else {
            if !no_default_features && self.features.contains_key("default") {
                enabled.insert("default".to_owned());
            }
            enabled.extend(requested_features.iter().cloned());
        }
        let mut active_dependencies = BTreeSet::new();
        if all_features {
            active_dependencies.extend(
                self.dependencies
                    .iter()
                    .chain(self.dev_dependencies.iter())
                    .filter(|(_, spec)| spec.optional)
                    .map(|(name, _)| name.clone()),
            );
        }
        let mut pending = enabled.into_iter().collect::<Vec<_>>();
        let mut visited = BTreeSet::new();
        while let Some(feature) = pending.pop() {
            if !visited.insert(feature.clone()) {
                continue;
            }
            if let Some(activations) = self.features.get(&feature) {
                for activation in activations {
                    if let Some(name) = activation.strip_prefix("dep:") {
                        active_dependencies.insert(name.to_owned());
                    } else if let Some((name, _)) = activation.split_once('/') {
                        active_dependencies.insert(name.trim_end_matches('?').to_owned());
                    } else if self.features.contains_key(activation) {
                        pending.push(activation.clone());
                    } else if self
                        .dependencies
                        .get(activation)
                        .is_some_and(|spec| spec.optional)
                        || self
                            .dev_dependencies
                            .get(activation)
                            .is_some_and(|spec| spec.optional)
                    {
                        active_dependencies.insert(activation.clone());
                    }
                }
            } else if dependencies.get(&feature).is_some_and(|spec| spec.optional) {
                active_dependencies.insert(feature);
            } else {
                // Unknown features are diagnosed by the package CLI; keeping
                // unrelated optional dependencies disabled is deterministic.
            }
        }
        dependencies.retain(|name, spec| !spec.optional || active_dependencies.contains(name));
        dependencies
    }

    fn apply_patches(
        &self,
        mut dependencies: BTreeMap<String, DependencySpec>,
    ) -> BTreeMap<String, DependencySpec> {
        for (name, spec) in &dependencies.clone() {
            let registry = spec.registry.as_deref().unwrap_or("default");
            if let Some(patch) = self
                .patches
                .get(registry)
                .and_then(|patches| patches.get(name))
            {
                dependencies.insert(name.clone(), patch.clone());
            }
        }
        for (name, spec) in &self.overrides {
            if dependencies.contains_key(name) {
                dependencies.insert(name.clone(), spec.clone());
            }
        }
        dependencies
    }

    pub fn load(path: &Path) -> Result<Self> {
        let source = fs::read_to_string(path).map_err(|error| {
            crate::aco_error!(
                70290,
                "cannot read package manifest '{}': {error}",
                path.display()
            )
        })?;
        let manifest_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut manifest = Self::parse(&source, path)?;
        let feature_path = manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".alaco/features.json");
        if feature_path.is_file() {
            let bytes = fs::read(&feature_path).map_err(|error| {
                crate::aco_error!(
                    70300,
                    "cannot read dependency feature settings '{}': {error}",
                    feature_path.display()
                )
            })?;
            let features: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
                crate::aco_error!(70306, "invalid dependency feature settings: {error}")
            })?;
            if let Some(values) = features
                .get("features")
                .and_then(serde_json::Value::as_array)
            {
                manifest.activated_features = values
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect();
            }
            if let Some(value) = features
                .get("default_features")
                .and_then(serde_json::Value::as_bool)
            {
                manifest.use_default_features = value;
            }
        }
        let inherited = manifest
            .dependencies
            .iter()
            .filter(|(_, spec)| spec.workspace)
            .map(|(name, spec)| (name.clone(), spec.clone()))
            .collect::<Vec<_>>();
        if !inherited.is_empty() {
            let mut directory = manifest_path.parent().unwrap_or_else(|| Path::new("."));
            let mut workspace_dependencies = None;
            let mut workspace_root = None;
            loop {
                let candidate = directory.join("Alaco.toml");
                if candidate != manifest_path && candidate.is_file() {
                    let root_source = fs::read_to_string(&candidate).map_err(|error| {
                        crate::aco_error!(
                            70339,
                            "cannot read workspace manifest '{}': {error}",
                            candidate.display()
                        )
                    })?;
                    let root_manifest = Self::parse(&root_source, &candidate)?;
                    if let Some(workspace) = root_manifest.workspace {
                        workspace_dependencies = Some(workspace.dependencies);
                        workspace_root = Some(
                            candidate
                                .parent()
                                .filter(|parent| !parent.as_os_str().is_empty())
                                .unwrap_or_else(|| Path::new("."))
                                .canonicalize()
                                .map_err(|error| {
                                    crate::aco_error!(
                                        70354,
                                        "cannot resolve workspace root '{}': {error}",
                                        candidate.display()
                                    )
                                })?,
                        );
                        break;
                    }
                }
                let Some(parent) = directory.parent() else {
                    break;
                };
                directory = parent;
            }
            let workspace_dependencies = workspace_dependencies.ok_or_else(|| {
                crate::aco_error!(70369, "manifest uses workspace dependencies but no parent [workspace] manifest was found")
            })?;
            for (name, member_spec) in inherited {
                let base = workspace_dependencies.get(&name).ok_or_else(|| {
                    crate::aco_error!(70373, "dependency '{name}' requests workspace inheritance but is not declared in [workspace.dependencies]")
                })?;
                let mut resolved = base.clone();
                if let Some(path) = &base.path {
                    let absolute = workspace_root
                        .as_ref()
                        .expect("workspace dependencies require a workspace root")
                        .join(path);
                    resolved.path = Some(absolute.to_string_lossy().into_owned());
                }
                resolved.optional = member_spec.optional;
                resolved.default_features = base.default_features && member_spec.default_features;
                resolved.features.extend(member_spec.features);
                resolved.features.sort();
                resolved.features.dedup();
                resolved.workspace = false;
                manifest.dependencies.insert(name, resolved);
            }
        }
        Ok(manifest)
    }

    pub(crate) fn parse(source: &str, path: &Path) -> Result<Self> {
        let document: toml::Value = toml::from_str(source).map_err(|error| {
            crate::aco_error!(
                70397,
                "invalid package manifest '{}': {error}",
                path.display()
            )
        })?;
        let workspace = parse_workspace(document.get("workspace"))?;
        let package = document.get("package").and_then(toml::Value::as_table);
        if package.is_none() && workspace.is_none() {
            return Err(crate::aco_error!(
                70402,
                "manifest must contain a [package] table or a [workspace] table"
            ));
        }

        let name = if let Some(package) = package {
            required_string(package, "name")?
        } else {
            path.parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("workspace")
                .to_owned()
        };
        if name.is_empty()
            || name == "std"
            || !name
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(crate::aco_error!(
                70427,
                "invalid package name '{name}'; use ASCII letters, digits, '-' or '_'"
            ));
        }

        let version = package
            .map(|package| required_string(package, "version"))
            .transpose()?
            .unwrap_or_else(|| "0.0.0".to_owned());
        if semver::Version::parse(&version).is_err() {
            return Err(crate::aco_error!(
                70437,
                "invalid package version '{version}'; expected a semantic version such as 0.1.0"
            ));
        }

        let metadata = if let Some(package) = package {
            PackageMetadata {
                description: optional_string(package, "description"),
                license: optional_string(package, "license"),
                repository: optional_string(package, "repository"),
                readme: optional_string(package, "readme"),
                authors: string_array(package.get("authors"), "[package].authors")?,
                keywords: string_array(package.get("keywords"), "[package].keywords")?,
            }
        } else {
            PackageMetadata::default()
        };
        if let Some(readme) = &metadata.readme {
            let readme_path = Path::new(readme);
            if readme_path.is_absolute()
                || readme_path
                    .components()
                    .any(|component| component == std::path::Component::ParentDir)
            {
                return Err(crate::aco_error!(
                    70461,
                    "[package].readme must be a relative path inside the package"
                ));
            }
        }

        let edition = package
            .and_then(|package| package.get("edition"))
            .and_then(toml::Value::as_str)
            .unwrap_or("2026")
            .to_owned();
        if edition != "2026" {
            return Err(crate::aco_error!(
                70473,
                "unsupported Alaco edition '{edition}'; currently supported edition is '2026'"
            ));
        }

        let entry = package
            .and_then(|package| package.get("entry"))
            .and_then(toml::Value::as_str)
            .unwrap_or("src/main.aco");
        let entry = PathBuf::from(entry);
        if entry.is_absolute()
            || entry
                .components()
                .any(|component| component == std::path::Component::ParentDir)
        {
            return Err(crate::aco_error!(
                70488,
                "package entry '{}' must be a relative path inside the package",
                entry.display()
            ));
        }
        if entry.extension().and_then(|ext| ext.to_str()) != Some("aco") {
            return Err(crate::aco_error!(
                70494,
                "package entry must point to an .aco file"
            ));
        }

        let dependencies = parse_dependency_table(document.get("dependencies"), "dependencies")?;
        let dev_dependencies =
            parse_dependency_table(document.get("dev-dependencies"), "dev-dependencies")?;
        if let Some(name) = dependencies
            .keys()
            .find(|name| dev_dependencies.contains_key(*name))
        {
            return Err(crate::aco_error!(
                70506,
                "dependency '{name}' is declared in both [dependencies] and [dev-dependencies]"
            ));
        }
        let features = parse_features(document.get("features"))?;
        let patches = parse_patches(document.get("patch"))?;
        let overrides = parse_dependency_table(document.get("overrides"), "overrides")?;

        let mut build = BuildConfig::default();
        if let Some(value) = document.get("build") {
            let table = value
                .as_table()
                .ok_or_else(|| crate::aco_error!(70518, "[build] must be a table"))?;
            if let Some(target) = table.get("target").and_then(toml::Value::as_str) {
                build.target = target.to_owned();
            }
            if let Some(backend) = table.get("backend").and_then(toml::Value::as_str) {
                build.backend = backend.to_owned();
            }
            if let Some(compiler) = table.get("compiler").and_then(toml::Value::as_str) {
                build.compiler = compiler.to_owned();
            }
            if let Some(flags) = table.get("flags") {
                build.flags = flags
                    .as_array()
                    .ok_or_else(|| {
                        crate::aco_error!(70531, "[build].flags must be an array of strings")
                    })?
                    .iter()
                    .map(|v| {
                        v.as_str().map(str::to_owned).ok_or_else(|| {
                            crate::aco_error!(70535, "[build].flags entries must be strings")
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
            }
            if let Some(cache) = table.get("cache") {
                build.cache = cache
                    .as_bool()
                    .ok_or_else(|| crate::aco_error!(70543, "[build].cache must be a boolean"))?;
            }
            if let Some(source_map) = table.get("source-map") {
                build.source_map = source_map.as_bool().ok_or_else(|| {
                    crate::aco_error!(70548, "[build].source-map must be a boolean")
                })?;
            }
        }
        if build.target != "native"
            && (build.target.is_empty()
                || !build
                    .target
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        {
            return Err(crate::aco_error!(
                70558,
                "invalid build target '{}'; use 'native' or a compiler target triple",
                build.target
            ));
        }
        if build.backend != "cpp" {
            return Err(crate::aco_error!(
                70564,
                "unsupported build backend '{}'; currently supported backend is 'cpp'",
                build.backend
            ));
        }
        if build.compiler.trim().is_empty() {
            return Err(crate::aco_error!(
                70570,
                "[build].compiler must not be empty"
            ));
        }

        Ok(Self {
            name,
            version,
            edition,
            entry,
            dependencies,
            dev_dependencies,
            features,
            metadata,
            workspace,
            patches,
            overrides,
            activated_features: Vec::new(),
            use_default_features: true,
            build,
        })
    }
}

fn optional_string(table: &toml::map::Map<String, toml::Value>, key: &str) -> Option<String> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
}

fn string_array(value: Option<&toml::Value>, label: &str) -> Result<Vec<String>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    value
        .as_array()
        .ok_or_else(|| crate::aco_error!(70605, "{label} must be an array of strings"))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| crate::aco_error!(70610, "{label} entries must be strings"))
        })
        .collect()
}

fn parse_dependency_table(
    value: Option<&toml::Value>,
    label: &str,
) -> Result<BTreeMap<String, DependencySpec>> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let table = value.as_table().ok_or_else(|| {
        crate::aco_error!(
            70624,
            "[{label}] must be a table of dependency declarations"
        )
    })?;
    let mut dependencies = BTreeMap::new();
    for (name, declaration) in table {
        if name.is_empty()
            || name == "std"
            || !name
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
            || !name.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
            })
        {
            return Err(crate::aco_error!(
                70637,
                "invalid dependency name '{name}' in [{label}]"
            ));
        }
        let spec = if let Some(version) = declaration.as_str() {
            DependencySpec {
                version: Some(version.to_owned()),
                ..DependencySpec::default()
            }
        } else if let Some(fields) = declaration.as_table() {
            let string_field = |key: &str| {
                fields
                    .get(key)
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned)
            };
            let spec = DependencySpec {
                version: string_field("version"),
                path: string_field("path"),
                git: string_field("git"),
                rev: string_field("rev"),
                branch: string_field("branch"),
                tag: string_field("tag"),
                registry: string_field("registry"),
                optional: fields
                    .get("optional")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false),
                default_features: fields
                    .get("default-features")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(true),
                features: string_array(fields.get("features"), "dependency.features")?,
                workspace: fields
                    .get("workspace")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false),
            };
            if fields.keys().any(|key| {
                ![
                    "version",
                    "path",
                    "git",
                    "rev",
                    "branch",
                    "tag",
                    "registry",
                    "optional",
                    "default-features",
                    "features",
                    "workspace",
                ]
                .contains(&key.as_str())
            }) {
                let unknown = fields
                    .keys()
                    .find(|key| {
                        ![
                            "version",
                            "path",
                            "git",
                            "rev",
                            "branch",
                            "tag",
                            "registry",
                            "optional",
                            "default-features",
                            "features",
                            "workspace",
                        ]
                        .contains(&key.as_str())
                    })
                    .expect("unknown key exists");
                return Err(crate::aco_error!(
                    70710,
                    "dependency '{name}' has unknown field '{unknown}'"
                ));
            }
            spec
        } else {
            return Err(crate::aco_error!(
                70716,
                "dependency '{name}' must be a version string or an inline table"
            ));
        };
        if spec.path.is_some() as u8 + spec.git.is_some() as u8 + spec.registry.is_some() as u8 > 1
        {
            return Err(crate::aco_error!(
                70722,
                "dependency '{name}' cannot combine path, git, and registry sources"
            ));
        }
        if spec.path.is_none() && spec.git.is_none() && spec.version.is_none() && !spec.workspace {
            return Err(crate::aco_error!(
                70727,
                "dependency '{name}' must specify a version, path, or git source"
            ));
        }
        if let Some(requirement) = &spec.version {
            semver::VersionReq::parse(requirement).map_err(|error| {
                crate::aco_error!(70733, "dependency '{name}' has invalid semantic version requirement '{requirement}': {error}")
            })?;
        }
        if spec.rev.is_some() && spec.git.is_none() {
            return Err(crate::aco_error!(
                70737,
                "dependency '{name}' specifies 'rev' without a Git URL"
            ));
        }
        if spec
            .rev
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
            || spec
                .branch
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
            || spec
                .tag
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
            || spec
                .path
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
            || spec
                .git
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
            || spec
                .registry
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
        {
            return Err(crate::aco_error!(
                70766,
                "dependency '{name}' contains an empty source or revision field"
            ));
        }
        if spec.branch.is_some() && spec.tag.is_some() {
            return Err(crate::aco_error!(
                70771,
                "dependency '{name}' cannot specify both a Git branch and tag"
            ));
        }
        if (spec.branch.is_some() || spec.tag.is_some()) && spec.git.is_none() {
            return Err(crate::aco_error!(
                70776,
                "dependency '{name}' specifies a Git branch/tag without a Git URL"
            ));
        }
        if spec.workspace
            && (spec.path.is_some()
                || spec.git.is_some()
                || spec.version.is_some()
                || spec.registry.is_some()
                || spec.rev.is_some()
                || spec.branch.is_some()
                || spec.tag.is_some())
        {
            return Err(crate::aco_error!(
                70789,
                "workspace dependency '{name}' cannot specify its own source or version"
            ));
        }
        dependencies.insert(name.clone(), spec);
    }
    Ok(dependencies)
}

fn parse_features(value: Option<&toml::Value>) -> Result<BTreeMap<String, Vec<String>>> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let table = value
        .as_table()
        .ok_or_else(|| crate::aco_error!(70804, "[features] must be a table of string arrays"))?;
    table
        .iter()
        .map(|(name, values)| {
            if name.is_empty()
                || !name
                    .chars()
                    .next()
                    .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
                || !name.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                })
            {
                return Err(crate::aco_error!(70817, "invalid feature name '{name}'"));
            }
            Ok((
                name.clone(),
                string_array(Some(values), &format!("feature '{name}'"))?,
            ))
        })
        .collect()
}

fn parse_workspace(value: Option<&toml::Value>) -> Result<Option<WorkspaceConfig>> {
    let Some(value) = value else { return Ok(None) };
    let table = value
        .as_table()
        .ok_or_else(|| crate::aco_error!(70831, "[workspace] must be a table"))?;
    let resolver = table
        .get("resolver")
        .and_then(toml::Value::as_str)
        .unwrap_or("2");
    if resolver != "2" {
        return Err(crate::aco_error!(
            70837,
            "unsupported workspace resolver '{resolver}'; supported resolver is '2'"
        ));
    }
    Ok(Some(WorkspaceConfig {
        members: string_array(table.get("members"), "[workspace].members")?,
        exclude: string_array(table.get("exclude"), "[workspace].exclude")?,
        default_members: string_array(table.get("default-members"), "[workspace].default-members")?,
        resolver: resolver.to_owned(),
        dependencies: parse_dependency_table(table.get("dependencies"), "workspace.dependencies")?,
    }))
}

fn parse_patches(
    value: Option<&toml::Value>,
) -> Result<BTreeMap<String, BTreeMap<String, DependencySpec>>> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let table = value
        .as_table()
        .ok_or_else(|| crate::aco_error!(70858, "[patch] must contain registry tables"))?;
    table
        .iter()
        .map(|(registry, dependencies)| {
            Ok((
                registry.clone(),
                parse_dependency_table(Some(dependencies), &format!("patch.{registry}"))?,
            ))
        })
        .collect()
}

fn required_string(table: &toml::map::Map<String, toml::Value>, key: &str) -> Result<String> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| crate::aco_error!(70876, "[package] must define a non-empty string '{key}'"))
}

#[cfg(test)]
mod tests {
    use super::Manifest;
    use std::path::Path;

    #[test]
    fn parses_package_metadata_entry_and_dependencies() {
        let manifest = Manifest::parse(
            "[package]\nname='demo'\nversion='1.2.3'\nentry='app/main.aco'\n[dependencies]\ncolors='^1.0'\nlocal={ path='../local' }\n",
            Path::new("Alaco.toml"),
        ).unwrap();
        assert_eq!(manifest.name, "demo");
        assert_eq!(manifest.version, "1.2.3");
        assert_eq!(manifest.entry, Path::new("app/main.aco"));
        assert_eq!(manifest.dependencies.len(), 2);
        assert_eq!(
            manifest.dependencies["colors"].version.as_deref(),
            Some("^1.0")
        );
        assert_eq!(
            manifest.dependencies["local"].path.as_deref(),
            Some("../local")
        );
    }

    #[test]
    fn parses_git_dependency_and_revision() {
        let manifest = Manifest::parse(
            "[package]\nname='demo'\nversion='1.0.0'\n[dependencies]\nhelper={ git='https://example.com/helper.git', rev='abc123' }\n",
            Path::new("Alaco.toml"),
        ).unwrap();
        assert_eq!(
            manifest.dependencies["helper"].git.as_deref(),
            Some("https://example.com/helper.git")
        );
        assert_eq!(
            manifest.dependencies["helper"].rev.as_deref(),
            Some("abc123")
        );
    }

    #[test]
    fn rejects_unsafe_entry_and_invalid_versions() {
        let unsafe_entry = Manifest::parse(
            "[package]\nname='demo'\nversion='1.0.0'\nentry='../main.aco'\n",
            Path::new("Alaco.toml"),
        );
        assert!(unsafe_entry.is_err());

        let invalid_version = Manifest::parse(
            "[package]\nname='demo'\nversion='next'\n",
            Path::new("Alaco.toml"),
        );
        assert!(invalid_version.is_err());

        let incomplete_semver = Manifest::parse(
            "[package]\nname='demo'\nversion='1.2'\n",
            Path::new("Alaco.toml"),
        );
        assert!(incomplete_semver.is_err());
        let extra_component = Manifest::parse(
            "[package]\nname='demo'\nversion='1.2.3.4'\n",
            Path::new("Alaco.toml"),
        );
        assert!(extra_component.is_err());
    }

    #[test]
    fn parses_dev_optional_features_patches_and_overrides() {
        let manifest = Manifest::parse(
            "[package]\nname='demo'\nversion='1.0.0'\n\n[dependencies]\nimage={version='^1.2', optional=true, features=['png']}\n\n[dev-dependencies]\ntest-tools='~0.4'\n\n[features]\ndefault=[]\nimages=['dep:image']\n\n[patch.default]\nimage={path='../image'}\n\n[overrides]\ntest-tools={path='../test-tools'}\n",
            Path::new("Alaco.toml"),
        )
        .unwrap();
        assert!(manifest.dependencies["image"].optional);
        assert_eq!(
            manifest.dev_dependencies["test-tools"].version.as_deref(),
            Some("~0.4")
        );
        assert_eq!(manifest.features["images"], vec!["dep:image"]);
        assert_eq!(
            manifest.effective_all_dependencies()["image"]
                .path
                .as_deref(),
            Some("../image")
        );
        assert_eq!(
            manifest.effective_all_dependencies()["test-tools"]
                .path
                .as_deref(),
            Some("../test-tools")
        );
    }

    #[test]
    fn optional_dependencies_are_activated_by_features() {
        let manifest = Manifest::parse(
            "[package]\nname='demo'\nversion='1.0.0'\n\n[dependencies]\nimage={version='^1.0', optional=true}\nbase='^2.0'\n\n[features]\ndefault=[]\nimages=['dep:image']\n",
            Path::new("Alaco.toml"),
        )
        .unwrap();
        let none =
            manifest.active_dependencies_for(manifest.dependencies.clone(), &[], false, false);
        assert!(!none.contains_key("image"));
        assert!(none.contains_key("base"));
        let images = manifest.active_dependencies_for(
            manifest.dependencies.clone(),
            &["images".to_owned()],
            false,
            false,
        );
        assert!(images.contains_key("image"));
    }

    #[test]
    fn installed_dependency_feature_settings_activate_optional_dependencies() {
        let root =
            std::env::temp_dir().join(format!("alaco-feature-settings-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".alaco")).unwrap();
        std::fs::write(
            root.join("Alaco.toml"),
            "[package]\nname='sidecar-fixture'\nversion='1.0.0'\n[dependencies]\nimage={version='^1.0', optional=true}\n[features]\nimages=['dep:image']\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".alaco/features.json"),
            r#"{"features":["images"],"default_features":false}"#,
        )
        .unwrap();
        let manifest = Manifest::load(&root.join("Alaco.toml")).unwrap();
        assert!(manifest.effective_dependencies().contains_key("image"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_dependencies_are_inherited_by_members() {
        let root =
            std::env::temp_dir().join(format!("alaco-manifest-workspace-{}", std::process::id()));
        let member = root.join("crates/app");
        std::fs::create_dir_all(&member).unwrap();
        std::fs::write(
            root.join("Alaco.toml"),
            "[workspace]\nmembers=['crates/app']\n[workspace.dependencies]\nshared={path='../shared'}\n",
        )
        .unwrap();
        std::fs::write(
            member.join("Alaco.toml"),
            "[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nshared={workspace=true}\n",
        )
        .unwrap();
        let manifest = Manifest::load(&member.join("Alaco.toml")).unwrap();
        assert_eq!(
            manifest.dependencies["shared"].path.as_deref(),
            Some(
                root.canonicalize()
                    .unwrap()
                    .join("../shared")
                    .to_string_lossy()
                    .as_ref()
            )
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_backward_compatible_build_configuration() {
        let manifest = Manifest::parse("[package]\nname='demo'\nversion='1.0.0'\n[build]\ncompiler='clang++'\nflags=['-O2']\ncache=false\nsource-map=true\n", Path::new("Alaco.toml")).unwrap();
        assert_eq!(manifest.build.target, "native");
        assert_eq!(manifest.build.flags, vec!["-O2"]);
        assert!(!manifest.build.cache);
        assert!(manifest.build.source_map);
    }

    #[test]
    fn rejects_invalid_build_target_values() {
        let manifest = Manifest::parse(
            "[package]\nname='demo'\nversion='1.0.0'\n[build]\ntarget=''\n",
            Path::new("Alaco.toml"),
        );
        assert!(manifest.is_err());

        let manifest = Manifest::parse(
            "[package]\nname='demo'\nversion='1.0.0'\n[build]\ntarget='native; touch bad'\n",
            Path::new("Alaco.toml"),
        );
        assert!(manifest.is_err());
    }
}
