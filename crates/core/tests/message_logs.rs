use tong_core::{codec as p, message};
fn raw(name: &str, text: &str) -> Vec<u8> {
    [
        p::bytes(
            1,
            [
                p::uint(1, 12345679),
                p::bytes(
                    8,
                    [
                        p::uint(1, 123456),
                        p::bytes(4, "测试成员"),
                        p::bytes(7, name),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        ),
        p::bytes(
            2,
            [
                p::uint(1, 82),
                p::uint(4, 1),
                p::uint(5, 1),
                p::uint(6, 100),
            ]
            .concat(),
        ),
        p::bytes(3, p::bytes(1, p::bytes(2, p::bytes(1, p::bytes(1, text))))),
    ]
    .concat()
}
#[test]
fn readable_group_log_uses_packet_names_and_escapes_controls() {
    let m = message::decode(&raw("测试群", "2")).unwrap();
    assert_eq!(
        m.log_line(),
        "[Group: 测试群(123456), Member: 测试成员(12345679)] 2"
    );
    assert!(m.complete_text);
    let m = message::decode(&raw("群\n伪造日志", "\u{1b}[31m\r\ntext")).unwrap();
    assert!(!m.log_line().contains('\n'));
    assert!(!m.log_line().contains('\u{1b}'));
    let mut m = message::decode(&raw("测试群", "部分文字")).unwrap();
    m.complete_text = false;
    m.group_name = None;
    m.sender_name = None;
    assert_eq!(
        m.log_line(),
        "[Group: 未知群(123456), Member: 未知成员(12345679)] 部分文字 [completeText=false]"
    );
}
