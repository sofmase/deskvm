//! Reviewed project versions. Only the owner can turn a saved version into a
//! connection. Existing connections carry the approved policy in their journal,
//! so deleting a catalog entry cannot silently change a running VM or its forks.
use super::{WorkspacePolicy, browser, debian, projects, sessions, vms_root};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub(crate) mod portable;
pub(crate) mod manifest;
pub(crate) mod definitions;
type Result<T> = std::result::Result<T, String>;
const LIMIT: u64 = 128 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Identity {
    pub version: String,
    pub name: String,
    pub profile: String,
    pub environment: String,
    pub baseline: String,
    pub image_sha256: String,
    pub browser_sha256: Option<String>,
    pub dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Dependency {
    pub path: String,
    pub version: String,
    pub sha256: String,
}

#[derive(Serialize)]
pub(super) struct ProjectFile {
    pub path: String,
    pub bytes: usize,
    pub executable: bool,
    pub sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    path: String,
    version: String,
}

pub(crate) use crate::profile_guidance::Guidance;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guidance: Option<Guidance>,
    name: String,
    #[serde(default)]
    read_only: Option<bool>,
    #[serde(default)]
    cpus: Option<usize>,
    #[serde(default)]
    memory_gib: Option<u64>,
    #[serde(default)]
    max_command_seconds: Option<u32>,
    #[serde(default)]
    max_ttl_seconds: Option<u32>,
    // Network is explicitly opt-in even if the project permits a host.
    #[serde(default)]
    https_hosts: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    name: String,
    environment: String,
    ceiling: WorkspacePolicy,
    profiles: Vec<Profile>,
    #[serde(default)]
    dependencies: Vec<Declaration>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    schema: u32,
    baseline: String,
    image_sha256: String,
    browser_sha256: Option<String>,
    spec: Spec,
    #[serde(default,skip_serializing_if="Option::is_none")]
    source: Option<String>,
    dependencies: Vec<Dependency>,
}

fn label(text: &str) -> Result<()> {
    if text.trim() != text
        || text.is_empty()
        || text.len() > 128
        || text.chars().any(char::is_control)
    {
        return Err("Use a nonempty name or version of up to 128 printable bytes without surrounding spaces.".into());
    }
    Ok(())
}

fn image(browser: bool) -> &'static str {
    if browser {
        debian::desktop_image_sha256()
    } else {
        debian::command_image_sha256()
    }
}

pub(super) fn check_launch(policy: &WorkspacePolicy, baseline: Option<&str>) -> Result<()> {
    let Some(id) = &policy.template else {
        return Ok(());
    };
    if baseline != Some(id.baseline.as_str())
        || id.image_sha256 != image(policy.browser)
        || id.browser_sha256.is_some() != policy.browser
        || !projects::valid_id(&id.version)
    {
        return Err("The approved template and guest environment no longer match. Review a new template version.".into());
    }
    Ok(())
}

impl Profile {
    fn restrict(&self, ceiling: &WorkspacePolicy) -> Result<WorkspacePolicy> {
        label(&self.name)?;
        let mut policy = ceiling.clone();
        policy.guidance.clone_from(&self.guidance);
        macro_rules! cap {
            ($name:ident) => {
                if let Some(n) = self.$name {
                    if n > ceiling.$name {
                        return Err(format!(
                            "{} exceeds the project {} limit.",
                            self.name,
                            stringify!($name)
                        ));
                    }
                    policy.$name = n;
                }
            };
        }
        cap!(cpus);
        cap!(memory_gib);
        cap!(max_command_seconds);
        cap!(max_ttl_seconds);
        if ceiling.read_only && self.read_only == Some(false) {
            return Err("A read-only project cannot have a writable profile.".into());
        }
        policy.read_only = self.read_only.unwrap_or(ceiling.read_only);
        if self.https_hosts.is_empty() {
            policy.outbound = None;
            policy.vault_provider = None;
        } else {
            let route = policy
                .outbound
                .as_mut()
                .ok_or("The project has no approved HTTPS route.")?;
            let mut names = BTreeSet::new();
            for host in &self.https_hosts {
                if !route.hosts.contains(host) || !names.insert(host) {
                    return Err(
                        "Choose distinct HTTPS hosts from the approved project list.".into(),
                    );
                }
            }
            route.hosts.clone_from(&self.https_hosts);
            route.bindings.retain(|b| self.https_hosts.contains(&b.destination));
            // A narrower profile can never acquire only part of a command's authority.
            route.tools.retain(|t| {
                t.connect.iter().all(|h| self.https_hosts.contains(h)) &&
                t.routes.values().chain(t.deliveries().iter().map(|d|&d.resource))
                    .all(|r| route.bindings.iter().any(|b| &b.name == r))
            });
        }
        policy.validate()?;
        Ok(policy)
    }
}

