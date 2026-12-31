//! Real SSO/roster/message pipeline regressions. No external QQ or Sign service.
use super::synthetic_peer::{request, response};
use super::*;
use crate::core::codec::{bytes as b, uint as u};
use crate::roster::Snapshot;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

const OWNER: &str = "12345678";
const GROUP: u32 = 123456;
const ADMIN: u32 = 2339890945;
const GROUP_OWNER: u32 = 2339890946;
const MEMBER: u32 = 2339890947;

async fn start_account(
    address: std::net::SocketAddr,
    events: Events,
) -> (
    tempfile::TempDir,
    Arc<Account>,
    CancellationToken,
    JoinHandle<Result<()>>,
) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".private/account");
    let store = Store::acquire(&root).unwrap();
    let mut value = super::session_tests::session_fixture();
    value["d2Key"] = hex::encode([9u8; 16]).into();
    value["ticketTlvs"]["773"] = value["d2Key"].clone();
    value["signingMode"] = 0.into();
    let session = Session::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
    let mut device = crate::device::Device::generate("synthetic-kernel").unwrap();
    device.device_id = session.device_id.clone();
    device.device_name = session.device_name.clone();
    store
        .write("device.json", &serde_json::to_vec(&device).unwrap())
        .unwrap();
    drop(store);
    let mut account = Account::new(root, events, true);
    Arc::get_mut(&mut account).unwrap().address = address.to_string();
    let stop = CancellationToken::new();
    let cancel = stop.clone();
    let this = account.clone();
    let running = tokio::spawn(async move {
        let store = Store::acquire(&this.root).unwrap();
        this.status.lock().unwrap().running = true;
        this.run(session, &store, &cancel, None, None).await
    });
    timeout(Duration::from_secs(5), async {
        while !account.status().await.online {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    (temp, account, stop, running)
}

async fn handshake(listener: TcpListener) -> TcpStream {
    let (mut peer, _) = listener.accept().await.unwrap();
    for command in [sso::ALIVE, sso::REGISTER, sso::D2_HEARTBEAT] {
        let (seq, actual) = request(&mut peer).await;
        assert_eq!(actual, command);
        let body = match command {
            sso::ALIVE => 4u32.to_be_bytes().to_vec(),
            sso::REGISTER => [u(1, 0), u(4, 120)].concat(),
            _ => u(3, 120),
        };
        reply(&mut peer, command, seq, body).await;
    }
    peer
}

async fn reply(peer: &mut TcpStream, command: &str, seq: u32, body: Vec<u8>) {
    peer.write_all(&response(command, seq, body, OWNER))
        .await
        .unwrap();
}

fn roster(admin_role: u64) -> Vec<u8> {
    let mut page = u(1, GROUP.into());
    for (user, uid, role) in [
        (ADMIN, "u_admin", admin_role),
        (GROUP_OWNER, "u_group_owner", 1),
        (MEMBER, "u_member", 0),
    ] {
        page.extend(b(
            2,
            [
                b(1, [u(4, user.into()), b(2, uid)].concat()),
                b(10, "真实昵称"),
                b(11, b(2, "名单名片")),
                u(107, role),
                u(100, 100),
                u(101, 101),
            ]
            .concat(),
        ));
    }
    b(4, page)
}

fn robots() -> Vec<u8> {
    b(
        4,
        b(
            5,
            [u(1, 1), b(2, [u(1, 10000), u(2, 10001)].concat())].concat(),
        ),
    )
}

fn push(sequence: u64, user: u32, uid: &str) -> Vec<u8> {
    let raw = [
        b(
            1,
            [
                u(1, user.into()),
                b(2, uid),
                b(8, [u(1, GROUP.into()), b(4, "推送名片")].concat()),
            ]
            .concat(),
        ),
        b(
            2,
            [u(1, 82), u(4, sequence), u(5, sequence), u(6, 100)].concat(),
        ),
        b(3, b(1, b(2, b(1, b(1, "权限测试"))))),
    ]
    .concat();
    [b(1, raw), u(3, 1), b(4, "synthetic-cookie")].concat()
}

fn demotion(group: u32) -> Vec<u8> {
    let raw = [
        b(2, [u(1, 44), u(6, 100)].concat()),
        b(
            3,
            b(
                2,
                [u(1, group.into()), b(4, b(1, b(1, "u_admin")))].concat(),
            ),
        ),
    ]
    .concat();
    [b(1, raw), u(3, 1), b(4, "synthetic-cookie")].concat()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_sender_roles_survive_bursts_member_info_and_admin_demotion() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let events = Events::new();
    let mut output = events.onebot_events(OWNER);
    let (demote_tx, demote_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let mut peer = handshake(listener).await;
        // More than the former 32-waiter limit; the duplicate also needs an ACK.
        let mut frames = Vec::new();
        for sequence in 1..=40 {
            frames.push(response(
                sso::PUSH,
                sequence as u32 + 100,
                push(sequence, ADMIN, "u_admin"),
                OWNER,
            ));
        }
        frames.push(response(
            sso::PUSH,
            141,
            push(41, GROUP_OWNER, "u_group_owner"),
            OWNER,
        ));
        frames.push(response(
            sso::PUSH,
            142,
            push(42, MEMBER, "u_member"),
            OWNER,
        ));
        frames.push(response(sso::PUSH, 101, push(1, ADMIN, "u_admin"), OWNER));
        // The transport rejects more than 32 undrained pushes. Pace the
        // bursts by ACKs while withholding the roster across all 43 pushes.
        let mut sent = 0;
        let mut acks = 0;
        let mut members = None;
        let mut ranges = false;
        for batch in frames.chunks(16) {
            peer.write_all(&batch.concat()).await.unwrap();
            sent += batch.len();
            while acks < sent || members.is_none() || !ranges {
                let (seq, command) = request(&mut peer).await;
                match command.as_str() {
                    sso::ACK => {
                        acks += 1;
                        assert!(acks <= sent);
                        reply(&mut peer, sso::ACK, seq, vec![]).await;
                    }
                    core::contacts::MEMBERS => assert!(
                        members.replace(seq).is_none(),
                        "same-group reads must coalesce"
                    ),
                    core::contacts::ROBOT_RANGES => {
                        assert!(!ranges);
                        ranges = true;
                        reply(&mut peer, &command, seq, robots()).await;
                    }
                    _ => panic!("unexpected request: {command}"),
                }
            }
        }
        assert_eq!(acks, 43);
        // Waiting for roles must not prevent any push ACK from being written.
        reply(
            &mut peer,
            core::contacts::MEMBERS,
            members.unwrap(),
            roster(2),
        )
        .await;
        let (seq, command) = request(&mut peer).await;
        assert_eq!(command, core::contacts::MEMBER_CARD);
        reply(
            &mut peer,
            &command,
            seq,
            b(3, [u(1, ADMIN.into()), u(27, 1)].concat()),
        )
        .await;
        reply(&mut peer, sso::PUSH, 143, push(43, ADMIN, "u_admin")).await;
        let (seq, command) = request(&mut peer).await;
        assert_eq!(
            command,
            sso::ACK,
            "member-info query must leave the roster cached"
        );
        reply(&mut peer, &command, seq, vec![]).await;
        demote_rx.await.unwrap();
        reply(&mut peer, sso::PUSH, 200, demotion(GROUP)).await;
        reply(&mut peer, sso::PUSH, 144, push(44, ADMIN, "u_admin")).await;
        let mut acks = 0;
        let mut refreshed = false;
        while acks < 2 || !refreshed {
            let (seq, command) = request(&mut peer).await;
            match command.as_str() {
                sso::ACK => {
                    acks += 1;
                    reply(&mut peer, &command, seq, vec![]).await;
                }
                core::contacts::MEMBERS => {
                    assert!(!refreshed, "one fresh read after demotion");
                    refreshed = true;
                    reply(&mut peer, &command, seq, roster(0)).await;
                }
                _ => panic!("unexpected request after demotion: {command}"),
            }
        }
        done_rx.await.unwrap();
    });
    let (_temp, account, stop, running) = start_account(address, events).await;
    let _cancel_on_drop = stop.clone().drop_guard();
    for sequence in 1..=42 {
        let event = timeout(Duration::from_secs(8), output.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event["message_seq"], sequence);
        assert_eq!(
            event["sender"]["role"],
            match sequence {
                41 => "owner",
                42 => "member",
                _ => "admin",
            }
        );
        assert_eq!(event["sender"]["card"], "推送名片");
        assert_eq!(event["sender"]["nickname"], "真实昵称");
        let stored =
            crate::messages::get(&account.root, event["message_id"].as_i64().unwrap()).unwrap();
        assert_eq!(stored["sender"], event["sender"]);
    }
    let epoch = account
        .cache_epoch
        .load(std::sync::atomic::Ordering::SeqCst);
    let response = account
        .request(
            core::contacts::MEMBER_CARD.into(),
            core::contacts::member_card_request(GROUP, ADMIN).unwrap(),
        )
        .await
        .unwrap();
    core::contacts::member_card_response(&response.body, ADMIN).unwrap();
    assert_eq!(
        account
            .cache_epoch
            .load(std::sync::atomic::Ordering::SeqCst),
        epoch
    );
    let event = timeout(Duration::from_secs(5), output.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event["message_seq"], 43);
    assert_eq!(event["sender"]["role"], "admin");
    demote_tx.send(()).unwrap();
    let notice = timeout(Duration::from_secs(5), output.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notice["notice_type"], "group_admin");
    assert_eq!(notice["sub_type"], "unset");
    let event = timeout(Duration::from_secs(5), output.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event["message_seq"], 44);
    assert_eq!(
        event["sender"]["role"], "member",
        "a revoked admin must not retain admin permissions"
    );
    let stored =
        crate::messages::get(&account.root, event["message_id"].as_i64().unwrap()).unwrap();
    assert_eq!(stored["sender"]["role"], "member");
    assert!(
        output.try_recv().is_err(),
        "duplicate push must not republish"
    );
    done_tx.send(()).unwrap();
    stop.cancel();
    running.await.unwrap().unwrap();
    peer.await.unwrap();
}

async fn first_member_request(peer: &mut TcpStream) -> u32 {
    let mut members = None;
    let mut ranges = false;
    while members.is_none() || !ranges {
        let (seq, command) = request(peer).await;
        match command.as_str() {
            core::contacts::MEMBERS => assert!(members.replace(seq).is_none()),
            core::contacts::ROBOT_RANGES => {
                assert!(!ranges);
                ranges = true;
                reply(peer, &command, seq, robots()).await;
            }
            _ => panic!("非预期请求：{command}"),
        }
    }
    members.unwrap()
}

#[tokio::test]
async fn missing_senders_share_one_recheck_and_recover_roles_before_publication() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let events = Events::new();
    let mut output = events.onebot_events(OWNER);
    let (mut peer, (_temp, account, stop, running)) =
        tokio::join!(handshake(listener), start_account(address, events));
    let _cancel_on_drop = stop.clone().drop_guard();
    timeout(Duration::from_secs(6), async {
        let kind = crate::roster::Kind::Members(GROUP);
        let cmd = core::contacts::MEMBERS;
        let (initial, ()) = tokio::join!(account.roster(kind, false, None), async {
            let seq = first_member_request(&mut peer).await;
            reply(&mut peer, cmd, seq, b(4, u(1, GROUP.into()))).await;
        });
        initial.unwrap();
        reply(&mut peer, sso::PUSH, 101, push(1, ADMIN, "u_admin")).await;
        reply(
            &mut peer,
            sso::PUSH,
            102,
            push(2, GROUP_OWNER, "u_group_owner"),
        )
        .await;
        let mut acks = 0;
        let mut recheck = None;
        while acks < 2 || recheck.is_none() {
            let (seq, command) = request(&mut peer).await;
            match command.as_str() {
                sso::ACK => {
                    acks += 1;
                    reply(&mut peer, &command, seq, vec![]).await;
                }
                core::contacts::MEMBERS => assert!(recheck.replace(seq).is_none()),
                _ => panic!("非预期请求：{command}"),
            }
        }
        // 不接受有重复行的名单；在同一次合并读取内重新分页。
        let row = b(2, b(1, u(4, ADMIN.into())));
        reply(&mut peer, cmd, recheck.unwrap(), b(4, row.repeat(2))).await;
        let (seq, command) = request(&mut peer).await;
        assert_eq!(command, cmd);
        assert!(output.try_recv().is_err());
        reply(&mut peer, cmd, seq, roster(2)).await;
        for (user, role) in [(ADMIN, "admin"), (GROUP_OWNER, "owner")] {
            let event = output.recv().await.unwrap();
            assert_eq!(event["user_id"], user);
            assert_eq!(event["sender"]["role"], role);
            assert_eq!(event["sender"]["is_admin"], true);
            assert_eq!(event["sender"]["is_owner"], role == "owner");
        }
        // 即使刚补查过，显式要求刷新也必须向服务端发起请求。
        let (fresh, ()) = tokio::join!(account.roster(kind, true, Some(ADMIN)), async {
            let (seq, command) = request(&mut peer).await;
            assert_eq!(command, cmd);
            reply(&mut peer, cmd, seq, roster(0)).await;
        });
        let fresh = fresh.unwrap();
        let Snapshot::Members { members, .. } = fresh.as_ref() else {
            panic!("名单类型错误")
        };
        assert_eq!(members[0].role, "member");
    })
    .await
    .unwrap();
    stop.cancel();
    running.await.unwrap().unwrap();
}

