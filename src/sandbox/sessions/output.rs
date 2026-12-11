//! Per-lease output for explicitly streamed harness commands. Guest bytes travel
//! on the private worker pipe. Only the broker can serve pages to a client.
use super::*;
use std::io::Read;

const PAGE_BYTES: usize = 8192;
const FRAME_BYTES: usize = 32768;

// O and E frames precede the worker's usual single JSON object. On this pipe
// commands run serially and only the guest reader writes before the final reply.
pub(in crate::sandbox) enum Pipe {
    Stdout,
    Stderr,
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let channel = match self {
            Self::Stdout => b'O',
            Self::Stderr => b'E',
        };
        let mut pipe = io::stdout().lock();
        pipe.write_all(&[channel])?;
        pipe.write_all(&(bytes.len() as u32).to_be_bytes())?;
        pipe.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cursor {
    stream: String,
    stdout: usize,
    stderr: usize,
}

#[derive(Default)]
struct Buffer {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    terminal: Option<Value>,
}

#[derive(Clone)]
pub(super) struct Stream {
    version: i64,
    id: String,
    data: Arc<Mutex<Buffer>>,
}

impl Stream {
    pub(super) fn new(version: i64) -> Result<Self> {
        Ok(Self {
            version,
            id: unique()?,
            data: Arc::default(),
        })
    }

    fn receive(&self, worker: &Worker) -> Result<Value> {
        let mut pipe = worker.output.lock().unwrap();
        loop {
            let mut header = [0; 5];
            match pipe.fill_buf().map_err(|e| e.to_string())?.first() {
                Some(b'{') => break,
                Some(b'O' | b'E') => {}
                _ => return Err("Missing or invalid command output frame.".into()),
            }
            pipe.read_exact(&mut header).map_err(|e| e.to_string())?;
            let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            if len == 0 || len > FRAME_BYTES {
                return Err("Invalid command output size.".into());
            }
            let mut bytes = vec![0; len];
            pipe.read_exact(&mut bytes).map_err(|e| e.to_string())?;
            let mut data = self.data.lock().unwrap();
            if data.stdout.len() + data.stderr.len() + len > super::super::MAX_OUTPUT {
                return Err("Command output limit exceeded.".into());
            }
            if header[0] == b'O' {
                data.stdout.extend_from_slice(&bytes);
            } else {
                data.stderr.extend_from_slice(&bytes);
            }
        }
        drop(pipe);
        let mut reply = worker.receive()?;
        // Preserve the original final result and journal quota. Retained memory
        // is bounded by that quota plus a single in-flight guest output limit.
        let mut data = self.data.lock().unwrap();
        data.stdout.shrink_to_fit();
        data.stderr.shrink_to_fit();
        reply["stdout"] = json!(String::from_utf8_lossy(&data.stdout));
        reply["stderr"] = json!(String::from_utf8_lossy(&data.stderr));
        Ok(reply)
    }

