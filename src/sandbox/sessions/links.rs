//! Navigation references identify a run. The receiving Mac library authorizes access.
use super::*;

pub(crate) const UNAVAILABLE: &str =
    "Workspace unavailable. Open Activity to choose an available run.";

pub(crate) fn parse(url: &str) -> Result<(&str, &str)> {
    let path = url.strip_prefix("deskvm://workspace/").ok_or(UNAVAILABLE)?;
    let (session, run) = path.split_once('/').ok_or(UNAVAILABLE)?;
    for id in [session, run] {
        if id.len() != 32
            || !id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(UNAVAILABLE.into());
        }
    }
    Ok((session, run))
}

pub(super) fn url(session: &Session) -> Result<String> {
    if session.expires <= now()
        || session.deadlines.closed()
        || !matches!(
            session.phase.as_str(),
            "queued"
                | "preparing"
                | "ready"
                | "parking"
                | "parked"
                | "resume_queued"
                | "restoring"
                | "recovery_pending"
        )
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(format!(
        "deskvm://workspace/{}/{}",
        session.session, session.run
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_accepts_only_two_canonical_run_identifiers() {
        let valid = format!("deskvm://workspace/{}/{}", "a".repeat(32), "1".repeat(32));
        assert_eq!(
            parse(&valid).unwrap(),
            ("a".repeat(32).as_str(), "1".repeat(32).as_str())
        );
        for invalid in [
            format!("{valid}/"),
            format!("{valid}?take=true"),
            format!("{valid}#input"),
            valid.replace("deskvm://", "https://"),
            valid.replace("workspace", "user@workspace"),
            valid.replace("workspace", "workspace:80"),
            valid.replace('a', "A"),
            valid.replace('1', "%31"),
            format!("{valid}\nquit"),
            "deskvm://workspace/../..".into(),
        ] {
            assert_eq!(parse(&invalid).unwrap_err(), UNAVAILABLE);
        }
    }
}