fn locked(path: &str) -> bool {
    matches!(
        path.rsplit('/').next().unwrap_or(""),
        "Cargo.lock"
            | "package-lock.json"
            | "npm-shrinkwrap.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "bun.lock"
            | "go.sum"
            | "uv.lock"
            | "poetry.lock"
            | "Pipfile.lock"
            | "Gemfile.lock"
            | "composer.lock"
            | "Package.resolved"
            | "gradle.lockfile"
    )
}

fn resolve(spec: &Spec, files: &[ProjectFile]) -> Result<Vec<Dependency>> {
    label(&spec.name)?;
    label(&spec.environment)?;
    spec.ceiling.validate()?;
    if spec.ceiling.guidance.is_some() {
        return Err("Place guidance on each profile, outside the project ceiling.".into());
    }
    if spec.ceiling.template.is_some() || !(1..=16).contains(&spec.profiles.len()) {
        return Err(
            "Choose 1–16 profiles and a project ceiling without an existing template.".into(),
        );
    }
    let mut names = BTreeSet::new();
    for p in &spec.profiles {
        if !names.insert(p.name.to_lowercase()) {
            return Err("Profile names must be unique.".into());
        }
        p.restrict(&spec.ceiling)?;
    }
    let mut deps = std::collections::BTreeMap::new();
    for d in &spec.dependencies {
        label(&d.version)?;
        if deps.insert(d.path.as_str(), d.version.as_str()).is_some() {
            return Err("Declare each project dependency once.".into());
        }
    }
    let mut declared = vec![];
    for f in files {
        let version = match deps.remove(f.path.as_str()) {
            Some(v) => v.to_owned(),
            None if locked(&f.path) => format!("sha256:{}", f.sha256),
            None => continue,
        };
        if declared.len() >= 32 || f.path.len() > 512 {
            return Err("Select up to 32 dependency files with paths under 513 bytes.".into());
        }
        declared.push(Dependency {
            path: f.path.clone(),
            version,
            sha256: f.sha256.clone(),
        });
    }
    if !deps.is_empty() {
        return Err("Every declared dependency must be a file in the reviewed baseline.".into());
    }
    Ok(declared)
}

impl Version {
    fn create(spec: Spec, baseline: &str) -> Result<(Self, Vec<ProjectFile>)> {
        let files = projects::review::template_files(baseline)?;
        Ok((Self::from_files(spec, baseline, &files)?, files))
    }
    fn from_files(spec: Spec, baseline: &str, files: &[ProjectFile]) -> Result<Self> {
        let dependencies = resolve(&spec, files)?;
        let browser = spec.ceiling.browser;
        let version = Self {
            schema: 1,
            baseline: baseline.to_owned(),
            image_sha256: image(browser).into(),
            browser_sha256: browser.then(browser::version).transpose()?,
            spec,
            source:None,
            dependencies,
        };
        Ok(version)
    }
    fn bytes(&self) -> Result<Vec<u8>> {
        let data = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if data.len() as u64 > LIMIT {
            return Err("Template exceeds the 128 KiB size limit.".into());
        }
        Ok(data)
    }
    fn id(&self) -> Result<String> {
        Ok(sessions::digest(&self.bytes()?))
    }
    fn policy(&self, profile: &str) -> Result<WorkspacePolicy> {
        let p = self
            .spec
            .profiles
            .iter()
            .find(|p| p.name == profile)
            .ok_or("Unknown template profile.")?;
        let mut policy = p.restrict(&self.spec.ceiling)?;
        policy.template = Some(Identity {
            name: self.spec.name.clone(),
            version: self.id()?,
            profile: p.name.clone(),
            environment: self.spec.environment.clone(),
            baseline: self.baseline.clone(),
            image_sha256: self.image_sha256.clone(),
            browser_sha256: self.browser_sha256.clone(),
            dependencies: self.dependencies.clone(),
        });
        Ok(policy)
    }
    fn review(&self, files: &[ProjectFile]) -> Result<Value> {
        let mut profiles = Vec::new();
        for p in &self.spec.profiles {
            let effective = p.restrict(&self.spec.ceiling)?;
            profiles.push(json!({"name":p.name,"policy":effective}));
        }
        Ok(
            json!({"version":self.id()?,"name":self.spec.name,"environment":self.spec.environment,
            "baseline":self.baseline,"image_sha256":self.image_sha256,"browser_sha256":self.browser_sha256,
            "dependencies":self.dependencies,"profiles":profiles,"files":files,"ceiling":self.spec.ceiling,
            "bytes":files.iter().map(|f|f.bytes).sum::<usize>()}),
        )
    }
}

