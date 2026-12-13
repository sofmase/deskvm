//! The owner compiles a data-only manifest into the existing reviewed objects.
//! Loading a file never selects a Mac directory, issues a grant or opens a vault.
use super::*;
use crate::personal;
use std::collections::BTreeMap;

const API: &str = "deskvm/v1";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    #[serde(rename = "apiVersion")]
    api: String,
    template: Definition,
    #[serde(default)]
    pub values: Values,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum Definition {
    App(personal::Template),
    Agent {
        image_sha256: String,
        project: Spec,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        choices: BTreeMap<String, Vec<String>>,
    },
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Values {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_gib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_ttl_seconds: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_command_seconds: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offline: Option<bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

pub(crate) enum Target {
    App(personal::Template),
    Project(WorkspacePolicy),
}
pub(crate) struct Plan {
    pub target: Target,
    pub output: Value,
    version: Option<Version>,
}

// Check object keys before any Value or map can collapse duplicate entries.
// Keep parser diagnostics free of user-provided values.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Unique;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("unique JSON keys")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut keys = BTreeSet::new();
                while let Some(k) = a.next_key::<String>()? {
                    if !keys.insert(k) {
                        return Err(serde::de::Error::custom("duplicate key"));
                    }
                    a.next_value::<Unique>()?;
                }
                Ok(Unique)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Unique, A::Error> {
                while a.next_element::<Unique>()?.is_some() {}
                Ok(Unique)
            }
            fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_bool<E>(self, _: bool) -> std::result::Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_str<E>(self, _: &str) -> std::result::Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_u64<E>(self, _: u64) -> std::result::Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_i64<E>(self, _: i64) -> std::result::Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_f64<E>(self, _: f64) -> std::result::Result<Unique, E> {
                Ok(Unique)
            }
        }
        d.deserialize_any(Visitor)
    }
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.len() > LIMIT as usize {
        return Err("Choose a JSON document up to 128 KiB.".into());
    }
    serde_json::from_slice::<Unique>(bytes)
        .and_then(|_| serde_json::from_slice(bytes))
        .map_err(|e| {
            format!(
                "Check the JSON structure, types and unique fields at line {}, column {}.",
                e.line(),
                e.column()
            )
        })
}