async fn revoke(peer: &mut TcpStream, seq: u32, group: u32) {
    reply(peer, sso::PUSH, seq, demotion(group)).await;
    let (seq, command) = request(peer).await;
    assert_eq!(command, sso::ACK);
    reply(peer, &command, seq, vec![]).await;
}

#[tokio::test]
async fn group_notice_only_invalidates_its_own_cached_and_pending_members() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (mut peer, (_temp, account, stop, running)) =
        tokio::join!(handshake(listener), start_account(address, Events::new()));
    let _cancel_on_drop = stop.clone().drop_guard();
    timeout(Duration::from_secs(6), async {
        let kind = crate::roster::Kind::Members(GROUP);
        let cmd = core::contacts::MEMBERS;
        let (initial, ()) = tokio::join!(account.member_roster(GROUP, ADMIN), async {
            let seq = first_member_request(&mut peer).await;
            revoke(&mut peer, 101, GROUP + 1).await;
            reply(&mut peer, cmd, seq, roster(2)).await;
        });
        revoke(&mut peer, 102, GROUP + 2).await;
        let cached = account.cached_roster(kind, Some(ADMIN)).await.unwrap();
        assert!(Arc::ptr_eq(&initial.unwrap(), &cached));

        // 同群撤权发生在查询中途：缓存应立即失效，过时的管理员响应不能交付。
        let (fresh, ()) = tokio::join!(account.roster(kind, true, None), async {
            let (seq, command) = request(&mut peer).await;
            assert_eq!(command, cmd);
            revoke(&mut peer, 103, GROUP).await;
            assert!(account.cached_roster(kind, Some(ADMIN)).await.is_none());
            reply(&mut peer, cmd, seq, roster(2)).await;
            let (seq, command) = request(&mut peer).await;
            assert_eq!(command, cmd);
            reply(&mut peer, cmd, seq, roster(0)).await;
        });
        let fresh = fresh.unwrap();
        let Snapshot::Members { members, .. } = fresh.as_ref() else {
            panic!("名单类型错误")
        };
        assert_eq!(members[0].user_id, ADMIN);
        assert_eq!(members[0].role, "member");
    })
    .await
    .unwrap();
    stop.cancel();
    running.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_sender_retries_a_roster_invalidated_during_the_read() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (reading_tx, reading_rx) = tokio::sync::oneshot::channel();
    let (changed_tx, changed_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let mut peer = handshake(listener).await;
        let members = first_member_request(&mut peer).await;
        reading_tx.send(()).unwrap();
        changed_rx.await.unwrap();
        reply(&mut peer, core::contacts::MEMBERS, members, roster(2)).await;
        let (seq, command) = request(&mut peer).await;
        assert_eq!(
            command,
            core::contacts::MEMBERS,
            "stale result must be discarded and retried"
        );
        reply(&mut peer, &command, seq, roster(0)).await;
        // 已缓存的名单中没有新发言人，只允许进行一次额外的同群补查。
        let (seq, command) = request(&mut peer).await;
        assert_eq!(command, core::contacts::MEMBERS);
        reply(&mut peer, &command, seq, roster(0)).await;
        tokio::select! { biased;
            _ = done_rx => {},
            (_, command) = request(&mut peer) => panic!("unexpected repeated roster query: {command}"),
        }
    });
    let (_temp, account, stop, running) = start_account(address, Events::new()).await;
    let _cancel_on_drop = stop.clone().drop_guard();
    let lookup = account.member_roster(GROUP, ADMIN);
    tokio::pin!(lookup);
    tokio::select! {
        _ = reading_rx => {},
        result = &mut lookup => panic!("lookup returned before response: {}", result.is_ok()),
        _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("lookup did not start"),
    }
    account
        .cache_epoch
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    changed_tx.send(()).unwrap();
    let snapshot = timeout(Duration::from_secs(5), &mut lookup)
        .await
        .unwrap()
        .unwrap();
    let Snapshot::Members { members, .. } = snapshot.as_ref() else {
        panic!("wrong snapshot")
    };
    assert_eq!(
        members.iter().find(|m| m.user_id == ADMIN).unwrap().role,
        "member"
    );
    let cached = account
        .cached_roster(crate::roster::Kind::Members(GROUP), Some(ADMIN))
        .await
        .unwrap();
    assert!(
        Arc::ptr_eq(&snapshot, &cached),
        "fresh snapshot must survive the epoch transition"
    );
    for _ in 0..3 {
        let result = timeout(
            Duration::from_secs(1),
            account.member_roster(GROUP, MEMBER + 1),
        )
        .await
        .expect("补查仍然缺人时，不应反复拉取同一份名单");
        assert_eq!(result.err().unwrap().code, "MEMBER_NOT_IN_ROSTER");
    }
    done_tx.send(()).unwrap();
    stop.cancel();
    running.await.unwrap().unwrap();
    peer.await.unwrap();
}

