#![forbid(unsafe_code)]
use bot_skill4ltu::{
    domain::{Decision, History, Pose, Window},
    infrastructure::model::Model,
};

#[test]
#[ignore = "Requires SKILL4LTU_MODEL and its training parity vectors"]
fn rust_matches_pytorch_on_held_out_battles() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(std::env::var("SKILL4LTU_MODEL")?);
    let model = Model::load(&path)?;
    let cases: Vec<(Window, [f32; 8])> =
        serde_json::from_slice(&std::fs::read(path.with_extension("json"))?)?;
    assert!(!cases.is_empty());
    for (window, expected) in &cases {
        let actual = model.predict(window)?;
        for (a, b) in actual.iter().zip(expected) {
            assert!((a - b).abs() < 0.0001, "{a} != {b}");
        }
    }
    println!("{} matching windows", cases.len());
    Ok(())
}

#[test]
fn committed_model_drives_forward_from_rest() -> anyhow::Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("model/skill4ltu.onnx");
    let model = Model::load(&path)?;
    let mut history = History::default();
    let pose = Pose {
        x: 0.,
        z: 0.,
        yaw: 0.,
        pitch: 0.,
        roll: 0.,
    };
    let opening = history.observe(0, pose).unwrap();
    let decision = Decision::from_output(model.predict(opening)?).unwrap();
    assert_eq!(decision.throttle, 1);
    Ok(())
}
