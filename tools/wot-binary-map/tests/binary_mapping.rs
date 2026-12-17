mod mapper;
mod support;

use mapper::{MappingWorkspace, analyst, assert_success};
use std::process::Output;

fn map_image(bytes: &[u8]) -> impl FnOnce(&mut MappingWorkspace) -> Output + '_ {
    move |workspace| {
        let executable = workspace.path("WorldOfTanks.exe");
        std::fs::write(&executable, bytes).unwrap();
        workspace.map(&executable, "output")
    }
}

fn mapping_report(workspace: &MappingWorkspace) -> serde_json::Value {
    workspace.report("output")
}

#[test]
fn maps_rebased_pe_initializer_order_ranges_rtti_and_callback_branches() {
    let mut analyst = analyst();
    let fixture = support::image();
    assert_success(analyst.attempts_to(map_image(&fixture.bytes)));

    let report = analyst.asks(mapping_report);
    assert_eq!(report["image_base"], 0x180000000u64);
    let messages = report["interfaces"][0]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["name"], "createBasePlayer");
    assert_eq!(messages[1]["framing"]["bytes"], 7);
    assert_eq!(messages[2]["first_id"], 2);
    assert_eq!(messages[2]["last_id"], 254);
    assert_eq!(messages[2]["callback_length"]["bytes"], 15);
    assert_eq!(report["native_types"][0]["name"], "class BW::Vehicle");
    assert_eq!(
        report["native_types"][0]["bases"][1]["name"],
        "class BW::Entity"
    );
    assert_eq!(
        report["native_types"][0]["bases"][1]["member_displacement"],
        16
    );
    assert_eq!(
        report["native_types"][0]["bases"][1]["vbtable_displacement"],
        -1
    );
    assert_eq!(report["native_types"][0]["vtables"][0]["object_offset"], 0);

    assert_success(analyst.attempts_to(|workspace| workspace.compile("output")));
    let second = analyst.attempts_to(map_image(&fixture.bytes));
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("already exists"));
}

#[test]
fn rejects_truncated_wrong_architecture_and_unknown_registration_without_output() {
    let fixture = support::image();
    let mut wrong = fixture.bytes.clone();
    wrong[0x84] = 0x4c;
    wrong[0x85] = 1;
    let mut unknown = fixture.bytes.clone();
    unknown[fixture.registration_argument] = 0x90;
    for bytes in [&b"MZ"[..], &wrong, &unknown] {
        let mut analyst = analyst();
        let result = analyst.attempts_to(map_image(bytes));
        assert!(!result.status.success());
        assert!(!analyst.asks(|workspace| workspace.path("output").exists()));
    }
}

#[test]
fn unsupported_callback_is_left_unknown() {
    let mut fixture = support::image();
    fixture.bytes[0x2548] = 1;
    let mut analyst = analyst();
    assert_success(analyst.attempts_to(map_image(&fixture.bytes)));
    let report = analyst.asks(mapping_report);
    assert!(report["interfaces"][0]["messages"][2]["callback_length"].is_null());
}