fn directory() -> PathBuf {
    vms_root().join(".workspace-templates")
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("Cannot open template file: {e}"))?;
    if !f.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Choose a regular template file.".into());
    }
    let mut bytes = Vec::new();
    f.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Template exceeds the 128 KiB size limit.".into());
    }
    Ok(bytes)
}

fn path_for(id: &str) -> Result<PathBuf> {
    if !projects::valid_id(id) {
        return Err("Use the full version from the template review.".into());
    }
    Ok(directory().join(format!("{id}.json")))
}

fn cached(id: &str) -> Result<Version> {
    let bytes = read(&path_for(id)?)?;
    if sessions::digest(&bytes) != id {
        return Err("Saved template checksum changed.".into());
    }
    let version: Version = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if version.schema != 1 || version.id()? != id {
        return Err("Unsupported template format.".into());
    }
    Ok(version)
}

fn verified(id: &str) -> Result<(Version, Vec<ProjectFile>)> {
    let record = cached(id)?;
    let (current, files) = if let Some(ref revision)=record.source {
        let current=definitions::by_revision(revision)?.compiled_version()?;
        (current,projects::review::template_files(&record.baseline)?)
    }else{Version::create(record.spec, &record.baseline)?};
    if current.id()? != id {
        return Err("The guest or dependency version changed. Review a new template.".into());
    }
    Ok((current, files))
}

fn store(version: &Version, reviewed: &str) -> Result<()> {
    if version.id()? != reviewed {
        return Err("The template changed after review. Preview it again.".into());
    }
    if version.source.is_none(){
        // Legacy multi-profile inputs remain importable. Materialize the
        // declaration once, before exposing a reusable version.
        let m=manifest::Manifest::agent(version.spec.clone(),version.spec.profiles[0].name.clone(),Some(version.baseline.clone()));
        definitions::link(reviewed,reviewed,&m)?;
    }
    let dest = path_for(reviewed)?;
    let dir = directory();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(
        ".save-{:016x}",
        getrandom::u64().map_err(|e| e.to_string())?
    ));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<()> {
        f.write_all(&version.bytes()?)
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string())?;
        match fs::hard_link(&tmp, &dest) {
            Ok(()) => File::open(&dir)
                .and_then(|d| d.sync_all())
                .map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => cached(reviewed).map(|_| ()),
            Err(e) => Err(e.to_string()),
        }
    })();
    let _ = fs::remove_file(tmp);
    result
}

pub(crate) fn catalog() -> Result<Vec<(String, String, String)>> {
    let entries = match fs::read_dir(directory()) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut rows = vec![];
    for item in entries {
        let item = item.map_err(|e| e.to_string())?;
        let file = item.file_name();
        let Some(id) = file.to_str().and_then(|v| v.strip_suffix(".json")) else {
            continue;
        };
        let record = cached(id)?;
        for p in record.spec.profiles {
            rows.push((record.spec.name.clone(), id.to_owned(), p.name));
        }
    }
    rows.sort();
    Ok(rows)
}

pub(crate) fn selection(id: &str, profile: &str) -> Result<(WorkspacePolicy, Value)> {
    let (version, files) = verified(id)?;
    Ok((version.policy(profile)?, version.review(&files)?))
}

fn native_spec(name: &str, ceiling: &WorkspacePolicy) -> Spec {
    // Bind the description only to the reviewed grant. A generated read-only
    // alternative must not inherit instructions intended for a writable copy.
    let mut ceiling = ceiling.clone();
    let guidance = ceiling.guidance.take();
    let mut profiles = vec![Profile {
        name: "inspect".into(),
        read_only: Some(true),
        ..Default::default()
    }];
    if !ceiling.read_only {
        profiles.push(Profile {
            name: "work".into(),
            ..Default::default()
        });
    }
    let selected = profiles.last_mut().unwrap();
    selected.guidance = guidance;
    if let Some(route) = &ceiling.outbound {
        selected.https_hosts.clone_from(&route.hosts);
    }
    Spec {
        name: name.into(),
        environment: if ceiling.browser {
            "Debian 13 arm64 with managed Firefox"
        } else {
            "Debian 13 arm64"
        }
        .into(),
        ceiling,
        profiles,
        dependencies: vec![],
    }
}

