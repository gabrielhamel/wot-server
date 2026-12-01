use byteorder::{LE, ReadBytesExt};
use glam::{Affine3A, Vec3};
use std::io::{self, BufReader, Read};

use crate::{
    ResourceBundle,
    pxml::{Element, Value},
};

pub struct ArmorFace {
    pub material: u32,
    pub vertices: [Vec3; 3],
}

impl ResourceBundle {
    pub fn vehicle_collision_bounds(&self, model: &str) -> io::Result<Option<[Vec3; 2]>> {
        let path = format!("{model}.bounds");
        if !self.has_file(&path) {
            return Ok(None);
        }
        let mut bytes = [0; 28];
        self.read(&path)?.read_exact(&mut bytes)?;
        if &bytes[..4] != b"WVB1" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid vehicle collision bounds in {path}"),
            ));
        }
        let mut floats = bytes[4..]
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(f32::from_le_bytes);
        let mut point =
            || Vec3::from_array(std::array::from_fn(|_| floats.next().unwrap_or(f32::NAN)));
        let [min, max] = [point(), point()];
        if !(min.is_finite()
            && max.is_finite()
            && min.cmplt(max).all()
            && (max - min).max_element() <= 32.0
            && min.abs().max(max.abs()).max_element() <= 32.0)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid vehicle collision extent in {path}"),
            ));
        }
        Ok(Some([min, max]))
    }

    pub fn vehicle_armor_faces(&self, model: &str) -> io::Result<Option<Vec<ArmorFace>>> {
        let path = format!("{model}.armor");
        if !self.has_file(&path) {
            return Ok(None);
        }
        let mut file = BufReader::new(self.read(&path)?);
        let mut header = [0; 4];
        file.read_exact(&mut header)?;
        let count = file.read_u32::<LE>()?;
        if &header != b"WVA1" || count > 50_000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid armor mesh {path}"),
            ));
        }
        let mut triangles = Vec::new();
        for _ in 0..count {
            let material = file.read_u32::<LE>()?;
            let mut vertices = [Vec3::ZERO; 3];
            for vertex in &mut vertices {
                *vertex = Vec3::new(
                    file.read_f32::<LE>()?,
                    file.read_f32::<LE>()?,
                    file.read_f32::<LE>()?,
                );
                if !vertex.is_finite() || vertex.abs().max_element() > 32.0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Invalid armor vertex in {path}"),
                    ));
                }
            }
            triangles.push(ArmorFace { material, vertices });
        }
        Ok(Some(triangles))
    }

    pub fn vehicle_exhaust_position(&self, model: &str, nodes: &str) -> Option<f32> {
        let model = model.trim().strip_suffix(".model")?;
        let visual = self.read_xml(&format!("{model}.visual_processed")).ok()?;
        let mut positions = Vec::new();
        exhaust_positions(&visual, Affine3A::IDENTITY, nodes, &mut positions, 0);
        (!positions.is_empty()).then(|| positions.iter().sum::<f32>() / positions.len() as f32)
    }

    pub fn has_vehicle_visual(&self, model: &str) -> bool {
        self.has_file(&format!("{model}.visual_processed"))
    }
}

fn exhaust_positions(
    root: &Element,
    parent: Affine3A,
    exhaust: &str,
    positions: &mut Vec<f32>,
    depth: u8,
) {
    if depth >= 16 {
        return;
    }
    for (name, value) in root.iter_children_all() {
        if name != "node" {
            continue;
        }
        let Some(node) = value.as_element() else {
            continue;
        };
        let Some(transform) = node
            .get_child_value("transform")
            .and_then(Value::as_vector)
            .and_then(|value| value.as_affine3())
        else {
            continue;
        };
        let absolute = parent * transform;
        if let Some(identifier) = node.get_child_string("identifier")
            && exhaust
                .split_whitespace()
                .any(|name| name == identifier.trim())
            && absolute.translation.z.is_finite()
        {
            positions.push(absolute.translation.z);
        }
        exhaust_positions(node, absolute, exhaust, positions, depth + 1);
    }
}