#[tokio::test]
async fn status_reader_cannot_block_its_polling_loop_when_budget_is_exhausted() {
    let root = tempfile::tempdir().unwrap();
    let account = Account::new(root.path().join(".private/account"), Events::new(), false);
    let reader = account.status();
    tokio::pin!(reader);

    // Incoming sender lookups and the connection loop run in the same task.
    // Poll a reader after a burst has consumed that task's cooperative budget,
    // then let another select branch update the state before polling it again.
    while tokio::task::coop::has_budget_remaining() {
        tokio::task::consume_budget().await;
    }
    let first = futures_util::poll!(&mut reader);
    timeout(
        Duration::from_millis(250),
        account.state("online-verified", "D2_AUTHENTICATED"),
    )
    .await
    .expect("a suspended status reader must not stop its polling loop");
    if first.is_pending() {
        reader.await;
    }
    assert_eq!(account.status().await.code, "D2_AUTHENTICATED");
}

fn join_push(uid: &str, code: u64) -> Vec<u8> {
    let content = [u(1, GROUP.into()), b(3, uid), u(4, code), b(5, "u_inviter")].concat();
    let raw = [b(2, [u(1, 33), u(6, 100)].concat()), b(3, b(2, content))].concat();
    [b(1, raw), u(3, 1), b(4, "synthetic-cookie")].concat()
}