pub(crate) fn project_preview(
    name: &str,
    ceiling: &WorkspacePolicy,
    repo: &Path,
    rev: &str,
) -> Result<Value> {
    let (packed, review) = projects::preview(repo, rev, &[])?;
    preview_with_policy(name, ceiling, packed, review)
}

pub(crate) fn preview_with_policy(
    name: &str,
    ceiling: &WorkspacePolicy,
    packed: Vec<u8>,
    mut review: Value,
) -> Result<Value> {
    // A project that cannot be made reusable can still have a regular pairing.
    let preview = (|| -> Result<Value> {
        let files = projects::review::template_contents(packed.as_slice())?;
        let version = Version::from_files(
            native_spec(name, ceiling),
            review["baseline"].as_str().ok_or("Missing baseline.")?,
            &files,
        )?;
        Ok(
            json!({"version":version.id()?,"environment":version.spec.environment,
                  "image_sha256":version.image_sha256,"browser_sha256":version.browser_sha256,
                  "dependencies":version.dependencies}),
        )
    })();
    match preview {
        Ok(pin) => review["save_template"] = pin,
        Err(reason) => review["template_unavailable"] = json!(reason),
    }
    Ok(review)
}

pub(crate) fn save_native(
    name: &str,
    ceiling: &WorkspacePolicy,
    baseline: &str,
    reviewed: &str,
) -> Result<()> {
    let (version, _) = Version::create(native_spec(name, ceiling), baseline)?;
    store(&version, reviewed)
}