    fn page(&self, op: &str, cursor: Option<Cursor>) -> Result<Value> {
        let mut next = cursor.unwrap_or_else(|| Cursor {
            stream: self.id.clone(),
            stdout: 0,
            stderr: 0,
        });
        if next.stream != self.id {
            return Err("The cursor belongs to a different command.".into());
        }
        let data = self.data.lock().unwrap();
        let terminal = data.terminal.is_some();
        let stdout = chunk(&data.stdout, &mut next.stdout, terminal)?;
        let stderr = chunk(&data.stderr, &mut next.stderr, terminal)?;
        let mut page = data.terminal.clone().unwrap_or_else(|| {
            json!({
                "operation":op, "outcome":"pending", "exit_code":null
            })
        });
        page["done"] =
            json!(terminal && next.stdout == data.stdout.len() && next.stderr == data.stderr.len());
        page["stdout"] = json!(stdout);
        page["stderr"] = json!(stderr);
        page["next_cursor"] = json!(next);
        Ok(page)
    }
}

// Advance in source bytes. An incomplete UTF-8 character waits for the next
// guest frame or page. Invalid bytes follow the normal command's lossy decoding.
fn chunk(bytes: &[u8], offset: &mut usize, terminal: bool) -> Result<String> {
    let rest = bytes
        .get(*offset..)
        .ok_or("Command cursor is past the available output.")?;
    let mut end = rest.len().min(PAGE_BYTES);
    if end < rest.len() || !terminal {
        let tail = &rest[end.saturating_sub(3)..end];
        if let Some(i) = tail.iter().rposition(|b| *b >= 0xc2)
            && std::str::from_utf8(&tail[i..]).is_err_and(|e| e.error_len().is_none())
        {
            end -= tail.len() - i;
        }
    }
    *offset += end;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

fn authorize(s: &Session, version: i64) -> Result<()> {
    if s.phase != "ready"
        || s.expires <= now()
        || s.deadlines.closed()
        || s.owner != "agent"
        || s.version != version
    {
        return Err("Control changed or workspace is unavailable.".into());
    }
    Ok(())
}

pub(super) fn page(
    b: &Broker,
    s: &Session,
    version: i64,
    op: &str,
    cursor: Option<Cursor>,
) -> Result<Value> {
    authorize(s, version)?;
    let worker = b
        .workers
        .get(&s.session)
        .ok_or("Workspace VM unavailable.")?;
    let streams = worker.streams.lock().unwrap();
    let stream = streams
        .get(op)
        .filter(|stream| stream.version == version)
        .ok_or("No streamed command for this operation and control version.")?;
    stream.page(op, cursor)
}

fn status(op: &str, reply: &Value) -> Value {
    json!({"operation":op, "outcome":reply["outcome"], "exit_code":reply["exit_code"]})
}

pub(super) fn replay(s: &Session, version: i64, op: &str, reply: &Value) -> Result<Value> {
    if reply["outcome"] != "unknown" {
        authorize(s, version)?;
    }
    Ok(status(op, reply))
}

pub(super) fn start(
    shared: &Shared,
    mut broker: std::sync::MutexGuard<'_, Broker>,
    worker: Arc<Worker>,
    session: &str,
    op: &str,
    stream: Stream,
    submit: Result<()>,
) -> Result<Value> {
    if let Err(error) = submit {
        lost(&mut broker, session, &error)?;
        return Err(format!("Operation outcome unknown: {error}"));
    }
    worker
        .streams
        .lock()
        .unwrap()
        .insert(op.to_owned(), stream.clone());
    let service = shared.clone();
    let id = session.to_owned();
    let operation = op.to_owned();
    // A CLI or MCP disconnect must not orphan the worker's output pipe.
    let reader = thread::Builder::new().spawn(move || {
        let result = stream.receive(&worker);
        // Make final status visible to cursor readers in the same critical
        // section as completion of the operation and handoff in the journal.
        let mut broker = service.lock().unwrap();
        let terminal = match finish_command(&mut broker, &id, &operation, result, false) {
            Ok(reply) => status(&operation, &reply),
            Err(_) => json!({"operation":operation,"outcome":"unknown","exit_code":null}),
        };
        stream.data.lock().unwrap().terminal = Some(terminal);
    });
    if let Err(error) = reader {
        lost(&mut broker, session, &error.to_string())?;
        return Err("Could not read command output. Operation outcome unknown.".into());
    }
    Ok(json!({"operation":op,"outcome":"pending","exit_code":null}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_command_fingerprints_still_match_after_deserialization() {
        let original = r#"{"argv":["echo","one"],"timeout":15,"grant":"only-once"}"#;
        let mut job: Job = serde_json::from_str(original).unwrap();
        assert!(!job.stream);
        assert_eq!(serde_json::to_string(&job).unwrap(), original);
        job.stream = true;
        assert_ne!(serde_json::to_string(&job).unwrap(), original);
    }

    #[test]
    fn output_survives_partial_characters_and_malformed_bytes() {
        for split in 0..=4 {
            let mut bytes = vec![b'x'; PAGE_BYTES - split];
            bytes.extend_from_slice("🚀".as_bytes());
            bytes.extend_from_slice(b"\xff\x00end\xf0\x9f");
            let mut offset = 0;
            let mut text = chunk(&bytes[..PAGE_BYTES], &mut offset, false).unwrap();
            text += &chunk(&bytes, &mut offset, false).unwrap();
            assert_eq!(offset, bytes.len() - 2);
            text += &chunk(&bytes, &mut offset, true).unwrap();
            assert_eq!(text, String::from_utf8_lossy(&bytes));
            assert_eq!(offset, bytes.len());
        }
    }
}
