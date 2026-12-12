//! Reuse the guest-only Python file program and chunk boundaries of the SDKs.
use super::*;
const FILE: &str = concat!(
    include_str!("../../../../integrations/deskvm_files.py"),
    "\nexec(FILE)\n"
);
const MAX: usize = 4 * 1024 * 1024;
const CHUNK: usize = 96 * 1024; // encoded size of 72 KiB
fn operation(op: &str, offset: usize) -> String {
    digest(format!("{op}:{offset}").as_bytes())
}

pub(super) fn owns_chunk(op: &str, active: &str) -> bool {
    (0..MAX)
        .step_by(CHUNK / 4 * 3)
        .any(|offset| operation(op, offset) == active)
}
fn length(s: &str) -> Result<usize> {
    let raw = s.trim_end_matches('=');
    if !s.len().is_multiple_of(4)
        || s.len() - raw.len() > 2
        || !raw
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'+'))
    {
        return Err("Invalid base64 file.".into());
    }
    let bytes = s.len() / 4 * 3 - (s.len() - raw.len());
    if bytes > MAX {
        return Err("File exceeds 4 MiB.".into());
    }
    Ok(bytes)
}
pub(super) fn transfer(input: &Value, run: impl Fn(Value) -> Result<Value>) -> Result<Value> {
    let path = field(input, "path")?;
    let op = field(input, "operation")?;
    name(op)?;
    let version = &input["lease"]["version"];
    if let Some(content) = input["content_base64"].as_str() {
        let bytes = length(content)?;
        let stage = digest(op.as_bytes());
        for pos in (0..content.len().max(1)).step_by(CHUNK) {
            let end = (pos + CHUNK).min(content.len());
            let offset = pos / 4 * 3;
            let child = operation(op, offset);
            let last = if end == content.len() { "yes" } else { "no" };
            let r = run(json!({"operation":child,"version":version,"timeout":60,
                "argv":["python3","-I","-c",FILE,"write",path,stage,offset.to_string(),&content[pos..end],last]}))?;
            if r["outcome"] != "exited" || r["exit_code"] != 0 {
                return Ok(bounded(r));
            }
        }
        Ok(json!({"operation":op,"path":path,"bytes":bytes}))
    } else {
        let r = run(
            json!({"operation":op,"version":version,"timeout":60,"argv":["python3","-I","-c",FILE,"read",path]}),
        )?;
        if r["outcome"] != "exited" || r["exit_code"] != 0 {
            return Ok(bounded(r));
        }
        let encoded = field(&r, "stdout")?.trim();
        Ok(json!({"operation":op,"path":path,"bytes":length(encoded)?,"content_base64":encoded}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_input_is_bounded_before_chunking() {
        for bad in ["====", "AAA", "xx=x", "éxx", "x===", "AAA=\n"] {
            assert!(length(bad).is_err());
        }
        assert_eq!(length("").unwrap(), 0);
        assert_eq!(length("YQ==").unwrap(), 1);
        assert!(length(&"YWFh".repeat(MAX / 3 + 1)).is_err());
    }
}
