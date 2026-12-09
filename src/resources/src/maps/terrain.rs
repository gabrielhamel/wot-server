use crate::{ResourceBundle, pxml};
use anyhow::{Context, Result};
use byteorder::{LittleEndian, ReadBytesExt};
use flate2::read::ZlibDecoder;
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::collections::HashMap;
use std::io::{BufReader, Read};

const CHUNK_LIMIT: usize = 1024;
const SAMPLE_MARGIN: usize = 2;
const MAX_TILE_WIDTH: usize = 261;
const DEFAULT_CHUNK_METRES: f32 = 100.0;
pub struct Terrain {
    metres: f32,
    tiles: HashMap<(i16, i16), Tile>,
    surfaces: HashMap<(i16, i16), SurfaceTile>,
    water: Vec<[Vec3; 2]>,
}

pub struct Tile {
    width: usize,
    depth: usize,
    millimetres: Vec<i32>,
}

impl Terrain {
    #[cfg(feature = "map-test-support")]
    pub fn flat() -> Self {
        Self {
            tiles: (-1..=0)
                .flat_map(|x| {
                    (-1..=0).map(move |z| {
                        (
                            (x, z),
                            Tile {
                                width: 8,
                                depth: 8,
                                millimetres: vec![0; 64],
                            },
                        )
                    })
                })
                .collect(),
            ..Self::empty()
        }
    }

    #[cfg(feature = "map-test-support")]
    pub fn flat_with_material(surface_kind: u8) -> Self {
        assert!(surface_kind <= 2);
        let mut terrain = Self::flat();
        for &coordinates in terrain.tiles.keys() {
            terrain.surfaces.insert(
                coordinates,
                SurfaceTile {
                    width: 1,
                    depth: 1,
                    cells: vec![(surface_kind + 1) << 4],
                },
            );
        }
        terrain
    }

    #[cfg(feature = "map-test-support")]
    pub fn empty() -> Self {
        Self {
            metres: DEFAULT_CHUNK_METRES,
            tiles: HashMap::new(),
            surfaces: HashMap::new(),
            water: Vec::new(),
        }
    }

    pub fn load(resources: &ResourceBundle, geometry: &str) -> Result<Self> {
        let mut terrain = Self::load_elevation(resources, geometry)?;
        for &(x, z) in terrain.tiles.keys() {
            let key = format!("{geometry}/terrain/{:04x}{:04x}.mat", x as u16, z as u16);
            if resources.has_file(&key) {
                let tile = SurfaceTile::decode(BufReader::new(resources.read(&key)?))
                    .with_context(|| format!("Decode {key}"))?;
                terrain.surfaces.insert((x, z), tile);
            }
        }
        tracing::Span::current().record("output.terrain.surface_tiles", terrain.surfaces.len());
        terrain.water = Self::load_water(resources, geometry)?;
        Ok(terrain)
    }

    pub(super) fn load_elevation(resources: &ResourceBundle, geometry: &str) -> Result<Self> {
        let settings = format!("{geometry}/space.settings");
        let metres = if resources.has_file(&settings) {
            pxml::from_reader(BufReader::new(resources.read(&settings)?))?
                .get_child_float("chunkSize")
                .unwrap_or(DEFAULT_CHUNK_METRES)
        } else {
            DEFAULT_CHUNK_METRES
        };
        anyhow::ensure!(
            metres.is_finite() && (1.0..=1000.0).contains(&metres),
            "Invalid terrain tile size"
        );
        let mut tiles = HashMap::new();
        for file in resources
            .read_dir(&format!("{geometry}/terrain"))
            .context("Arena terrain is missing. Re-extract the client resource bundle")?
        {
            let file = file?;
            let name = file.file_name();
            let Some((x, z)) = name.to_str().and_then(tile_coordinates) else {
                continue;
            };
            anyhow::ensure!(
                tiles.len() < CHUNK_LIMIT,
                "Arena terrain has too many tiles"
            );
            let key = format!("{geometry}/terrain/{}", name.to_string_lossy());
            let tile = Tile::decode(BufReader::new(resources.read(&key)?))
                .with_context(|| format!("Decode {key}"))?;
            tiles.insert((x, z), tile);
        }
        anyhow::ensure!(!tiles.is_empty(), "Arena terrain has no elevation tiles");
        tracing::Span::current().record("output.terrain.tiles", tiles.len());
        Ok(Self {
            metres,
            tiles,
            surfaces: HashMap::new(),
            water: Vec::new(),
        })
    }

