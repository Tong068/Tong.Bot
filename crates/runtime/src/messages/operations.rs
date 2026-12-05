//! Durable claims for single-use remote references (approval and poke recall).
//! A crash/cancellation after claiming is uncertain and must never cause replay.
use super::*;

pub fn claim_operation(root: &Path, key: &str) -> Result<()> {
    crate::core::check(!key.is_empty() && key.len() <= 512, "OPERATION_KEY_INVALID")?;
    let mut conn = open(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let inserted = tx.execute("INSERT INTO operation_results(identity,delivery) VALUES(?1,'unknown') ON CONFLICT DO NOTHING", [key]).map_err(db_error)?;
    if inserted == 0 {
        let state: String = tx
            .query_row(
                "SELECT delivery FROM operation_results WHERE identity=?1",
                [key],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        return Err(Error {
            code: if state == "server-accepted" {
                "OPERATION_ALREADY_ACCEPTED"
            } else {
                "OPERATION_RESULT_UNKNOWN"
            },
        });
    }
    tx.commit().map_err(db_error)
}
pub fn finish_operation(root: &Path, key: &str, delivery: &str) -> Result<()> {
    let conn = open(root)?;
    match delivery {
        "not-sent" | "server-rejected" => {
            conn.execute(
                "DELETE FROM operation_results WHERE identity=?1 AND delivery='unknown'",
                [key],
            )
            .map_err(db_error)?;
        }
        "server-accepted" => {
            conn.execute(
                "UPDATE operation_results SET delivery='server-accepted' WHERE identity=?1",
                [key],
            )
            .map_err(db_error)?;
        }
        _ => {} // An unknown outcome keeps the claim, also after process restart.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_use_claims_survive_reopen_and_separate_owners() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join(".private/owner-a");
        let b = tmp.path().join(".private/owner-b");
        for key in ["group:1:2:3:0", "poke:synthetic"] {
            claim_operation(&a, key).unwrap();
            assert_eq!(
                claim_operation(&a, key).unwrap_err().code,
                "OPERATION_RESULT_UNKNOWN"
            );
            claim_operation(&b, key).unwrap();
            finish_operation(&a, key, "unknown").unwrap();
            assert!(claim_operation(&a, key).is_err());
            finish_operation(&a, key, "server-accepted").unwrap();
            assert_eq!(
                claim_operation(&a, key).unwrap_err().code,
                "OPERATION_ALREADY_ACCEPTED"
            );
        }
    }
    #[test]
    fn only_definite_nonacceptance_releases_a_claim() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".private");
        for result in ["not-sent", "server-rejected"] {
            claim_operation(&root, "request").unwrap();
            finish_operation(&root, "request", result).unwrap();
        }
        claim_operation(&root, "request").unwrap();
        assert!(claim_operation(&root, "request").is_err());
    }
}
