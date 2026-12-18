use crate::domain::{STEPS, WIDTH, Window};
use anyhow::{Context, Result, ensure};
use std::path::Path;
use tract_onnx::prelude::*;

pub struct Model(TypedRunnableModel<TypedModel>);

impl Model {
    pub fn load(path: &Path) -> Result<Self> {
        let graph = tract_onnx::onnx().model_for_path(path)?.into_optimized()?;
        ensure!(
            graph.input_outlets()?.len() == 1 && graph.output_outlets()?.len() == 1,
            "expected one input and output"
        );
        ensure!(
            graph.input_fact(0)?.shape.as_concrete() == Some(&[1, STEPS, WIDTH]),
            "expected motion history [1,10,9]"
        );
        ensure!(
            graph.output_fact(0)?.shape.as_concrete() == Some(&[1, 8]),
            "expected driving output [1,8]"
        );
        let model = Self(graph.into_runnable()?);
        model.predict(&Window::default())?;
        Ok(model)
    }

    pub fn predict(&self, window: &Window) -> Result<[f32; 8]> {
        let input = Tensor::from_shape(&[1, STEPS, WIDTH], window.as_flattened())?;
        let results = self.0.run(tvec!(input.into()))?;
        let values = results
            .first()
            .context("missing prediction")?
            .as_slice::<f32>()?;
        ensure!(
            values.iter().all(|v| v.is_finite()),
            "non-finite prediction"
        );
        Ok(values.try_into()?)
    }
}

impl crate::Policy for Model {
    fn predict(&self, window: &Window) -> Result<[f32; 8]> {
        self.predict(window)
    }
}