    fn load_water(resources: &ResourceBundle, geometry: &str) -> Result<Vec<[Vec3; 2]>> {
        let path = format!("{geometry}/water.bin");
        if !resources.has_file(&path) {
            return Ok(Vec::new());
        }
        let mut bytes = Vec::new();
        resources
            .read(&path)?
            .take(4 + 256 * 24 + 1)
            .read_to_end(&mut bytes)?;
        let rows = bytes
            .strip_prefix(b"WWB1")
            .context("Invalid water resources header")?;
        anyhow::ensure!(
            rows.len() <= 256 * 24 && rows.len().is_multiple_of(24),
            "Invalid water surface count"
        );
        rows.as_chunks::<24>()
            .0
            .iter()
            .map(|row| {
                let mut row = row.as_slice();
                let mut values = [0.0; 6];
                row.read_f32_into::<LittleEndian>(&mut values)?;
                let [x0, y0, z0, x1, y1, z1] = values;
                let min = Vec3::new(x0, y0, z0);
                let max = Vec3::new(x1, y1, z1);
                anyhow::ensure!(
                    min.is_finite() && max.is_finite() && x0 < x1 && z0 < z1 && y0 == y1,
                    "Invalid water surface bounds"
                );
                Ok([min, max])
            })
            .collect()
    }

    pub fn submerged(&self, point: Vec3) -> bool {
        self.water.iter().any(|[min, max]| {
            point.y < min.y
                && point.x >= min.x
                && point.x <= max.x
                && point.z >= min.z
                && point.z <= max.z
        })
    }

    #[cfg(feature = "map-test-support")]
    pub fn with_water(mut self, min: Vec3, max: Vec3) -> Self {
        self.water.push([min, max]);
        self
    }

    fn tile_at(&self, point: Vec2) -> Option<((i16, i16), Vec2)> {
        let point = point / self.metres;
        let grid = point.floor();
        let x = i16::try_from(grid.x as i32).ok()?;
        let z = i16::try_from(grid.y as i32).ok()?;
        Some(((x, z), point - grid))
    }

    pub fn height_at(&self, point: Vec2) -> Option<f32> {
        let (tile, local) = self.tile_at(point)?;
        self.tiles.get(&tile)?.sample(local)
    }

    pub fn chunk_metres(&self) -> f32 {
        self.metres
    }
    pub fn height_tiles(&self) -> impl Iterator<Item = (&(i16, i16), &Tile)> {
        self.tiles.iter()
    }

    pub fn surface_at(&self, point: Vec2) -> Option<usize> {
        let (tile, local) = self.tile_at(point)?;
        self.surfaces.get(&tile)?.sample(local)
    }
    pub fn blocks_sight(&self, origin: Vec3, direction: Vec3, range: f32) -> bool {
        if self.tiles.is_empty() {
            return false;
        }
        if range <= 1024.0 {
            return self.shot_intersection(origin, direction, range).is_some();
        }
        // Long sightlines can span empty space outside the map. Only sample their
        // horizontal footprint inside each intersected height tile.
        self.tiles.iter().any(|(&(x, z), tile)| {
            let corner = Vec2::new(f32::from(x), f32::from(z)) * self.metres;
            let bounds = super::collision::Bounds {
                min: Vec3::new(corner.x, f32::NEG_INFINITY, corner.y),
                max: Vec3::new(
                    corner.x + self.metres,
                    f32::INFINITY,
                    corner.y + self.metres,
                ),
            };
            let Some((near, far)) = bounds.ray_interval(origin, direction, range) else {
                return false;
            };
            let horizontal = direction.xz().length() * (far - near);
            let steps = horizontal
                .ceil()
                .clamp(1.0, (self.metres * std::f32::consts::SQRT_2).ceil())
                as u32;
            (0..=steps).any(|step| {
                let t = near + (far - near) * (step as f32 / steps as f32);
                let point = origin + direction * t;
                let local = (point.xz() - corner) / self.metres;
                tile.sample(local).is_some_and(|height| point.y <= height)
            })
        })
    }