pub(super) fn group_poke(sequence: u64, body_group: u32) -> Vec<u8> {
    let tip = [
        u(1, 12),
        u(2, 1061),
        b(7, [b(1, "uin_str1"), b(2, ADMIN.to_string())].concat()),
        b(7, [b(1, "uin_str2"), b(2, MEMBER.to_string())].concat()),
        b(7, [b(1, "alt_str1"), b(2, "拍了拍")].concat()),
    ]
    .concat();
    let notify = [u(1, 20), u(4, body_group.into()), u(13, 19), b(26, tip)].concat();
    let content = [
        GROUP.to_be_bytes().as_slice(),
        &[1],
        &(notify.len() as u16).to_be_bytes(),
        &notify,
    ]
    .concat();
    [
        b(2, [u(1, 732), u(2, 20), u(5, sequence), u(6, 100)].concat()),
        b(3, b(2, content)),
    ]
    .concat()
}

#[tokio::test]
async fn linux_group_poke_push_uses_framed_group_and_numeric_template_ids() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let events = Events::new();
    let mut output = events.onebot_events(OWNER);
    let (mut peer, (_temp, _account, stop, running)) =
        tokio::join!(handshake(listener), start_account(address, events));
    let _cancel_on_drop = stop.clone().drop_guard();

    timeout(Duration::from_secs(5), async {
        // A repeat and a mismatched group are both acknowledged. Neither is
        // published. A second poke without a tips ID has a new sequence.
        for (sso_seq, poke_seq, group, expected) in [
            (101, 41, 0, true),
            (102, 41, 0, false),
            (103, 42, GROUP + 1, false),
            (104, 42, GROUP, true),
        ] {
            let raw = group_poke(poke_seq, group);
            let push = [b(1, raw), u(3, 1), b(4, "synthetic-cookie")].concat();
            reply(&mut peer, sso::PUSH, sso_seq, push).await;
            let (seq, command) = request(&mut peer).await;
            assert_eq!(command, sso::ACK, "numeric IDs need no roster request");
            reply(&mut peer, &command, seq, vec![]).await;
            if expected {
                let event = output.try_recv().expect("publish a new poke before ACK");
                assert_eq!(event["post_type"], "notice");
                assert_eq!(event["notice_type"], "notify");
                assert_eq!(event["sub_type"], "poke");
                assert_eq!(event["group_id"], GROUP);
                assert_eq!(event["user_id"], ADMIN);
                assert_eq!(event["target_id"], MEMBER);
                assert_eq!(event["raw_info"][0]["txt"], "拍了拍");
                assert!(event.get("poke_id").is_none());
            }
            assert!(output.try_recv().is_err());
        }
    })
    .await
    .unwrap();
    stop.cancel();
    running.await.unwrap().unwrap();
}

