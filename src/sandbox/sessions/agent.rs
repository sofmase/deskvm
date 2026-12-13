//! DeskVM's built-in agent surface. No shell, personal control socket or
//! owner commands are exposed through the tool interface.
use super::*;
pub(crate) mod catalog;
mod files;
mod manifest;
mod schema;
mod starter;
mod transport;

fn field<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key].as_str().ok_or_else(|| format!("Missing {key}."))
}
fn rpc(token: &str, request: Value) -> Result<Value> {
    let command: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
    if matches!(command, Request::Owner { .. }) {
        return Err("Owner action is unavailable.".into());
    }
    let bytes = exchange_request(token, command)?;
    let mut response: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if response["ok"] != true {
        return Err(response["error"]
            .as_str()
            .unwrap_or("Workspace request failed.")
            .into());
    }
    Ok(response["result"].take())
}

fn decision(status: Value, request: &str, after: i64) -> Result<Value> {
    let state = &status["workspace"];
    let events = status["events"]
        .as_array()
        .ok_or("Missing workspace events.")?;
    let cursor = events
        .last()
        .and_then(|e| e["seq"].as_i64())
        .unwrap_or(after);
    let result = |kind: &str| json!({"outcome":kind,"next_cursor":cursor,"workspace":state});
    if state["phase"] == "retained" {
        return Ok(result(if state["stopped_request"] == request {
            field(state, "run_stopped")?
        } else {
            "superseded"
        }));
    }
    for event in events {
        if matches!(event["kind"].as_str(), Some("returned" | "declined"))
            && event["data"]["request"] == request
        {
            if state["phase"] == "ready"
                && state["owner"] == "agent"
                && state.get("pending") == Some(&Value::Null)
                && state["version"].as_i64().is_some_and(|v| v > 0)
                && event["data"]["version"] == state["version"]
            {
                return Ok(
                    json!({"outcome":"ready","decision":event,"next_cursor":event["seq"],
                    "lease":{"session":state["session"],"run":state["run"],"version":state["version"]}}),
                );
            }
            return Ok(result("superseded"));
        }
    }
    Ok(result(if state["phase"] == "ready" {
        "pending"
    } else {
        field(state, "phase")?
    }))
}

fn bounded(mut value: Value) -> Value {
    for k in ["stdout", "stderr"] {
        if let Some(output) = value[k].as_str()
            && output.chars().nth(8192).is_some()
        {
            value[k] = json!(output.chars().take(8192).collect::<String>());
            value[format!("{k}_truncated")] = json!(true);
        }
    }
    value
}