    pub fn shot_intersection(&self, origin: Vec3, direction: Vec3, range: f32) -> Option<f32> {
        let below = |distance: f32| {
            let point = origin + direction * distance;
            self.height_at(point.xz())
                .is_some_and(|height| point.y <= height)
        };
        let steps = range.ceil() as u32;
        let mut previous = 0.0;
        for step in 1..=steps {
            let distance = (step as f32).min(range);
            if below(distance) {
                let mut lo = previous;
                let mut hi = distance;
                for _ in 0..8 {
                    let mid = (lo + hi) * 0.5;
                    if below(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                return Some(hi);
            }
            previous = distance;
        }
        None
    }
}

fn tile_coordinates(name: &str) -> Option<(i16, i16)> {
    let stem = name.strip_suffix(".hmp")?;
    let (x, z) = stem.split_at_checked(4)?;
    if z.len() != 4 {
        return None;
    }
    Some((
        u16::from_str_radix(x, 16).ok()? as i16,
        u16::from_str_radix(z, 16).ok()? as i16,
    ))
}

struct SurfaceTile {
    width: usize,
    depth: usize,
    cells: Vec<u8>,
}

impl SurfaceTile {
    fn decode(mut input: impl Read) -> Result<Self> {
        let number = |input: &mut dyn Read| input.read_u32::<LittleEndian>();
        anyhow::ensure!(
            number(&mut input)? == u32::from_le_bytes(*b"mat\0"),
            "Invalid terrain surface header"
        );
        anyhow::ensure!(
            number(&mut input)? == 1,
            "Unsupported terrain surface version"
        );
        let textures = u64::from(number(&mut input)?);
        let name_bytes = u64::from(number(&mut input)?);
        let width = number(&mut input)? as usize;
        let depth = number(&mut input)? as usize;
        input.read_exact(&mut [0; 8])?;
        anyhow::ensure!(
            textures <= 16 && name_bytes <= 1024,
            "Invalid terrain texture table"
        );
        let table_bytes = textures * name_bytes;
        anyhow::ensure!(
            std::io::copy(&mut (&mut input).take(table_bytes), &mut std::io::sink())?
                == table_bytes,
            "Truncated terrain texture table"
        );
        anyhow::ensure!(
            number(&mut input)? == 0x7a697000,
            "Invalid terrain surface compression header"
        );
        let _compressed_marker = number(&mut input)?;
        let size = number(&mut input)? as usize;
        anyhow::ensure!(
            (1..=MAX_TILE_WIDTH).contains(&width)
                && (1..=MAX_TILE_WIDTH).contains(&depth)
                && size == width * depth,
            "Invalid terrain surface dimensions"
        );
        let mut cells = Vec::with_capacity(size);
        ZlibDecoder::new(input.take(512 * 1024))
            .take(size as u64 + 1)
            .read_to_end(&mut cells)?;
        anyhow::ensure!(cells.len() == size, "Invalid terrain surface cell count");
        Ok(Self {
            width,
            depth,
            cells,
        })
    }

    fn sample(&self, point: Vec2) -> Option<usize> {
        let x = (point.x * self.width as f32) as usize;
        let z = (point.y * self.depth as f32) as usize;
        let cell = self
            .cells
            .get(z.min(self.depth - 1) * self.width + x.min(self.width - 1))?;
        match cell >> 4 {
            1 => Some(0),
            2 => Some(1),
            3 => Some(2),
            _ => None,
        }
    }
}

impl Tile {
    pub fn sample_dimensions(&self) -> (usize, usize) {
        (
            self.depth - 2 * SAMPLE_MARGIN,
            self.width - 2 * SAMPLE_MARGIN,
        )
    }

    pub fn sample_metres(&self, row: usize, column: usize) -> Option<f32> {
        let (depth, width) = self.sample_dimensions();
        if row >= depth || column >= width {
            return None;
        }
        self.millimetres
            .get((row + SAMPLE_MARGIN) * self.width + column + SAMPLE_MARGIN)
            .map(|&mm| mm as f32 * 0.001)
    }
    fn decode(mut input: impl Read) -> Result<Self> {
        let mut magic = [0; 4];
        input.read_exact(&mut magic)?;
        anyhow::ensure!(magic == *b"hmp\0", "Invalid terrain header");
        let width = input.read_u32::<LittleEndian>()? as usize;
        let depth = input.read_u32::<LittleEndian>()? as usize;
        let _compression = input.read_u32::<LittleEndian>()?;
        let version = input.read_u32::<LittleEndian>()?;
        anyhow::ensure!(
            version == 4,
            "Unsupported terrain height encoding {version}"
        );
        input.read_exact(&mut [0; 12])?;
        input.read_exact(&mut magic)?;
        anyhow::ensure!(magic == *b"gnpq", "Invalid quantized terrain PNG header");
        anyhow::ensure!(
            (6..=MAX_TILE_WIDTH).contains(&width) && (6..=MAX_TILE_WIDTH).contains(&depth),
            "Invalid terrain dimensions"
        );
        let mut decoder = png::Decoder::new(input.take(512 * 1024));
        decoder.set_limits(png::Limits { bytes: 1024 * 1024 });
        let mut reader = decoder.read_info()?;
        let info = reader.info();
        anyhow::ensure!(
            (
                info.width as usize,
                info.height as usize,
                info.color_type,
                info.bit_depth
            ) == (width, depth, png::ColorType::Rgba, png::BitDepth::Eight),
            "Unexpected terrain PNG dimensions or pixel layout"
        );
        let mut raw = vec![0; width * depth * 4];
        reader.next_frame(&mut raw)?;
        let (pixels, _) = raw.as_chunks::<4>();
        let millimetres = pixels.iter().copied().map(i32::from_le_bytes).collect();
        Ok(Self {
            width,
            depth,
            millimetres,
        })
    }

    fn sample(&self, point: Vec2) -> Option<f32> {
        let steps = Vec2::new(
            (self.width - 2 * SAMPLE_MARGIN - 1) as f32,
            (self.depth - 2 * SAMPLE_MARGIN - 1) as f32,
        );
        let p = point.clamp(Vec2::ZERO, Vec2::ONE) * steps + Vec2::splat(SAMPLE_MARGIN as f32);
        let x = p.x.floor() as usize;
        let z = p.y.floor() as usize;
        let u = p.x.fract();
        let v = p.y.fract();
        let at = |dx, dz| {
            self.millimetres
                .get((z + dz) * self.width + x + dx)
                .map(|&mm| mm as f32 * 0.001)
        };
        let a = at(0, 0)?;
        let b = at(1, 0)?;
        let c = at(0, 1)?;
        let d = at(1, 1)?;
        // BigWorld alternates triangle orientation across adjacent height samples.
        Some(if (x + z).is_multiple_of(2) {
            if u >= v {
                a * (1.0 - u) + b * (u - v) + d * v
            } else {
                a * (1.0 - v) + c * (v - u) + d * u
            }
        } else if u + v <= 1.0 {
            a * (1.0 - u - v) + b * u + c * v
        } else {
            d * (u + v - 1.0) + b * (1.0 - v) + c * (1.0 - u)
        })
    }
}

#[cfg(feature = "map-test-support")]
impl Terrain {
    pub fn with_height_tile(
        mut self,
        coordinates: (i16, i16),
        metres: f32,
        width: usize,
        depth: usize,
        millimetres: Vec<i32>,
    ) -> Self {
        assert!((6..=MAX_TILE_WIDTH).contains(&width) && (6..=MAX_TILE_WIDTH).contains(&depth));
        assert_eq!(millimetres.len(), width * depth);
        self.metres = metres;
        self.tiles.insert(
            coordinates,
            Tile {
                width,
                depth,
                millimetres,
            },
        );
        self
    }

    pub fn with_surface_tile(mut self, coordinates: (i16, i16), input: impl Read) -> Result<Self> {
        self.surfaces
            .insert(coordinates, SurfaceTile::decode(input)?);
        Ok(self)
    }
}