pub(crate) fn instance_name(label: &str) -> String {
    let s = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(30)
        .collect::<String>();
    let s = s.trim_matches('-').to_ascii_lowercase();
    if s.is_empty() { "workspace".into() } else { s }
}
impl Manifest {
    pub fn app(t: personal::Template) -> Self {
        let name = instance_name(&t.label);
        Self {
            api: API.into(),
            template: Definition::App(t),
            values: Values {
                name,
                ..Default::default()
            },
        }
    }
    fn agent(spec: Spec, profile: String, baseline: Option<String>) -> Self {
        let name = instance_name(&spec.name);
        Self {
            api: API.into(),
            template: Definition::Agent {
                image_sha256: image(spec.ceiling.browser).into(),
                project: spec,
                choices: Default::default(),
            },
            values: Values {
                name,
                profile: Some(profile),
                baseline,
                ..Default::default()
            },
        }
    }
    pub fn policy(name: &str, p: &WorkspacePolicy) -> Self {
        let mut policy = p.clone();
        let baseline = policy.template.take().map(|v| v.baseline);
        let spec = native_spec(name, &policy);
        let profile = spec.profiles.last().unwrap().name.clone();
        Self::agent(spec, profile, baseline)
    }
    pub fn connection(id: &str) -> Result<Self> {
        let (name, policy, baseline) = sessions::definition(id)?;
        check_launch(&policy, baseline.as_deref())?;
        let mut manifest = Self::policy(&name, &policy);
        manifest.values.baseline = baseline;
        Ok(manifest)
    }
    pub fn init(kind: &str, name: &str) -> Result<Self> {
        let m = match kind {
            "browser" => Self::app(personal::Template::browser(name, None)),
            "terminal" => Self::app(personal::Template::terminal(name, None)),
            "agent" => Self::policy(
                name,
                &WorkspacePolicy {
                    max_ttl_seconds: 3600,
                    max_command_seconds: 60,
                    ..Default::default()
                },
            ),
            _ => return Err("Choose browser, terminal or agent.".into()),
        };
        m.plan()?;
        Ok(m)
    }
    pub fn saved(id: &str, selected: Option<&str>) -> Result<Self> {
        let (v, _) = verified(id)?;
        let p = selected.unwrap_or(&v.spec.profiles[0].name).to_owned();
        v.policy(&p)?;
        Ok(Self::agent(v.spec, p, Some(v.baseline)))
    }
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        decode(bytes)
    }
    pub fn load(file: &Path) -> Result<Self> {
        Self::parse(&read(file)?)
    }
    pub fn replace_values(&mut self, file: &Path) -> Result<()> {
        self.values = decode(&read(file)?)?;
        Ok(())
    }
    // A draft omits unset profile overrides. Keep the underlying version
    // serialization stable for older project templates.
    pub fn document(&self) -> Value {
        let mut doc = json!(self);
        if let Some(profiles) = doc
            .pointer_mut("/template/agent/project/profiles")
            .and_then(Value::as_array_mut)
        {
            for p in profiles {
                if let Some(obj) = p.as_object_mut() {
                    obj.retain(|_, val| !val.is_null());
                }
            }
        }
        doc
    }
    pub fn text(&self) -> String {
        serde_json::to_string_pretty(&self.document()).unwrap()
    }
    pub fn profiles(&self) -> Vec<String> {
        match &self.template {
            Definition::App(_) => vec![],
            Definition::Agent { project, .. } => {
                project.profiles.iter().map(|p| p.name.clone()).collect()
            }
        }
    }
    pub fn choices(&self) -> BTreeMap<String, Vec<String>> {
        match &self.template {
            Definition::Agent { choices, .. } => choices.clone(),
            _ => Default::default(),
        }
    }
    pub fn plan(&self) -> Result<Plan> {
        if self.api != API {
            return Err("Use apiVersion deskvm/v1.".into());
        }
        let v = &self.values;
        if !crate::valid_name(&v.name) {
            return Err("Give the instance a short name with letters, digits, - or _.".into());
        }
        let mut version = None;
        let (target, details) = match &self.template {
            Definition::App(t) => {
                if t.is_vault() || !t.current_image() {
                    return Err("Choose a current Browser or Terminal template.".into());
                }
                t.validate()?;
                if v.profile.is_some()
                    || v.baseline.is_some()
                    || v.read_only.is_some()
                    || v.offline.is_some()
                    || v.max_command_seconds.is_some()
                    || v.max_ttl_seconds.is_some()
                    || !v.env.is_empty()
                {
                    return Err("Private apps accept name, cpus and memory_gib. Agent access controls require an agent workspace.".into());
                }
                let mut app = t.clone();
                let [cpu, ram, disk] = t.sizes();
                let c = v.cpus.unwrap_or(cpu.parse().unwrap());
                let r = v.memory_gib.unwrap_or(ram.parse().unwrap());
                if c > cpu.parse().unwrap() || r > ram.parse().unwrap() {
                    return Err("The instance exceeds its VM limits.".into());
                }
                app.edit(&t.label, t.site(), [&c.to_string(), &r.to_string(), &disk])?;
                let details = json!({"app":app,"definition":app.digest(),"network":"standard","agent_access":false});
                (Target::App(app), details)
            }
            Definition::Agent {
                image_sha256,
                project,
                choices,
            } => {
                if image_sha256 != image(project.ceiling.browser) {
                    return Err("The template must pin the current image for this runtime.".into());
                }
                let files = match &v.baseline {
                    Some(id) if projects::valid_id(id) => projects::review::template_files(id)?,
                    Some(_) => {
                        return Err("Select a saved project baseline by its full SHA-256.".into());
                    }
                    None => vec![],
                };
                resolve(project, &files)?;
                let selected = project
                    .profiles
                    .iter()
                    .find(|p| Some(&p.name) == v.profile.as_ref())
                    .ok_or("Select one of the template profiles.")?;
                let mut policy = selected.restrict(&project.ceiling)?;
                for (key, options) in choices {
                    if options.is_empty()
                        || options.len() > 16
                        || options.iter().collect::<BTreeSet<_>>().len() != options.len()
                        || !policy
                            .env
                            .get(key)
                            .is_some_and(|default| options.contains(default))
                    {
                        return Err("Each public choice needs 1–16 options including its default in ceiling.env.".into());
                    }
                    for value in options {
                        let mut check = policy.clone();
                        check.env.insert(key.clone(), value.clone());
                        check.validate()?;
                    }
                }
                for (k, value) in &v.env {
                    if !choices
                        .get(k)
                        .is_some_and(|options| options.contains(value))
                    {
                        return Err(
                            "Only declared public environment choices can be changed.".into()
                        );
                    }
                    policy.env.insert(k.clone(), value.clone());
                }
                let hosts = policy
                    .outbound
                    .as_ref()
                    .map(|r| r.hosts.clone())
                    .unwrap_or_default();
                if v.offline == Some(false) && hosts.is_empty() {
                    return Err("This profile is offline.".into());
                }
                let instance = Profile {
                    name: selected.name.clone(),
                    guidance: policy.guidance.clone(),
                    read_only: v.read_only,
                    cpus: v.cpus,
                    memory_gib: v.memory_gib,
                    max_ttl_seconds: v.max_ttl_seconds,
                    max_command_seconds: v.max_command_seconds,
                    https_hosts: if v.offline == Some(true) {
                        vec![]
                    } else {
                        hosts
                    },
                };
                policy = instance.restrict(&policy)?;
                let mut spec = native_spec(&v.name, &policy);
                spec.environment.clone_from(&project.environment);
                spec.dependencies.clone_from(&project.dependencies);
                let mut active = spec.profiles.pop().unwrap();
                active.name.clone_from(&selected.name);
                spec.profiles = vec![active];
                let review = if let Some(id) = &v.baseline {
                    let reviewed = Version::from_files(spec, id, &files)?;
                    let data = reviewed.review(&files)?;
                    version = Some(reviewed);
                    Some(data)
                } else {
                    None
                };
                let details = json!({"policy":policy,"image_sha256":image_sha256,"profile":v.profile,"baseline":v.baseline,"review":review});
                (Target::Project(policy), details)
            }
        };
        let bytes = serde_json::to_vec(&(self, &details)).map_err(|e| e.to_string())?;
        let output = json!({"name":v.name,"resolved":details,"sha256":sessions::digest(&bytes)});
        Ok(Plan {
            target,
            output,
            version,
        })
    }
    pub fn apply(&self, approved: &str) -> Result<Value> {
        let plan = self.plan()?;
        if plan.output["sha256"] != approved {
            return Err("Review the current template, values and resolved settings together before applying.".into());
        }
        let name = &self.values.name;
        match plan.target {
            Target::App(t) => {
                personal::provision(name, &t)?;
                Ok(json!({"instance":name,"workspace":t.digest(),"state":"stopped"}))
            }
            Target::Project(_) => {
                let v=plan.version.ok_or("Select a reviewed project baseline in values.baseline before saving. No access was granted.")?;
                let id = v.id()?;
                store(&v, &id)?;
                Ok(json!({"version":id,"profile":self.values.profile,"name":name,"granted":false}))
            }
        }
    }
}
pub(crate) fn cli(
    args: &[&str],
    resolve_app: fn(&str) -> Result<personal::Template>,
) -> Result<Value> {
    match args{
        ["init",kind,name]=>Ok(Manifest::init(kind,name)?.document()),
        ["show",id]=>{
            let manifest=match resolve_app(id){
                Ok(t)=>Manifest::app(t),
                Err(_)=>Manifest::saved(id,None).or_else(|_|Manifest::connection(id))?
            };
            Ok(manifest.document())
        }
        ["render",file,rest @ ..] if rest.len()<=1=>{
            let mut m=Manifest::load(Path::new(file))?;
            if let Some(path)=rest.first(){m.replace_values(Path::new(path))?;}
            Ok(m.plan()?.output)
        }
        ["apply",file,rest @ ..] if rest.len()==1 || rest.len()==2=>{
            let mut m=Manifest::load(Path::new(file))?;
            if rest.len()==2{m.replace_values(Path::new(rest[0]))?;}
            m.apply(rest.last().unwrap())
        }
        _=>Err("Usage: deskvm workspaces manifest init browser|terminal|agent NAME | show ID | render FILE [VALUES] | apply FILE [VALUES] REVIEWED_SHA256".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_round_trip_preserves_approval() {
        for kind in ["agent", "browser", "terminal"] {
            let m = Manifest::init(kind, "My setup").unwrap();
            let before = m.plan().unwrap().output;
            let text = m.text();
            let next = Manifest::parse(text.as_bytes()).unwrap();
            assert_eq!(before, next.plan().unwrap().output);
            assert_eq!(next.values.name, "my-setup");
            assert_eq!(next.text(), text);
        }
    }

    #[test]
    fn app_values_cannot_switch_the_site_or_network() {
        let mut m = Manifest::init("browser", "Login").unwrap();
        m.values.offline = Some(true);
        assert!(m.plan().is_err());
        assert!(decode::<Values>(br#"{"name":"other","host":"example.org"}"#).is_err());
        assert!(decode::<Values>(br#"{"name":"other","name":"copy"}"#).is_err());
        assert!(decode::<Values>(&vec![b' '; LIMIT as usize + 1]).is_err());
    }

    #[test]
    fn narrowing_keeps_template_limits() {
        let mut m = Manifest::init("agent", "Review").unwrap();
        let prev = m.plan().unwrap().output;
        m.values.profile = Some("inspect".into());
        let read = m.plan().unwrap().output;
        assert_ne!(read["sha256"], prev["sha256"]);
        assert_eq!(read["resolved"]["policy"]["read_only"], true);
        m.values.read_only = Some(false);
        assert!(m.plan().is_err());
        m.values.read_only = None;
        m.values.env.insert("APP_STAGE".into(), "undeclared".into());
        assert!(m.plan().is_err());
        m.values.env.clear();
        m.values.max_command_seconds = Some(61);
        assert!(m.plan().is_err());
    }

    #[test]
    fn the_agent_image_and_public_choices_are_pinned() {
        let mut m = Manifest::init("agent", "Research").unwrap();
        if let Definition::Agent {
            choices, project, ..
        } = &mut m.template
        {
            choices.insert("APP_MODE".into(), vec!["one".into(), "two".into()]);
            project.ceiling.env.insert("APP_MODE".into(), "one".into());
        }
        m.values.env.insert("APP_MODE".into(), "two".into());
        assert_eq!(
            m.plan().unwrap().output["resolved"]["policy"]["env"]["APP_MODE"],
            "two"
        );
        if let Definition::Agent { image_sha256, .. } = &mut m.template {
            *image_sha256 = "0".repeat(64);
        }
        assert!(m.plan().is_err());
    }
}
