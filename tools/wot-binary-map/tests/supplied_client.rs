mod mapper;

use mapper::{analyst, assert_success};
use std::path::PathBuf;

#[test]
#[ignore = "requires the external supplied WorldOfTanks.exe; set WOT_GAME_DIR"]
fn supplied_client_regression_and_determinism() {
    let game = PathBuf::from(std::env::var_os("WOT_GAME_DIR").expect("set WOT_GAME_DIR"));
    let mut analyst = analyst();
    for destination in ["first", "second"] {
        assert_success(analyst.attempts_to(|workspace| workspace.map(&game, destination)));
    }
    for file in ["structures.rs", "mapping.json"] {
        assert_eq!(
            analyst.asks(|workspace| workspace.artifact("first", file)),
            analyst.asks(|workspace| workspace.artifact("second", file))
        );
    }

    let report = analyst.asks(|workspace| workspace.report("first"));
    assert_eq!(
        report["sha256"],
        "58325ded3e2db7134638971e33de1eab09737f8b66401554d9723a2bf246bb11"
    );
    assert_eq!(report["native_types"].as_array().unwrap().len(), 20904);
    let interfaces = report["interfaces"].as_array().unwrap();
    for (name, count, last) in [
        ("ClientInterface", 80, 254),
        ("BaseAppExtInterface", 18, 254),
        ("CellAppExtInterface", 8, 7),
        ("LoginInterface", 5, 4),
    ] {
        let messages = interfaces.iter().find(|i| i["name"] == name).unwrap()["messages"]
            .as_array()
            .unwrap();
        assert_eq!(messages.len(), count);
        assert_eq!(messages.last().unwrap()["last_id"], last);
    }
    let client = interfaces
        .iter()
        .find(|i| i["name"] == "ClientInterface")
        .unwrap()["messages"]
        .as_array()
        .unwrap();
    let expected = [
        15, 13, 12, 11, 12, 10, 9, 8, 9, 7, 6, 5, 12, 10, 9, 8, 9, 7, 6, 5, 6, 4, 3, 2,
    ];
    for (message, length) in client[0x29..=0x40].iter().zip(expected) {
        assert_eq!(message["callback_length"]["bytes"], length);
    }
    assert_eq!(client[0x4e]["last_id"], 0xa6);
    assert_eq!(client[0x4f]["first_id"], 0xa7);
    assert_success(analyst.attempts_to(|workspace| workspace.compile("first")));
}
