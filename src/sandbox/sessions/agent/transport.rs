//! Newline-delimited MCP stdio. Discovery has no side effects. Each call is
//! the exact same executable and JSON contract as "agent call".
use super::*;
use std::io::Read;

const LIMIT: u64 = 7 * 1024 * 1024;
struct Call {
    child: Mutex<Child>,
    cancel: Option<(String, Value, bool)>,
}
type Calls = Arc<Mutex<HashMap<String, Arc<Call>>>>;

impl Call {
    // Closing a stdio child does not cancel a retained broker operation.
    // Keep the original chat and lease. No unrelated operation can be selected.
    fn interrupt(&self) {
        let _ = self.child.lock().unwrap().kill();
        let Some((chat, args, writing)) = &self.cancel else {
            return;
        };
        let mut args = args.clone();
        if *writing {
            let ids = &args["lease"];
            let Ok(status) = invoke(
                chat,
                "workspace_status",
                &json!({"workspace":{"session":ids["session"],"run":ids["run"]}}),
            ) else {
                return;
            };
            let Some(active) = status["workspace"]["active"].as_str() else {
                return;
            };
            if !files::owns_chunk(args["operation"].as_str().unwrap(), active) {
                return;
            }
            args["operation"] = json!(active);
        }
        let _ = invoke(chat, "cancel_workspace_command", &args);
    }
}

pub(super) fn read_input() -> Result<Value> {
    let mut bytes = Vec::new();
    io::stdin()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > LIMIT as usize {
        return Err("DeskVM tool input is too large.".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn reply(id: &Value, result: Value) -> Result<()> {
    send(
        &mut io::stdout().lock(),
        &json!({"jsonrpc":"2.0","id":id,"result":result}),
    )
}
fn error(id: &Value, code: i32, reason: &str) -> Result<()> {
    send(
        &mut io::stdout().lock(),
        &json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":reason}}),
    )
}
fn output(response: Result<Value>) -> Value {
    match response {
        Ok(mut obj) => {
            let png = obj.as_object_mut().and_then(|o| o.remove("png"));
            let mut content = vec![json!({"type":"text","text":obj.to_string()})];
            if let Some(Value::String(png)) = png {
                content.push(json!({"type":"image","mimeType":"image/png","data":png}))
            }
            json!({"content":content,"structuredContent":obj,"isError":false})
        }
        Err(reason) => json!({"content":[{"type":"text","text":reason}],"isError":true}),
    }
}

fn start(calls: &Calls, id: &Value, p: &Value, chat: &str) -> Result<()> {
    let tool = field(p, "name")?;
    let input = p.get("arguments").cloned().unwrap_or(json!({}));
    schema::validate(tool, &input)?;
    name(chat)?;
    let mut table = calls.lock().unwrap();
    if table.len() >= 8 || table.contains_key(&id.to_string()) {
        return Err("DeskVM request already active or busy.".into());
    }
    let mut child = Command::new(crate::cli::executable().map_err(|e| e.to_string())?)
        .args(["agent", "call", tool, "--conversation", chat])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let stderr = child.stderr.take().unwrap();
    let cancel = matches!(
        tool,
        "execute_in_workspace" | "read_workspace_file" | "write_workspace_file"
    )
    .then(|| {
        (
            chat.to_owned(),
            json!({"lease":input["lease"],"operation":input["operation"]}),
            tool == "write_workspace_file",
        )
    });
    let child = Arc::new(Call {
        child: Mutex::new(child),
        cancel,
    });
    let id = id.clone();
    table.insert(id.to_string(), child.clone());
    drop(table);
    let calls = calls.clone();
    thread::spawn(move || {
        let diagnostic = thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.take(32768).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).trim().to_owned()
        });
        let sent = send(&mut stdin, &input);
        drop(stdin);
        let result = frame(&mut stdout, REPLY_LIMIT);
        drop(stdout);
        let status = child.child.lock().unwrap().wait();
        let message = diagnostic.join().unwrap_or_default();
        let r = match status {
            Ok(s) if s.success() => sent
                .and(result)
                .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string())),
            _ => Err(if message.is_empty() {
                "DeskVM call interrupted. Check the original request before retrying.".into()
            } else {
                message
            }),
        };
        let mut table = calls.lock().unwrap();
        if table
            .get(&id.to_string())
            .is_some_and(|c| Arc::ptr_eq(c, &child))
        {
            table.remove(&id.to_string());
            drop(table);
            let _ = reply(&id, output(r));
        }
    });
    Ok(())
}

pub(super) fn serve(config: Option<&str>) -> Result<()> {
    let env = ["CODEX_THREAD_ID", "CLAUDE_CODE_SESSION_ID"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|id| !id.is_empty()));
    let fixed = config.or(env.as_deref());
    let fallback = format!("chat-{}", unique()?);
    let calls = Calls::default();
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut initialized = false;
    loop {
        let mut line = Vec::new();
        let n = (&mut reader)
            .take(LIMIT + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 || n > LIMIT as usize {
            break;
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
            error(&Value::Null, -32700, "Invalid JSON")?;
            continue;
        };
        let params = &msg["params"];
        let method = msg["method"].as_str().unwrap_or_default();
        if msg["jsonrpc"] != "2.0" || method.is_empty() {
            error(&Value::Null, -32600, "Invalid request")?;
            continue;
        }
        let Some(id) = msg.get("id") else {
            if method == "notifications/cancelled"
                && let Some(c) = calls
                    .lock()
                    .unwrap()
                    .remove(&params["requestId"].to_string())
            {
                thread::spawn(move || c.interrupt());
            }
            continue;
        };
        if !id.is_string() && !id.is_i64() {
            error(&Value::Null, -32600, "Invalid request ID")?;
            continue;
        }
        match method {
            "initialize" if !initialized => {
                initialized = true;
                let version = match params["protocolVersion"].as_str() {
                    Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")) => v,
                    _ => "2025-11-25",
                };
                reply(
                    id,
                    json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},
                    "serverInfo":{"name":"DeskVM","version":env!("CARGO_PKG_VERSION")}}),
                )?;
            }
            "ping" => reply(id, json!({}))?,
            "resources/list" if initialized => reply(id, json!({"resources":[]}))?,
            "resources/templates/list" if initialized => {
                reply(id, json!({"resourceTemplates":[]}))?
            }
            "prompts/list" if initialized => reply(id, json!({"prompts":[]}))?,
            "tools/list" if initialized => reply(id, json!({"tools":schema::tools()}))?,
            "tools/call" if initialized => {
                let chat = match (fixed, params["_meta"].get("io.deskvm/conversation")) {
                    (Some(trusted), Some(v)) if v != trusted => {
                        error(id, -32602, "Conversation mismatch")?;
                        continue;
                    }
                    (Some(trusted), _) => trusted,
                    (_, Some(v)) => v.as_str().unwrap_or_default(),
                    _ => &fallback,
                };
                if let Err(e) = start(&calls, id, params, chat) {
                    reply(id, output(Err(e)))?;
                }
            }
            _ => error(id, -32601, "Unknown or unavailable method")?,
        }
    }
    let pending = std::mem::take(&mut *calls.lock().unwrap());
    for child in pending.values() {
        child.interrupt();
    }
    Ok(())
}
