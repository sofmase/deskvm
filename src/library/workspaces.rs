//! Owner-only inventory. Definition identity never comes from a display name.
//! Serialize a positive list of metadata, never a client, policy or journal row.
use super::*;
use crate::personal::{self, Template};
use crate::sandbox::templates::{definitions, manifest::Manifest};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub workspaces: Vec<Workspace>,
    pub live: bool,
    pub unavailable: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Workspace {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub saved: bool,
    #[serde(default)]
    pub draft: bool,
    pub chat_request: bool,
    pub approved_https: bool,
    pub current: bool,
    pub instances: Vec<Instance>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Instance {
    pub id: String,
    pub run: String,
    pub name: String,
    pub status: String,
    pub running: bool,
    pub attention: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<String>,
    #[serde(default)]
    pub app_ready: bool,
}

impl Workspace {
    fn app(t: &Template) -> Self {
        Self {
            id: t.digest(),
            name: t.label.clone(),
            kind: t.kind().into(),
            current: t.current_image(),
            ..Self::default()
        }
    }
    fn agent(client: &str, project: &str, copy: Option<&str>) -> Self {
        Self {
            id: sessions::workspace_id(client, project, copy),
            name: project.into(),
            kind: "Agent".into(),
            current: true,
            ..Self::default()
        }
    }
    pub fn agent_run(&self) -> bool {
        self.kind == "Agent"
    }
    pub fn attention(&self) -> bool {
        self.instances.iter().any(|i| i.attention)
    }
    pub fn running(&self) -> bool {
        self.instances.iter().any(|i| i.running)
    }
}

impl Snapshot {
    fn include(&mut self, mut item: Workspace, instance: Option<Instance>) {
        if let Some(existing) = self.workspaces.iter_mut().find(|w| w.id == item.id) {
            existing.saved |= item.saved;
            existing.chat_request |= item.chat_request;
            existing.approved_https |= item.approved_https;
            if let Some(i) = instance {
                existing.instances.push(i);
            }
        } else {
            item.instances.extend(instance);
            self.workspaces.push(item);
        }
    }
    pub fn read(manager: Option<&Manager>) -> Self {
        let mut s = Self {
            live: manager.is_some(),
            ..Self::default()
        };
        match personal::profiles::list() {
            Ok(items) => {
                for t in items.into_iter().filter(|t| !t.is_vault()) {
                    s.include(
                        Workspace {
                            saved: true,
                            ..Workspace::app(&t)
                        },
                        None,
                    );
                }
            }
            Err(_) => s.unavailable = true,
        }
        for vm in list_vms() {
            let Ok(t) = personal::get(&vm) else { continue };
            if t.is_vault() {
                continue;
            }
            let Ok(run) = personal::instance(&vm) else {
                s.unavailable = true;
                continue;
            };
            let status = manager
                .map(|m| m.vm_state(&vm))
                .unwrap_or_else(|| "unknown".into());
            let mut w = Workspace::app(&t);
            if let Ok(Some(pin)) = personal::binding(&vm) {
                w.id = pin.id;
            }
            s.include(
                w,
                Some(Instance {
                    name: crate::apps::mac_apps::personal_label(&vm, &t),
                    running: manager
                        .is_some_and(|m| m.vz_state(&vm) == VZVirtualMachineState::Running),
                    app_ready: manager.is_some()
                        && apps::ready_for_quick_launch(&vm)
                        && !ops::guest_screen_locked(&vm),
                    forked_from: None,
                    id: vm,
                    run,
                    status,
                    attention: false,
                }),
            );
        }
        if manager.is_some() {
            match sessions::connections() {
                Ok(items) => {
                    for row in items {
                        if (row.get("client_key").is_none() && row["label"] != "Chat workspace")
                            || row["revoked"] != false
                        {
                            continue;
                        }
                        if let (Some(client), Some(project)) =
                            (row["client"].as_str(), row["project"].as_str())
                        {
                            s.include(
                                Workspace {
                                    saved: true,
                                    chat_request: row["client_key"].is_string(),
                                    approved_https: row["policy"]["outbound"].is_object(),
                                    ..Workspace::agent(client, project, None)
                                },
                                None,
                            );
                        }
                    }
                }
                Err(_) => s.unavailable = true,
            }
            match sessions::workspace_index() {
                Ok(items) => {
                    for item in items {
                        let copy = item.origin.as_ref().is_some_and(|o| !o.adopted);
                        let mut w = Workspace::agent(
                            &item.client,
                            &item.project,
                            copy.then_some(&item.session),
                        );
                        if copy {
                            w.name = workspace_name(&item).into();
                        }
                        s.include(
                            w,
                            Some(Instance {
                                name: workspace_name(&item).into(),
                                attention: workspace_group(&item) == 0,
                                running: item.phase == "ready",
                                status: workspace_state(&item).into(),
                                forked_from: item.parent,
                                app_ready: false,
                                id: item.session,
                                run: item.run,
                            }),
                        );
                    }
                }
                Err(_) => s.unavailable = true,
            }
        }
        match definitions::listed() {
            Ok(docs) => {
                let mut connections = std::collections::HashMap::new();
                for w in s.workspaces.iter().filter(|w| w.agent_run()) {
                    match definitions::bound(&w.id) {
                        Ok(Some(pin)) => {
                            connections.insert(w.id.clone(), pin.id);
                        }
                        Ok(None) => (),
                        Err(_) => s.unavailable = true,
                    }
                }
                for (pin, m) in docs {
                    let mut found = false;
                    for w in s
                        .workspaces
                        .iter_mut()
                        .filter(|w| w.id == pin.id || connections.get(&w.id) == Some(&pin.id))
                    {
                        w.name = m.label().to_owned();
                        w.saved = true;
                        found = true;
                    }
                    if !found {
                        s.include(
                            Workspace {
                                id: pin.id,
                                name: m.label().into(),
                                kind: m.kind().into(),
                                current: true,
                                saved: true,
                                draft: m.kind() == "Agent",
                                ..Default::default()
                            },
                            None,
                        )
                    }
                }
            }
            Err(_) => s.unavailable = true,
        }
        for w in &mut s.workspaces {
            w.instances
                .sort_by(|a, b| (!a.attention, &a.id).cmp(&(!b.attention, &b.id)));
        }
        s.workspaces.sort_by(|a, b| {
            (!a.attention(), !a.running(), &a.name, &a.id).cmp(&(
                !b.attention(),
                !b.running(),
                &b.name,
                &b.id,
            ))
        });
        s
    }
}

pub(super) fn source(pin: &str) -> Result<(definitions::Pin, Manifest), String> {
    Manifest::checkout(pin, resolve)
}
pub(super) fn resolve(pin: &str) -> Result<Template, String> {
    let eligible = |t: &Template| !t.is_vault() && t.digest() == pin;
    let t=personal::profiles::get_profile(pin).ok().filter(eligible)
        .or_else(||list_vms().into_iter().filter_map(|v|personal::get(&v).ok()).find(eligible))
        .ok_or("Choose the exact ID of a browser or terminal workspace. For an agent use its paired connection.")?;
    t.validate()?;
    Ok(t)
}

pub(super) fn inventory(m: &Manager) -> String {
    serde_json::to_string(&Snapshot::read(Some(m))).unwrap_or_default()
}

pub(crate) fn cli(args: &[String]) -> Result<String, String> {
    let parts = args.iter().map(String::as_str).collect::<Vec<_>>();
    let snapshot = || match crate::send("workspace-list") {
        Some(data) => serde_json::from_str::<Snapshot>(&data)
            .map_err(|_| "Update the running app to read its workspace list.".to_owned()),
        None => Ok(Snapshot::read(None)),
    };
    let value =
        match parts.as_slice() {
            ["manifest", rest @ ..] => crate::sandbox::templates::manifest::cli(rest, resolve)?,
            ["list"] => serde_json::json!(snapshot()?),
            ["storage"] => crate::workspace_storage::query(None)?,
            ["storage", name] if crate::valid_name(name) => {
                crate::workspace_storage::query(Some(name))?
            }
            ["warm", name] if crate::valid_name(name) => {
                let identity = personal::instance(name)?;
                let reply = crate::send(&format!("workspace-warm {name} {identity}"))
                    .ok_or("Open DeskVM first.")?;
                if !matches!(reply.trim(), "starting" | "ready" | "running") {
                    return Err(reply.trim().to_owned());
                }
                serde_json::json!({"instance":name,"state":reply.trim()})
            }
            ["show", pin] => serde_json::json!(
                snapshot()?
                    .workspaces
                    .into_iter()
                    .find(|w| w.id == *pin)
                    .ok_or("Workspace not found.")?
            ),
            ["new", name, pin] => {
                let (key,m)=source(pin)?;
                personal::deploy(name,&m,&key.id)?;
                serde_json::json!({"workspace":pin,"instance":name,"run":personal::instance(name)?})
            }
            _ => return Err(
                "Usage: deskvm workspaces manifest | list | show ID | new NAME ID | storage [VM] | warm VM"
                    .into(),
            ),
        };
    if matches!(parts.first(), Some(&"manifest")) {
        return serde_json::to_string_pretty(&value).map_err(|e| e.to_string());
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_instances_share_only_exact_definitions() {
        let mut s = Snapshot::default();
        let t = Template::browser("Work", None);
        s.include(
            Workspace {
                saved: true,
                ..Workspace::app(&t)
            },
            None,
        );
        for id in ["first", "second"] {
            s.include(
                Workspace::app(&t),
                Some(Instance {
                    id: id.into(),
                    ..Instance::default()
                }),
            );
        }
        s.include(
            Workspace::app(&Template::browser("Work", Some("other.example"))),
            None,
        );
        s.include(Workspace::agent("a", "Work", None), None);
        s.include(Workspace::agent("a", "Work", Some("copy")), None);
        s.include(Workspace::agent("b", "Work", None), None);
        assert_eq!(s.workspaces.len(), 5);
        assert_eq!(s.workspaces[0].instances.len(), 2);
        assert!(s.workspaces[0].saved);
        assert!(!serde_json::to_string(&s).unwrap().contains("other.example"));
    }
}