fn disposable_run(args: &Value) -> Result<Value> {
    let mut c = Command::new(crate::cli::executable().map_err(|e| e.to_string())?);
    c.args([
        "sandbox",
        "run",
        "--light",
        "--json",
        "--cancel-on-stdin-close",
    ]);
    if let Some(n) = args["timeout"].as_u64() {
        c.arg("--timeout").arg(n.to_string());
    }
    c.arg("--").args(
        args["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap()),
    );
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let _lifetime = child.stdin.take();
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    serde_json::from_slice(&output.stdout)
        .map(bounded)
        .map_err(|_| "No disposable VM result. Check DeskVM.".into())
}

fn invoke(chat: &str, tool: &str, input: &Value) -> Result<Value> {
    name(chat)?;
    schema::validate(tool, input)?;
    match tool {
        "deskvm_capabilities" => return catalog::describe(input["feature"].as_str()),
        "workspace_manifest"=>return manifest::invoke(chat,input),
        "run_in_vm" => return disposable_run(input),
        "acquire_workspace" => return starter::acquire(chat, input),
        _ => (),
    }
    let ids = input.get("workspace").unwrap_or(&input["lease"]);
    let key = starter::token(chat, ids)?;
    let call = |action: &str, mut body: Value| {
        body["action"] = json!(action);
        body["session"] = ids["session"].clone();
        body["run"] = ids["run"].clone();
        rpc(&key, body)
    };
    let after = input["after"].as_i64().unwrap_or(0);
    let status = call("reconnect", json!({"after":after}))?;
    let state = &status["workspace"];
    if state["conversation"] != chat
        || state["session"] != ids["session"]
        || state["run"] != ids["run"]
    {
        return Err("Workspace belongs to a different chat or run.".into());
    }
    match tool {
        "workspace_status" => return Ok(status),
        "workspace_decision" => return decision(status, field(input, "request_id")?, after),
        "workspace_activity_link" => return call("activity_link", json!({})),
        _ => (),
    }
    if state["phase"] == "retained" {
        return Err("Agent access ended. Leave the workspace for the owner.".into());
    }
    let mut b = input.clone();
    b.as_object_mut().unwrap().remove("lease");
    b["version"] = ids["version"].clone();
    match tool {
        "execute_in_workspace" => {
            if b.get("timeout").is_none() {
                b["timeout"] = json!(60)
            }
            call("exec", b).map(bounded)
        }
        "read_workspace_file" | "write_workspace_file" => {
            files::transfer(input, |body| call("exec", body))
        }
        "cancel_workspace_command" => call("cancel", b),
        "workspace_command_output" => call("command_output", b),
        "ask_workspace_human" => call("ask", b),
        "report_workspace_task" => call("report_task", b),
        "release_workspace" => call("release", b),
        "observe_workspace_window" => {
            b["image"] = json!(true);
            call("window_observe", b)
        }
        "click_workspace_window" | "key_workspace_window" => {
            let event = if tool == "click_workspace_window" {
                json!({"type":"click","x":b["x"],"y":b["y"]})
            } else {
                json!({"type":"key","code":b["code"],"pressed":b["pressed"]})
            };
            call(
                "window_input",
                json!({"operation":b["operation"],"version":b["version"],"window":b["window"],"event":event}),
            )
        }
        "park_workspace" | "resume_workspace" | "cancel_workspace_resume" => {
            b["operation"] = json!(match tool {
                "park_workspace" => "park",
                "resume_workspace" => "resume",
                _ => "cancel_resume",
            });
            call("lifecycle", b)
        }
        _ => Err("Unsupported workspace operation.".into()),
    }
}

const HELP: &str = "deskvm capabilities [FEATURE]\ndeskvm agent tools\ndeskvm agent call TOOL --conversation CHAT   (JSON arguments on stdin)\ndeskvm agent install codex|claude\ndeskvm mcp [--conversation CHAT]\n\nUse acquire_workspace with source empty, preview, demo, project, web_project, development or workspace. Supply setup for a reusable chat definition, or an owner-provided workspace_id for source workspace. Project access requires the Mac owner's review.";

pub(crate) fn cli(args: &[String]) -> Result<()> {
    let a = args.iter().map(String::as_str).collect::<Vec<_>>();
    let output = match a.as_slice() {
        ["capabilities", rest @ ..] if rest.len() <= 1 => catalog::describe(rest.first().copied())?,
        ["agent", "tools"] => json!(schema::tools()),
        ["agent", "install", host] => catalog::install(host)?,
        ["agent", "call", tool, "--conversation", chat] => {
            let input = transport::read_input()?;
            invoke(chat, tool, &input)?
        }
        ["mcp"] => return transport::serve(None),
        ["mcp", "--conversation", chat] => return transport::serve(Some(chat)),
        ["agent"] | ["agent", "help"] | ["agent", "--help"] | ["mcp", "--help"] => {
            println!("{HELP}");
            return Ok(());
        }
        _ => return Err(HELP.into()),
    };
    send(&mut io::stdout().lock(), &output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_grant_stale_or_unrelated_answers() {
        let mut state = json!({"workspace":{"session":"abc","run":"xyz","version":4,"phase":"ready","pending":null,"owner":"agent"},
            "events":[{"kind":"returned","seq":4,"data":{"request":"q","version":4}}]});
        assert_eq!(
            decision(state.clone(), "q", 0).unwrap()["lease"]["version"],
            4
        );
        assert_eq!(
            decision(state.clone(), "other", 0).unwrap()["outcome"],
            "pending"
        );
        state["workspace"]["owner"] = json!("human");
        assert_eq!(
            decision(state.clone(), "q", 0).unwrap()["outcome"],
            "superseded"
        );
        state["workspace"]["owner"] = json!("agent");
        state["workspace"]["version"] = json!(5);
        assert_eq!(
            decision(state.clone(), "q", 0).unwrap()["outcome"],
            "superseded"
        );
        state["workspace"]["phase"] = json!("retained");
        state["workspace"]["run_stopped"] = json!("kept");
        state["workspace"]["stopped_request"] = json!("q");
        assert_eq!(decision(state, "q", 0).unwrap()["outcome"], "kept");
    }
    #[test]
    fn no_owner_or_host_arguments() {
        for input in [
            json!({"request_id":"r","path":"/tmp"}),
            json!({"request_id":"r","profile":"approved_https"}),
            json!({"request_id":"r","source":"workspace","workspace_id":"not-a-pin"}),
            json!({"request_id":"r","source":"development","workspace_id":"a".repeat(64)}),
            json!({"request_id":"r","source":"workspace","workspace_id":"a".repeat(64),"setup":{"name":"x"}}),
            json!({"request_id":"r","source":"workspace","workspace_id":"a".repeat(64),"approve":true}),
            json!({"request_id":"r","setup":{"name":"x","access":"direct"}}),
            json!({"request_id":"r","approve":true}),
            json!({"request_id":"r","client_key":"key"}),
        ] {
            assert!(schema::validate("acquire_workspace", &input).is_err());
        }
        assert!(schema::validate("acquire_workspace",&json!({"request_id":"r","source":"workspace","profile":"approved_https","workspace_id":"a".repeat(64)})).is_ok());
        assert!(schema::validate("owner", &json!({})).is_err());
        assert!(schema::validate("workspace_decision",&json!({"workspace":{"session":"a".repeat(32),"run":"b".repeat(32)},"request_id":"q"})).is_ok());
    }
}