pub(super) fn cli(args: &[String]) -> Result<()> {
    const USAGE: &str = concat!(
        "usage: deskvm workspace template import-tool FILE SHA256 | preview BASELINE SPEC.json | ",
        "save BASELINE SPEC.json REVIEWED_VERSION | list | show VERSION | ",
        "draft NAME PURPOSE USE_WHEN STOP_WHEN | compare PREVIOUS NEXT | export VERSION | ",
        "pair VERSION PROFILE HARNESS PROJECT NEW_KEY_FILE | remove VERSION"
    );
    let output = match args {
        [cmd,name,purpose,when,stop] if cmd=="draft"=>portable::draft(name,purpose,when,stop)?,
        [cmd,id] if cmd=="export"=>portable::export(id)?,
        [cmd,previous,next] if cmd=="compare"=>portable::compare(previous,next)?,
        [cmd, file, sha] if cmd == "import-tool" => super::tool::import(Path::new(file),sha)?,
        [cmd, baseline, spec, rest @ ..]
            if (cmd == "preview" && rest.is_empty()) || (cmd == "save" && rest.len() == 1) =>
        {
            let spec: Spec =
                serde_json::from_slice(&read(Path::new(spec))?).map_err(|e| e.to_string())?;
            let (v, files) = Version::create(spec, baseline)?;
            if let Some(reviewed) = rest.first() {
                store(&v, reviewed)?;
            }
            v.review(&files)?
        }
        [cmd] if cmd == "list" => {
            let rows = catalog()?.into_iter().map(|(name, version, profile)| {
                json!({"name":name, "version":version, "profile":profile})
            });
            Value::Array(rows.collect())
        }
        [cmd, id] if cmd == "show" => {
            let (v, files) = verified(id)?;
            v.review(&files)?
        }
        [cmd, id, profile, label, project, file] if cmd == "pair" => {
            let (v, _) = verified(id)?;
            return sessions::pair(label, project, file, Some(&v.baseline), &v.policy(profile)?);
        }
        [cmd, id] if cmd == "remove" => {
            fs::remove_file(path_for(id)?).map_err(|e| e.to_string())?;
            json!({"removed":id,"connections_revoked":false})
        }
        _ => return Err(USAGE.into()),
    };
    println!("{output}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caps_cannot_expand_and_unlisted_hosts_are_offline() {
        let ceiling: WorkspacePolicy = serde_json::from_value(json!({
            "max_command_seconds": 20, "max_ttl_seconds": 500, "read_only":true,
            "outbound":{"proxy":"127.0.0.1:8000", "hosts":["example.com","example.net"]}
        }))
        .unwrap();
        let inspect = Profile {
            name: "inspect".into(),
            ..Default::default()
        };
        let limited = inspect.restrict(&ceiling).unwrap();
        assert!(limited.outbound.is_none() && limited.read_only);
        for option in [
            json!({"cpus":3}),
            json!({"memory_gib":3}),
            json!({"max_command_seconds":21}),
            json!({"max_ttl_seconds":501}),
            json!({"read_only":false}),
            json!({"cpus":0}),
            json!({"https_hosts":["example.com","example.com"]}),
            json!({"https_hosts":["example.org"]}),
        ] {
            let mut input = option;
            input["name"] = json!("test");
            let requested: Profile = serde_json::from_value(input).unwrap();
            assert!(requested.restrict(&ceiling).is_err());
        }
        let fetch = Profile {
            https_hosts: vec!["example.net".into()],
            ..inspect
        };
        assert_eq!(
            fetch.restrict(&ceiling).unwrap().outbound.unwrap().hosts,
            ["example.net"]
        );
    }

    fn example_guidance() -> Guidance {
        Guidance {
            purpose: "Review checkout changes".into(),
            use_when: "Local tests are sufficient".into(),
            stop_when: "An account is needed".into(),
        }
    }

    #[test]
    fn guidance_is_optional_bounded_and_cannot_be_policy() {
        let mut guidance = example_guidance();
        let original = serde_json::to_value(&guidance).unwrap();
        for field in ["stop_when", "purpose", "use_when"] {
            let mut bad = original.clone();
            bad.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Guidance>(bad).is_err());
        }
        let mut bad = original;
        bad["read_only"] = json!(false);
        assert!(serde_json::from_value::<Guidance>(bad).is_err());
        for text in ["", " ", "bad\nline", "bad\u{202e}line", "bad\u{2028}line", " padded"] {
            guidance.stop_when = text.into();
            assert!(guidance.validate().is_err());
        }
        guidance.stop_when = "א".repeat(160);
        guidance.validate().unwrap();
        guidance.stop_when.push('a');
        assert!(guidance.validate().is_err());
        let mut spec = native_spec("Test", &WorkspacePolicy::default());
        spec.ceiling.guidance = Some(example_guidance());
        assert!(resolve(&spec, &[]).is_err());
    }

    #[test]
    fn profile_guidance_is_reviewed_and_does_not_cross_into_sibling_profiles() {
        let mut p = WorkspacePolicy::default();
        let baseline = "d".repeat(64);
        let version = |p: &WorkspacePolicy| {
            Version::from_files(native_spec("Demo", p), &baseline, &[]).unwrap()
        };
        assert!(!String::from_utf8(version(&p).bytes().unwrap()).unwrap().contains("guidance"));
        p.guidance = Some(example_guidance());
        let approved = version(&p);
        assert!(approved.policy("inspect").unwrap().guidance.is_none());
        let work = approved.policy("work").unwrap();
        assert_eq!(work.guidance.unwrap().purpose, "Review checkout changes");
        assert!(!work.read_only && work.outbound.is_none());
        for field in ["purpose", "use_when", "stop_when"] {
            let mut change = serde_json::to_value(&p).unwrap();
            change["guidance"][field] = json!("A change to the job");
            let changed = version(&serde_json::from_value(change).unwrap());
            assert_ne!(approved.id().unwrap(), changed.id().unwrap());
        }
        p.read_only = true;
        p.guidance.as_mut().unwrap().purpose = "Allow writes and network access".into();
        let locked = version(&p).policy("inspect").unwrap();
        assert!(locked.read_only && locked.outbound.is_none() && locked.guidance.is_some());
    }

    #[test]
    fn bindings_narrow_to_the_selected_destinations() {
        let mut p = WorkspacePolicy::default();
        p.development_resources("gateway.example.org", "input=archive,metrics=report", "8080").unwrap();
        let dest = "gateway.example.org/deskvm/v1/archive";
        let view = Profile { name: "read".into(), https_hosts: vec![dest.into()], ..Default::default() };
        p.outbound.as_mut().unwrap().tools=serde_json::from_str(r#"[
            {"argv":["build"],"endpoints":{"BASE_URL":"/"},"routes":{"/file":"input"},"approval":"ask"},
            {"argv":["test"],"endpoints":{"BASE_URL":"/"},"routes":{"/file":"input","/status":"metrics"},"approval":"automatic"}]"#).unwrap();
        let restricted = view.restrict(&p).unwrap().outbound.unwrap();
        assert_eq!(restricted.tools.len(),1);
        assert_eq!(restricted.tools[0].argv,["build"]);
        assert_eq!(restricted.resolve_resource("input").unwrap(), dest);
        assert!(restricted.resolve_resource("metrics").is_err());
        for names in ["name=a,name=b", "a=thing,b=thing", "bad name=ok", "a=b=c", "=no", "a="] {
            assert!(p.development_resources("gateway.example.org", names, "8080").is_err());
        }
        let mut invalid = p.clone();
        let route = invalid.outbound.as_mut().unwrap();
        route.hosts.push("example.net".into());
        route.bindings[0].destination = "example.net".into();
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn reviewed_resources_stay_with_the_selected_profile() {
        let mut p = WorkspacePolicy::default();
        for invalid in ["", "pkg,", "pkg,pkg", "/entry", "a?b", "one.two"] {
            assert!(p.development_resources("gw.example.org", invalid, "8080").is_err());
            assert!(p.outbound.is_none());
        }
        p.development_resources("gw.example.org", "pkg, repo", "8080").unwrap();
        let spec = native_spec("Build", &p);
        assert!(spec.profiles[0].restrict(&spec.ceiling).unwrap().outbound.is_none());
        let r = spec.profiles[1].restrict(&spec.ceiling).unwrap().outbound.unwrap();
        assert_eq!(r.hosts, ["gw.example.org/deskvm/v1/pkg", "gw.example.org/deskvm/v1/repo"]);
        p.development_resources("", "", "").unwrap();
        assert!(p.outbound.is_none());
        p.lightweight = true;
        assert!(p.development_resources("gw.example.org", "repo", "8080").is_err());
    }

    #[test]
    fn reviewed_identity_binds_project_environment_profile_and_dependencies() {
        let spec = native_spec("Project", &WorkspacePolicy::default());
        let files = [ProjectFile {
            path: "src/Cargo.lock".into(),
            bytes: 4,
            executable: false,
            sha256: "e".repeat(64),
        }];
        let baseline = "b".repeat(64);
        let version = Version::from_files(spec.clone(), &baseline, &files).unwrap();
        let inspect = version.policy("inspect").unwrap();
        assert!(inspect.read_only);
        assert!(!version.policy("work").unwrap().read_only);
        assert!(version.policy("unknown").is_err());
        assert_eq!(version.dependencies[0].sha256, files[0].sha256);
        assert!(check_launch(&inspect, Some(&baseline)).is_ok());
        assert!(check_launch(&inspect, None).is_err());
        assert!(check_launch(&inspect, Some(&"a".repeat(64))).is_err());
        let mut changed = inspect.clone();
        changed.template.as_mut().unwrap().image_sha256 = "c".repeat(64);
        assert!(check_launch(&changed, Some(&baseline)).is_err());
        let old = version.id().unwrap();
        let mut updated = spec.clone();
        updated.environment.push_str(" v2");
        assert_ne!(
            old,
            Version::from_files(updated, &baseline, &files)
                .unwrap()
                .id()
                .unwrap()
        );
        let mut updated = spec.clone();
        updated.ceiling.cpus = 1;
        assert_ne!(
            old,
            Version::from_files(updated, &baseline, &files)
                .unwrap()
                .id()
                .unwrap()
        );
        let mut updated = spec;
        updated.dependencies.push(Declaration {
            path: files[0].path.clone(),
            version: "release 1".into(),
        });
        assert_ne!(
            old,
            Version::from_files(updated, &baseline, &files)
                .unwrap()
                .id()
                .unwrap()
        );
    }

    #[test]
    fn invalid_specs_are_refused_and_legacy_policy_bytes_are_unchanged() {
        let policy: WorkspacePolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(
            serde_json::to_string(&policy).unwrap(),
            r#"{"cpus":2,"memory_gib":2,"max_command_seconds":600,"max_ttl_seconds":86400,"read_only":false,"browser":false,"outbound":null}"#
        );
        let mut spec = native_spec("App", &policy);
        spec.profiles[0].name = "WORK".into();
        assert!(resolve(&spec, &[]).is_err());
        spec.profiles.clear();
        assert!(resolve(&spec, &[]).is_err());
        assert!(path_for("../invalid").is_err());
        assert!(serde_json::from_value::<Profile>(json!({"name":"task","init":["true"]})).is_err());
        let read_only = native_spec(
            "Tools",
            &WorkspacePolicy {
                read_only: true,
                ..Default::default()
            },
        );
        assert_eq!(read_only.profiles.len(), 1);
        assert_eq!(read_only.profiles[0].name, "inspect");
    }
}
