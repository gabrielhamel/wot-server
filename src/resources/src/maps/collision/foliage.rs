use super::*;
const CELL_METRES: f32 = 32.0;

pub struct Plant {
    pub native: Option<u32>,
    pub bounds: Bounds,
    pub model_to_world: Affine3A,
    pub world_to_model: Affine3A,
    pub bare: bool,
    pub low_crown: bool,
}

#[derive(Default)]
pub struct Foliage {
    pub plants: Vec<Plant>,
    pub cells: HashMap<(i32, i32), Vec<usize>>,
}

impl Foliage {
    pub(super) fn load(resources: &ResourceBundle, geometry: &str) -> Result<Self> {
        let path = format!("{geometry}/foliage.bin");
        let available = resources.has_file(&path);
        tracing::Span::current().record("output.obstacles.foliage.available", available);
        if !available {
            tracing::Span::current().record("output.obstacles.foliage", 0);
            tracing::warn!(%geometry, "Foliage data is missing from the resource bundle. Re-extract client resources to enable vegetation concealment");
            return Ok(Self::default());
        }
        let (header, input) = record_input(resources, &path)?;
        anyhow::ensure!(&header == b"WCF1", "Invalid foliage format in {path}");
        let records = read_records(&path, input, 80, 100_000)?;
        let mut foliage = Self::default();
        for record in records.as_chunks::<80>().0 {
            let mut record = record.as_slice();
            let native = record.read_u32::<LE>()?;
            let native = (native != u32::MAX).then_some(native);
            let flags = record.read_u32::<LE>()?;
            let mut affine = [0.0; 12];
            let mut bounds = [0.0; 6];
            record.read_f32_into::<LE>(&mut affine)?;
            record.read_f32_into::<LE>(&mut bounds)?;
            let transform = Affine3A::from_cols_array(&affine);
            let [x0, y0, z0, x1, y1, z1] = bounds;
            let min = Vec3::new(x0, y0, z0);
            let max = Vec3::new(x1, y1, z1);
            let determinant = transform.matrix3.determinant();
            anyhow::ensure!(
                flags & !3 == 0
                    && transform.is_finite()
                    && determinant.is_finite()
                    && determinant.abs() > f32::EPSILON
                    && min.is_finite()
                    && max.is_finite()
                    && min.cmplt(max).all(),
                "Invalid foliage record in {path}"
            );
            let world_to_model = transform.inverse();
            let bounds = Bounds { min, max };
            let world = bounds.transform(transform);
            let foot = Vec3::from(transform.translation);
            let radius = (world.max - foot)
                .abs()
                .max((world.min - foot).abs())
                .length();
            anyhow::ensure!(
                radius.is_finite() && radius <= 150.0 && foot.abs().max_element() <= 32_000.0,
                "Foliage placement exceeds bounds in {path}"
            );
            let reach = if native.is_some() {
                Bounds {
                    min: foot - Vec3::splat(radius),
                    max: foot + Vec3::splat(radius),
                }
            } else {
                world
            };
            let index = foliage.plants.len();
            foliage.plants.push(Plant {
                native,
                bounds,
                model_to_world: transform,
                world_to_model,
                bare: flags & 1 != 0,
                low_crown: flags & 2 != 0,
            });
            let (left, bottom) = foliage_cell(reach.min);
            let (right, top) = foliage_cell(reach.max);
            for x in left..=right {
                for z in bottom..=top {
                    foliage.cells.entry((x, z)).or_default().push(index);
                }
            }
        }
        tracing::Span::current().record("output.obstacles.foliage", foliage.plants.len());
        Ok(foliage)
    }
}

pub fn foliage_cell(position: Vec3) -> (i32, i32) {
    (
        (position.x / CELL_METRES).floor() as i32,
        (position.z / CELL_METRES).floor() as i32,
    )
}
