//! Server-owned approval lookup continuations. No caller-controlled cursor can
//! skip inboxes or supply an approval transaction. Dropping a lookup before the
//! write restores its last fully validated page, including a pending candidate.
use super::*;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

#[derive(Clone)]
struct State {
    cursors: InboxCursor,
    visited: [std::collections::HashSet<u64>; 2],
    candidate: Option<Request>,
}
struct Entry {
    scope: String,
    expires: Instant,
    state: Option<State>, // None means a caller owns the lease.
}
type Cache = Mutex<HashMap<String, Entry>>;
fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}
struct Lease {
    token: String,
    state: Option<State>,
}
impl Lease {
    fn open(scope: &str, token: Option<&str>, seed: Vec<Request>) -> Result<Self, Value> {
        let mut cache = cache().lock().unwrap();
        let now = Instant::now();
        cache.retain(|_, e| e.state.is_none() || e.expires > now);
        let (token, state) = if let Some(token) = token {
            let entry = cache
                .get_mut(token)
                .ok_or_else(|| failed(100, "REQUEST_RESOLUTION_EXPIRED"))?;
            if entry.scope != scope {
                return Err(failed(1400, "REQUEST_RESOLUTION_SCOPE_MISMATCH"));
            }
            let state = entry
                .state
                .take()
                .ok_or_else(|| failed(100, "REQUEST_RESOLUTION_BUSY"))?;
            (token.to_owned(), state)
        } else {
            if cache.len() >= 128 {
                return Err(failed(100, "REQUEST_RESOLUTION_CAPACITY"));
            }
            let mut state = State {
                cursors: (Some(0), Some(0)),
                visited: std::array::from_fn(|_| std::collections::HashSet::from([0])),
                candidate: None,
            };
            for request in seed {
                state.select(request)?;
            }
            let token = uuid::Uuid::new_v4().to_string();
            cache.insert(
                token.clone(),
                Entry {
                    scope: scope.into(),
                    expires: now,
                    state: None,
                },
            );
            (token, state)
        };
        Ok(Self {
            token,
            state: Some(state),
        })
    }
    fn checkpoint(&self) -> Value {
        json!({"resolution_cursor":self.token,"read_stage":"approval_lookup","delivery":"not-sent"})
    }
    fn finish(mut self) -> Result<Request, Value> {
        let state = self.state.take().unwrap();
        cache().lock().unwrap().remove(&self.token);
        progress::checkpoint(json!({}));
        state
            .candidate
            .ok_or_else(|| failed(100, "GROUP_REQUEST_NOT_FOUND"))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(state) = self.state.take() {
            let mut cache = cache().lock().unwrap();
            if let Some(entry) = cache.get_mut(&self.token) {
                entry.state = Some(state);
                entry.expires = Instant::now() + Duration::from_secs(300);
            }
        }
    }
}
impl State {
    fn select(&mut self, request: Request) -> Result<(), Value> {
        if let Some(old) = &self.candidate {
            if old.flag() != request.flag() {
                return Err(failed(100, "GROUP_REQUEST_AMBIGUOUS"));
            }
            // The local invitation card and its remote inbox representation
            // have the same canonical identity; retain the remote transaction.
            if !old.trans.is_empty() && old.trans != request.trans {
                return Err(failed(100, "REQUEST_IDENTITY_CHANGED"));
            }
        }
        self.candidate = Some(request);
        Ok(())
    }
}
pub(super) async fn resolve<F, Fut>(
    scope: &str,
    token: Option<&str>,
    seed: Vec<Request>,
    matches: impl Fn(&Request) -> bool,
    mut fetch: F,
    max_pages: usize,
) -> Result<Request, Value>
where
    F: FnMut(bool, u64, u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<codec::Field>, Value>>,
{
    let not_sent = |mut error: Value| {
        error["delivery"] = "not-sent".into();
        error
    };
    let mut lease = Lease::open(scope, token, seed).map_err(not_sent)?;
    progress::checkpoint(lease.checkpoint());
    let started = Instant::now();
    let result = async {
        let mut pages = 0;
        for filtered in [false, true] {
            loop {
                let state = lease.state.as_ref().unwrap();
                let Some(cursor) = (if filtered {
                    state.cursors.1
                } else {
                    state.cursors.0
                }) else {
                    break;
                };
                if pages >= max_pages || started.elapsed() >= Duration::from_secs(60) {
                    return Err(failed(100, "REQUEST_PAGE_LIMIT"));
                }
                pages += 1;
                let fields = fetch(filtered, cursor, 100).await?;
                let rows = parse_page(&fields, 100, filtered).map_err(business_error)?;
                let end = codec::scalar(&fields, 4).map_err(business_error)?;
                if end.is_some_and(|v| v > 1) {
                    return Err(failed(100, "REQUEST_END_INVALID"));
                }
                let next = codec::scalar(&fields, 2)
                    .map_err(business_error)?
                    .unwrap_or(0);
                if end == Some(0) && next == 0 {
                    return Err(failed(100, "REQUEST_CURSOR_STALLED"));
                }
                let next = if end == Some(1) {
                    None
                } else {
                    (next != 0).then_some(next)
                };
                // Commit candidate and cursor together, only after the entire
                // page passes identity and ambiguity checks.
                let mut staged = state.clone();
                if let Some(next) = next
                    && !staged.visited[usize::from(filtered)].insert(next)
                {
                    return Err(failed(100, "REQUEST_CURSOR_STALLED"));
                }
                if staged.visited.iter().map(|v| v.len()).sum::<usize>() > 10000 {
                    return Err(failed(100, "REQUEST_RESOLUTION_SCAN_LIMIT"));
                }
                let mut seen = std::collections::HashSet::new();
                for request in rows {
                    if !seen.insert(request.flag()) {
                        return Err(failed(100, "REQUEST_DUPLICATE"));
                    }
                    if request.state == 1 && matches(&request) {
                        staged.select(request)?;
                    }
                }
                if filtered {
                    staged.cursors.1 = next;
                } else {
                    staged.cursors.0 = next;
                }
                lease.state = Some(staged);
                progress::checkpoint(lease.checkpoint());
            }
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => lease.finish().map_err(not_sent),
        Err(error) => {
            let mut error = progress::preserve(error, &lease.checkpoint());
            // Lookup only reads, even if the failed SSO transport is uncertain.
            error["delivery"] = "not-sent".into();
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::wire_page;
    use super::*;
    #[tokio::test]
    async fn invitation_seed_and_remote_transaction_merge_without_false_ambiguity() {
        let mut fields = super::super::tests::wire_page(&[1], 0, 1);
        if let codec::Value::Bytes(raw) = &mut fields[0].value {
            *raw = [
                uint(1, 1),
                uint(2, 2),
                uint(3, 1),
                bytes(4, uint(1, 42)),
                bytes(14, b"transaction"),
            ]
            .concat();
        }
        let remote = parse_page(&fields, 100, false).unwrap().remove(0);
        let mut card = remote.clone();
        card.trans.clear();
        let q = resolve(
            &uuid::Uuid::new_v4().to_string(),
            None,
            vec![card],
            |_| true,
            |f, _, _| {
                std::future::ready(Ok(if f {
                    super::super::tests::wire_page(&[], 0, 1)
                } else {
                    fields.clone()
                }))
            },
            2,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(q.trans, b"transaction");
        assert_eq!(q.flag(), remote.flag());
    }
    #[tokio::test]
    async fn transport_failure_keeps_candidate_and_the_first_unread_inbox() {
        let scope = uuid::Uuid::new_v4().to_string();
        let error = resolve(
            &scope,
            None,
            vec![],
            |_| true,
            |f, _, _| {
                std::future::ready(if f {
                    Err(failed(100, "SSO_IO"))
                } else {
                    Ok(wire_page(&[1], 0, 1))
                })
            },
            2,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error["delivery"], "not-sent");
        let q = resolve(
            &scope,
            error["resolution_cursor"].as_str(),
            vec![],
            |_| true,
            |f, c, _| {
                assert!(f);
                assert_eq!(c, 0);
                std::future::ready(Ok(wire_page(&[], 0, 1)))
            },
            1,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(q.seq, 1);
    }
    #[tokio::test]
    async fn budget_resume_keeps_candidate_and_checks_both_inboxes_before_approval() {
        let scope = uuid::Uuid::new_v4().to_string();
        let error = resolve(
            &scope,
            None,
            vec![],
            |q| q.seq == 1,
            |f, c, _| {
                assert!(!f);
                assert_eq!(c, 0);
                std::future::ready(Ok(wire_page(&[1], 10, 0)))
            },
            1,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error["wording"], "REQUEST_PAGE_LIMIT");
        assert_eq!(error["delivery"], "not-sent");
        let token = error["resolution_cursor"].as_str().unwrap();
        let mismatch = resolve(
            "another-owner",
            Some(token),
            vec![],
            |_| true,
            |_, _, _| async { panic!() },
            1,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(mismatch["wording"], "REQUEST_RESOLUTION_SCOPE_MISMATCH");
        let mut calls = vec![];
        let found = resolve(
            &scope,
            Some(token),
            vec![],
            |q| q.seq == 1,
            |f, c, _| {
                calls.push((f, c));
                std::future::ready(Ok(wire_page(&[], 0, 1)))
            },
            2,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(found.seq, 1);
        assert_eq!(calls, [(false, 10), (true, 0)]);
        let used = resolve(
            &scope,
            Some(token),
            vec![],
            |_| true,
            |_, _, _| async { panic!() },
            1,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(used["wording"], "REQUEST_RESOLUTION_EXPIRED");
    }
    #[tokio::test]
    async fn ambiguity_and_cycles_never_return_a_candidate_for_writing() {
        for cycle in [false, true] {
            let scope = uuid::Uuid::new_v4().to_string();
            let error = resolve(
                &scope,
                None,
                vec![],
                |_| true,
                |_f, _c, _| {
                    std::future::ready(Ok(if cycle {
                        wire_page(&[], 10, 0)
                    } else {
                        wire_page(&[1], 0, 1)
                    }))
                },
                3,
            )
            .await
            .err()
            .unwrap();
            assert_eq!(
                error["wording"],
                if cycle {
                    "REQUEST_CURSOR_STALLED"
                } else {
                    "GROUP_REQUEST_AMBIGUOUS"
                }
            );
            assert_eq!(error["delivery"], "not-sent");
        }
    }
    #[tokio::test]
    async fn cancellation_releases_lease_and_resumes_first_unread_page() {
        let scope = uuid::Uuid::new_v4().to_string();
        let error = progress::run(Duration::from_millis(10), async {
            resolve(
                &scope,
                None,
                vec![],
                |q| q.seq == 1,
                |_, c, _| async move {
                    if c == 0 {
                        Ok(wire_page(&[1], 10, 0))
                    } else {
                        std::future::pending().await
                    }
                },
                3,
            )
            .await
            .map(|_| Value::Null)
        })
        .await
        .unwrap_err();
        assert_eq!(error["wording"], "ACTION_TIMEOUT");
        assert_eq!(error["delivery"], "not-sent");
        let token = error["resolution_cursor"].as_str().unwrap();
        let held = Lease::open(&scope, Some(token), vec![]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            Lease::open(&scope, Some(token), vec![]).err().unwrap()["wording"],
            "REQUEST_RESOLUTION_BUSY"
        );
        drop(held);
        let mut calls = vec![];
        let result = resolve(
            &scope,
            Some(token),
            vec![],
            |q| q.seq == 1,
            |f, c, _| {
                calls.push((f, c));
                std::future::ready(Ok(wire_page(&[], 0, 1)))
            },
            2,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(result.seq, 1);
        assert_eq!(calls, [(false, 10), (true, 0)]);
    }
}