fn profile_reply(uid: &str, uin: u32) -> Vec<u8> {
    b(4, b(1, [b(1, uid), b(2, []), u(3, uin.into())].concat()))
}

#[tokio::test]
async fn group_join_retries_missing_uin_without_blocking_acks_and_reuses_identity() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let events = Events::new();
    let mut output = events.onebot_events(OWNER);
    let (mut peer, (_temp, account, stop, running)) =
        tokio::join!(handshake(listener), start_account(address, events));
    let _cancel_on_drop = stop.clone().drop_guard();
    timeout(Duration::from_secs(6), async {
        // 重复推送必须分别 ACK，但只能启动一次补查。
        for seq in [101, 102] {
            reply(&mut peer, sso::PUSH, seq, join_push("u_new", 130)).await;
        }
        let mut profile = None;
        let mut acks = 0;
        while acks < 2 || profile.is_none() {
            let (seq, cmd) = request(&mut peer).await;
            match cmd.as_str() {
                sso::ACK => {
                    acks += 1;
                    reply(&mut peer, &cmd, seq, vec![]).await;
                }
                core::contacts::PROFILE => assert!(profile.replace(seq).is_none()),
                _ => panic!("非预期请求：{cmd}"),
            }
        }
        let cmd = core::contacts::PROFILE;
        reply(&mut peer, cmd, profile.unwrap(), profile_reply("u_new", 0)).await;
        let (seq, retry) = request(&mut peer).await;
        assert_eq!(retry, cmd);
        assert!(output.try_recv().is_err());
        reply(&mut peer, cmd, seq, profile_reply("u_new", MEMBER)).await;
        let event = output.recv().await.unwrap();
        assert_eq!(event["post_type"], "notice");
        assert_eq!(event["notice_type"], "group_increase");
        assert_eq!(event["sub_type"], "approve");
        assert_eq!(event["group_id"], GROUP);
        assert_eq!(event["user_id"], MEMBER);
        assert_eq!(event["operator_id"], 0);
        assert_eq!(event["operator_id_available"], false);
        assert_eq!(event["time"], 100);
        let cached = crate::messages::uin_for(&account.root, "u_new").unwrap();
        assert_eq!(cached, Some(MEMBER));

        // 已落库的通知不能重发；新邀请复用映射，不再查资料。
        for (seq, code) in [(103, 130), (104, 131)] {
            reply(&mut peer, sso::PUSH, seq, join_push("u_new", code)).await;
            let (seq, cmd) = request(&mut peer).await;
            assert_eq!(cmd, sso::ACK);
            reply(&mut peer, &cmd, seq, vec![]).await;
        }
        let event = output.recv().await.unwrap();
        assert_eq!(event["sub_type"], "invite");
        assert_eq!(event["user_id"], MEMBER);
        assert!(output.try_recv().is_err());
    })
    .await
    .unwrap();
    stop.cancel();
    running.await.unwrap().unwrap();
}
