use super::*;
use anyhow::Result;
use glam::Affine3A;
use std::fs;
use std::io::Write;

#[test]
fn geometry_queries_respect_terrain_and_variant_specific_mesh_placements() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let map = directory.path().join("res/spaces/test");
    let models = directory.path().join("res/collision-models");
    fs::create_dir_all(map.join("terrain"))?;
    fs::create_dir_all(&models)?;
    ResourceBundle::write_manifest(directory.path(), Default::default())?;
    crate::pxml::to_writer(
        fs::File::create(map.join("space.settings"))?,
        &crate::pxml::Element::new(),
    )?;

    let mut tile = fs::File::create(map.join("terrain/00000000.hmp"))?;
    tile.write_all(b"hmp\0")?;
    for field in [8u32, 8, 0, 4, 0, 0, 0] {
        tile.write_all(&field.to_le_bytes())?;
    }
    tile.write_all(b"gnpq")?;
    let mut heights = png::Encoder::new(tile, 8, 8);
    heights.set_color(png::ColorType::Rgba);
    heights.set_depth(png::BitDepth::Eight);
    heights.write_header()?.write_image_data(&[0; 8 * 8 * 4])?;

    fs::copy(
        map.join("terrain/00000000.hmp"),
        map.join("terrain/ffff0000.hmp"),
    )?;

    let mut placement = b"WCP2".to_vec();
    for field in [7u32, 1, u32::MAX] {
        placement.extend(field.to_le_bytes());
    }
    for coordinate in Affine3A::IDENTITY.to_cols_array() {
        placement.extend(coordinate.to_le_bytes());
    }
    fs::write(map.join("collision.bin"), placement)?;

    let mut mesh = b"WCM5".to_vec();
    for field in [19u32, 0, 0, 0, 0] {
        mesh.extend(field.to_le_bytes());
    }
    for coordinate in [0.0f32, 0.0, 30.0, 60.0, 0.0, 30.0, 0.0, 10.0, 30.0] {
        mesh.extend(coordinate.to_le_bytes());
    }
    let mesh_path = models.join("00000007.mesh");
    fs::write(&mesh_path, mesh)?;

    let resources = ResourceBundle::open(directory.path())?;
    assert!(resources.has_terrain("spaces/test"));
    assert!(resources.has_scenery_collisions("spaces/test"));
    let standard = MapGeometry::load(&resources, "spaces/test", 7)?;
    let encounter = MapGeometry::load(&resources, "spaces/test", (1 << 16) | 7)?;
    let start = Vec2::new(10.0, 20.0);
    let end = Vec2::new(10.0, 40.0);
    let origin = Vec3::new(start.x, 2.0, start.y);
    let target = Vec3::new(end.x, 2.0, end.y);

    assert_eq!(standard.height_at(start), Some(0.0));
    assert_eq!(standard.height_at(Vec2::new(-25.0, 25.0)), Some(0.0));
    assert!(!standard.path_clear(start, end, 0.65, 1.25));
    assert!(!standard.shot_clear(origin, target));
    assert!(encounter.path_clear(start, end, 0.65, 1.25));
    assert!(encounter.shot_clear(origin, target));
    assert!(!encounter.shot_clear(origin, Vec3::splat(1.0e16)));
    assert!(!encounter.path_clear(start, Vec2::splat(f32::NAN), 0.65, 1.25));
    assert!(!encounter.shot_clear(origin, origin - Vec3::Y * 4.0));
    assert!(!encounter.path_clear(start, Vec2::new(-1.0, -1.0), 0.65, 1.25));

    fs::write(map.join("terrain/00000000.mat"), b"invalid surface")?;
    fs::write(map.join("foliage.bin"), b"invalid foliage")?;
    assert!(terrain::Terrain::load(&resources, "spaces/test").is_err());
    assert!(collision::ObstacleGeometry::load(&resources, "spaces/test", 7).is_err());
    assert!(!MapGeometry::load(&resources, "spaces/test", 7)?.shot_clear(origin, target));

    fs::write(mesh_path, b"truncated")?;
    assert!(MapGeometry::load(&resources, "spaces/test", 7).is_err());
    Ok(())
}
