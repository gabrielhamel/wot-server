use super::*;
use std::f32::consts::TAU;
pub const TREE_PART: u32 = 3;
const TRUNK_RADIUS: f32 = 0.3;
const TRUNK_SIDES: usize = 6;
pub struct Tree {
    pub foot: Vec3,
    pub height: f32,
}

#[derive(Default)]
pub(super) struct Trees(pub(super) HashMap<u32, Tree>);

impl Trees {
    pub(super) fn load(
        resources: &ResourceBundle,
        geometry: &str,
        meshes: &mut Vec<Mesh>,
        instances: &mut Vec<Instance>,
    ) -> Result<Self> {
        let path = format!("{geometry}/trees.bin");
        let mut trees = HashMap::new();
        if !resources.has_file(&path) {
            return Ok(Self(trees));
        }
        let (header, input) = record_input(resources, &path)?;
        let legacy = &header == b"WCT1";
        tracing::Span::current().record("output.obstacles.trees.skipped_unverified", legacy);
        if legacy {
            tracing::Span::current().record("output.obstacles.trees", 0);
            tracing::warn!(
                geometry,
                "Tree contact disabled for an unverified tree catalog. Re-extract client resources to restore tree falls"
            );
            return Ok(Self(trees));
        }
        anyhow::ensure!(&header == b"WCT2", "Invalid tree format in {path}");
        let data = read_records(&path, input, 28, 100_000)?;
        let trunk = trunk();
        let mesh = meshes.len();
        for record in data.as_chunks::<28>().0 {
            let mut record = record.as_slice();
            let native = record.read_u32::<LE>()?;
            let health = record.read_u32::<LE>()?;
            let mut values = [0.0; 5];
            record.read_f32_into::<LE>(&mut values)?;
            let [x, y, z, scale, height] = values;
            anyhow::ensure!(
                native & 0xffff < 1024
                    && health > 0
                    && values.iter().all(|value| value.is_finite())
                    && (0.01..=100.0).contains(&scale)
                    && (0.01..=500.0).contains(&height),
                "Invalid tree record in {path}"
            );
            let foot = Vec3::new(x, y, z);
            let transform = Affine3A::from_scale_rotation_translation(
                Vec3::new(scale, 1.0, scale),
                glam::Quat::IDENTITY,
                foot,
            );
            anyhow::ensure!(
                trees.insert(native, Tree { foot, height }).is_none(),
                "Duplicate tree in {path}"
            );
            let mut bounds = trunk.bounds.transform(transform);
            bounds.max.y = bounds.max.y.max(foot.y + height);
            instances.push(Instance {
                id: u32::try_from(instances.len())?,
                native: Some(native),
                health_scale: health as f32,
                shells_pass: true,
                world_to_model: transform.inverse(),
                bounds,
                mesh,
            });
        }
        meshes.push(trunk);
        tracing::Span::current().record("output.obstacles.trees", trees.len());
        Ok(Self(trees))
    }
}

fn trunk() -> Mesh {
    // Standing trunks have vehicle contact surfaces. The native client owns the fall animation.
    let corner = |side: usize, y| {
        let (sin, cos) = (side as f32 * TAU / TRUNK_SIDES as f32).sin_cos();
        Vec3::new(TRUNK_RADIUS * sin, y, TRUNK_RADIUS * cos)
    };
    let triangles = (0..TRUNK_SIDES)
        .flat_map(|side| {
            let a = corner(side, -1.0);
            let b = corner(side + 1, -1.0);
            let c = corner(side + 1, 4.0);
            let d = corner(side, 4.0);
            [[a, b, c], [a, c, d]].map(|vertices| Triangle {
                vertices,
                material: 71,
                impact_material: 71,
                pass_flags: SHELLS_PASS,
                fragment: Some((TREE_PART, 1, 0)),
            })
        })
        .collect();
    Mesh {
        has_fragments: true,
        bounds: Bounds {
            min: Vec3::new(-TRUNK_RADIUS, -1.0, -TRUNK_RADIUS),
            max: Vec3::new(TRUNK_RADIUS, 4.0, TRUNK_RADIUS),
        },
        triangles,
    }
}
