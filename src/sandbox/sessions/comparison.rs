//! Two independently captured reviews against one approved baseline.
use super::*;

pub(super) fn capture(
    shared: &Shared,
    left: &str,
    left_version: i64,
    right: &str,
    right_version: i64,
) -> Result<Value> {
    let (left_state, right_state, left_result, right_result) = {
        let b = shared.lock().unwrap();
        let a = b.db.get(left)?;
        let z = b.db.get(right)?;
        if !a.comparable_to(&z) {
            return Err(
                "Choose distinct copies of the same approved project for the same harness.".into(),
            );
        }
        a.admit("human", left_version)?;
        z.admit("human", right_version)?;
        let ar = b.db.latest_harness_result(left)?;
        let zr = b.db.latest_harness_result(right)?;
        (a, z, ar, zr)
    };
    let baseline = left_state.baseline.clone();
    let mut sides = Vec::new();
    for (s, last_result) in [(left_state, left_result), (right_state, right_result)] {
        let started = now();
        let review = owner(
            shared,
            OwnerCommand::Review {
                session: s.session.clone(),
                version: s.version,
            },
        );
        let mut side = json!({"workspace":s.review_provenance(),"last_harness_result":last_result,
            "capture_started":started,"capture_finished":now()});
        match review {
            Ok(review) => side["review"] = review,
            Err(error) => side["error"] = json!(error),
        }
        sides.push(side);
    }
    // A failure on one side must leave the other review available. A changed
    // lease on either side must not return that side's captured files.
    let b = shared.lock().unwrap();
    for side in &mut sides {
        let id = side["workspace"]["session"].as_str().unwrap();
        let version = side["workspace"]["version"].as_i64().unwrap();
        if let Err(error) = b.db.get(id).and_then(|s| s.admit("human", version)) {
            side.as_object_mut().unwrap().remove("review");
            side["error"] = json!(error);
        }
    }
    Ok(
        json!({"baseline":baseline,"complete":sides.iter().all(|s|s.get("review").is_some()),
        "left":sides[0],"right":sides[1]}),
    )
}
