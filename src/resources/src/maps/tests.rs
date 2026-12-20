use super::*;
use anyhow::Result;
use glam::Affine3A;
use std::fs;
use std::io::Write;
use wot_screenplay::Actor;

fn line_of_fire(
    origin: Vec3,
    target: Vec3,
    destroyed: impl Fn(collision::Fragment) -> bool,
) -> impl FnOnce(&MapGeometry) -> ShotPath {
    move |map| map.shot_path(origin, target, destroyed)
}

fn route(
    origin: Vec2,
    target: Vec2,
    max_grade: f32,
    half_width: f32,
    destroyed: impl Fn(collision::Fragment) -> bool,
) -> impl FnOnce(&MapGeometry) -> VehiclePath {
    move |map| map.vehicle_path(origin, target, max_grade, half_width, destroyed)
}

fn flat_map() -> Result<tempfile::TempDir> {
    let directory = tempfile::tempdir()?;
    let map = directory.path().join("res/spaces/test");
    let models = directory.path().join("res/collision-models");
    fs::create_dir_all(map.join("terrain"))?;
    fs::create_dir_all(&models)?;
    ResourceBundle::write_manifest(directory.path(), Default::default(), "fixture".into())?;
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
    let mut surface = b"mat\0".to_vec();
    for field in [1u32, 0, 0, 1, 1, 0, 0, 0x7a697000, 0, 1] {
        surface.extend(field.to_le_bytes());
    }
    let mut cells = flate2::write::ZlibEncoder::new(surface, flate2::Compression::fast());
    cells.write_all(&[0x20])?;
    let surface = cells.finish()?;
    fs::write(map.join("terrain/00000000.mat"), &surface)?;
    fs::write(map.join("terrain/ffff0000.mat"), surface)?;

    Ok(directory)
}

#[test]
fn arena_demands_complete_terrain_and_scenery_but_allows_no_water_or_trees() -> Result<()> {
    let directory = flat_map()?;
    let map = directory.path().join("res/spaces/test");
    let host = Actor::named("Host").who_can(ResourceBundle::open(directory.path())?);
    assert!(host.asks(ResourceBundle::arena_definitions).is_err());
    let load =
        |bundle: &ResourceBundle| collision::ObstacleGeometry::load(bundle, "spaces/test", 7);
    assert!(host.asks(load).is_err());
    fs::write(map.join("collision.bin"), b"WCP2")?;
    assert!(host.asks(load).is_err());
    fs::write(map.join("foliage.bin"), b"WCF1")?;
    assert!(host.asks(load)?.instances().is_empty());
    fs::write(map.join("collision.bin"), b"WCP1")?;
    assert!(
        matches!(host.asks(load), Err(error) if error.to_string().contains("Invalid placement format"))
    );
    let load_terrain = |bundle: &ResourceBundle| terrain::Terrain::load(bundle, "spaces/test");
    assert!(!host.asks(load_terrain)?.submerged(Vec3::ZERO));
    fs::remove_file(map.join("terrain/00000000.mat"))?;
    assert!(host.asks(load_terrain).is_err());
    fs::remove_file(map.join("space.settings"))?;
    assert!(
        host.asks(|bundle| terrain::Terrain::load_elevation(bundle, "spaces/test"))
            .is_err()
    );
    Ok(())
}

#[test]
fn long_sightlines_test_only_loaded_terrain_and_preserve_cover() -> Result<()> {
    let directory = flat_map()?;
    let bundle = ResourceBundle::open(directory.path())?;
    let scout = Actor::named("Scout").who_can(terrain::Terrain::load(&bundle, "spaces/test")?);
    let from = Vec3::new(-2000.0, 20.0, 20.0);
    assert!(!scout.asks(|ground| ground.blocks_sight(from, Vec3::X, 1.0e18)));
    let end = Vec3::new(2000.0, -21.0, 20.0);
    let ray = end - from;
    assert!(scout.asks(|ground| ground.blocks_sight(from, ray.normalize(), ray.length())));
    assert!(scout.asks(|ground| ground.blocks_sight(
        Vec3::new(20.0, 1000.0, 20.0),
        -Vec3::Y,
        1.0e18
    )));
    assert!(!scout.asks(|ground| ground.blocks_sight(
        Vec3::new(20.0, 1000.0, 20.0),
        Vec3::Y,
        1.0e18
    )));
    Ok(())
}

#[test]
fn geometry_queries_respect_terrain_and_variant_specific_mesh_placements() -> Result<()> {
    let directory = flat_map()?;
    let map = directory.path().join("res/spaces/test");
    let models = directory.path().join("res/collision-models");
    let mut placement = b"WCP2".to_vec();
    for field in [7u32, 1, u32::MAX] {
        placement.extend(field.to_le_bytes());
    }
    for coordinate in Affine3A::IDENTITY.to_cols_array() {
        placement.extend(coordinate.to_le_bytes());
    }
    fs::write(map.join("collision.bin"), placement)?;

    let mut mesh = b"WCM6".to_vec();
    for field in [19u32, 20, 0, 0, 0, 0] {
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
    let standard_scout =
        Actor::named("Standard scout").who_can(MapGeometry::load(&resources, "spaces/test", 7)?);
    let encounter_scout = Actor::named("Encounter scout").who_can(MapGeometry::load(
        &resources,
        "spaces/test",
        (1 << 16) | 7,
    )?);
    let start = Vec2::new(10.0, 20.0);
    let end = Vec2::new(10.0, 40.0);
    let origin = Vec3::new(start.x, 2.0, start.y);
    let target = Vec3::new(end.x, 2.0, end.y);

    assert_eq!(
        standard_scout.asks(|standard| standard.height_at(start)),
        Some(0.0)
    );
    assert_eq!(
        standard_scout.asks(|standard| standard.height_at(Vec2::new(-25.0, 25.0))),
        Some(0.0)
    );
    assert!(!standard_scout.asks(|standard| standard.path_clear(start, end, 0.65, 1.25)));
    assert!(!standard_scout.asks(|standard| standard.shot_clear(origin, target)));
    assert!(encounter_scout.asks(|encounter| encounter.path_clear(start, end, 0.65, 1.25)));
    assert!(encounter_scout.asks(|encounter| encounter.shot_clear(origin, target)));
    assert!(!encounter_scout.asks(|encounter| encounter.shot_clear(origin, Vec3::splat(1.0e16))));
    assert!(!encounter_scout.asks(|encounter| encounter.path_clear(
        start,
        Vec2::splat(f32::NAN),
        0.65,
        1.25
    )));
    assert!(
        !encounter_scout.asks(|encounter| encounter.shot_clear(origin, origin - Vec3::Y * 4.0))
    );
    assert!(!encounter_scout.asks(|encounter| encounter.path_clear(
        start,
        Vec2::new(-1.0, -1.0),
        0.65,
        1.25
    )));

    fs::write(map.join("terrain/00000000.mat"), b"invalid surface")?;
    fs::write(map.join("foliage.bin"), b"invalid foliage")?;
    assert!(terrain::Terrain::load(&resources, "spaces/test").is_err());
    assert!(collision::ObstacleGeometry::load(&resources, "spaces/test", 7).is_err());
    assert!(!MapGeometry::load(&resources, "spaces/test", 7)?.shot_clear(origin, target));

    fs::write(&mesh_path, b"WCM5")?;
    assert!(
        matches!(MapGeometry::load(&resources, "spaces/test", 7), Err(error) if error.to_string().contains("Invalid mesh format"))
    );
    fs::write(mesh_path, b"WCM6truncated")?;
    assert!(MapGeometry::load(&resources, "spaces/test", 7).is_err());
    Ok(())
}

fn layered_map(walls: &[(f32, u32, u32, u32)]) -> Result<MapGeometry> {
    let directory = flat_map()?;
    let map = directory.path().join("res/spaces/test");
    let models = directory.path().join("res/collision-models");
    let mut placements = b"WCP2".to_vec();
    for (index, &(z, flags, native, part)) in walls.iter().enumerate() {
        let model = index as u32;
        for field in [model, 1, native] {
            placements.extend(field.to_le_bytes());
        }
        let transform = Affine3A::from_translation(Vec3::Z * z);
        for coordinate in transform.to_cols_array() {
            placements.extend(coordinate.to_le_bytes());
        }
        let mut mesh = b"WCM6".to_vec();
        let hp = if part == 0 { 0 } else { 5 };
        for field in [19u32, 19, flags, part, hp, 0] {
            mesh.extend(field.to_le_bytes());
        }
        for coordinate in [0.0f32, 0.0, 0.0, 50.0, 0.0, 0.0, 0.0, 15.0, 0.0] {
            mesh.extend(coordinate.to_le_bytes());
        }
        fs::write(models.join(format!("{model:08x}.mesh")), mesh)?;
    }
    fs::write(map.join("collision.bin"), placements)?;
    let bundle = ResourceBundle::open(directory.path())?;
    MapGeometry::load(&bundle, "spaces/test", 7)
}

#[test]
fn shots_and_driving_distinguish_breakable_scenery_from_a_solid_wall_behind_it() -> Result<()> {
    use collision::{Object, RETAIN_VEHICLE_WALL, SHELLS_PASS, VEHICLES_PASS};
    let commander = Actor::named("Commander").who_can(layered_map(&[
        (20.0, 0, 211, 2),
        (16.0, 0, 147, 1),
        (15.0, 0, 147, 1),
        (25.0, VEHICLES_PASS, 300, 0),
        (30.0, SHELLS_PASS | RETAIN_VEHICLE_WALL, 400, 1),
        (40.0, 0, 500, 0),
    ])?);
    let origin = Vec3::new(10.0, 1.0, 10.0);
    let at = |z| Vec3::new(10.0, 1.0, z);
    let drive = |end: Vec3, all_destroyed: bool| {
        commander.asks(route(origin.xz(), end.xz(), 0.5, 1.0, |_| all_destroyed))
    };
    let ShotPath::Breakable(hits) = commander.asks(line_of_fire(origin, at(21.0), |_| false))
    else {
        panic!("expected both doors, with repeated faces deduplicated")
    };
    assert_eq!(
        hits.iter()
            .map(|hit| (
                hit.fragment.object,
                hit.fragment.part,
                hit.fragment.health,
                hit.distance
            ))
            .collect::<Vec<_>>(),
        [
            (Object::Native(147), 1, 5, 5.0),
            (Object::Native(211), 2, 5, 10.0)
        ]
    );
    let skip_first = |fragment: collision::Fragment| fragment.same_part(hits[0].fragment);
    assert_eq!(
        commander.asks(line_of_fire(origin, at(21.0), skip_first)),
        ShotPath::Breakable(vec![hits[1]])
    );
    assert_eq!(
        commander.asks(route(origin.xz(), at(21.0).xz(), 0.5, 1.0, skip_first)),
        VehiclePath::Breakable(hits[1])
    );
    assert_eq!(drive(at(21.0), false), VehiclePath::Breakable(hits[0]));
    assert_eq!(drive(at(26.0), true), VehiclePath::Clear);
    assert_eq!(
        commander.asks(line_of_fire(origin, at(25.0), |_| false)),
        ShotPath::Blocked,
        "a solid at an arc segment endpoint blocks the entire shot"
    );
    assert_eq!(drive(at(30.0), false), VehiclePath::Blocked);
    assert_eq!(
        drive(at(30.0), true),
        VehiclePath::Blocked,
        "vehicle walls survive destruction"
    );
    assert_eq!(
        commander.asks(line_of_fire(at(26.0), at(35.0), |_| false)),
        ShotPath::Clear
    );
    assert_eq!(
        commander.asks(line_of_fire(origin, at(43.0), |_| true)),
        ShotPath::Blocked
    );
    assert_eq!(
        commander.asks(line_of_fire(origin, Vec3::new(10.0, -0.5, 23.0), |_| false)),
        ShotPath::Blocked
    );
    assert_eq!(
        commander.asks(line_of_fire(at(99.0), at(103.0), |_| true)),
        ShotPath::Blocked,
        "unknown terrain"
    );
    Ok(())
}

#[test]
fn fragment_budget_counts_distinct_objects_across_the_whole_segment() -> Result<()> {
    let walls = (1..=34)
        .rev()
        .map(|i| (10.0 + i as f32, 0, i, 1))
        .collect::<Vec<_>>();
    let commander = Actor::named("Commander").who_can(layered_map(&walls)?);
    let origin = Vec3::new(10.0, 2.0, 10.0);
    let shot =
        |distance| commander.asks(line_of_fire(origin, origin + Vec3::Z * distance, |_| false));
    for n in [9, 32] {
        assert!(
            matches!(shot(n as f32 + 0.1), ShotPath::Breakable(hits) if hits.len() == n && hits.windows(2).all(|pair| pair[0].distance < pair[1].distance))
        );
    }
    assert_eq!(shot(33.1), ShotPath::Blocked);
    Ok(())
}

#[test]
fn verified_standing_tree_blocks_only_the_driving_probe_until_it_falls() -> Result<()> {
    use collision::{Object, TREE_PART};
    let directory = flat_map()?;
    let map = directory.path().join("res/spaces/test");
    fs::write(map.join("collision.bin"), b"WCP2")?;
    let mut trees = b"WCT2".to_vec();
    trees.extend(123u32.to_le_bytes());
    trees.extend(6u32.to_le_bytes());
    for coordinate in [10.0_f32, 0.0, 15.0, 1.0, 9.0] {
        trees.extend(coordinate.to_le_bytes());
    }
    fs::write(map.join("trees.bin"), trees)?;
    let bundle = ResourceBundle::open(directory.path())?;
    let commander =
        Actor::named("Commander").who_can(MapGeometry::load(&bundle, "spaces/test", 7)?);
    let start = Vec3::new(10.0, 1.0, 10.0);
    let end = Vec3::new(10.0, 1.0, 20.0);
    assert_eq!(
        commander.asks(line_of_fire(start, end, |_| false)),
        ShotPath::Clear
    );
    let VehiclePath::Breakable(tree) =
        commander.asks(route(start.xz(), end.xz(), 0.5, 1.0, |_| false))
    else {
        panic!("standing trunk must be a vehicle contact")
    };
    assert_eq!(
        (
            tree.fragment.object,
            tree.fragment.part,
            tree.fragment.health
        ),
        (Object::Native(123), TREE_PART, 6)
    );
    assert_eq!(
        commander.asks(route(start.xz(), end.xz(), 0.5, 1.0, |part| tree
            .fragment
            .same_part(part))),
        VehiclePath::Clear
    );
    Ok(())
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the Munich replay map"]
fn munich_replay_fragile_is_a_driving_contact_in_the_resource_map() -> Result<()> {
    let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let bundle = ResourceBundle::open(std::path::Path::new(&root))?;
    let commander =
        Actor::named("Commander").who_can(MapGeometry::load(&bundle, "spaces/17_munchen", 17)?);
    let start = Vec2::new(-44.44263, -89.506325);
    let (sin, cos) = 0.5797657_f32.sin_cos();
    let end = start + Vec2::new(sin, cos) * 9.0;
    let VehiclePath::Breakable(hit) = commander.asks(route(start, end, 0.65, 1.25, |_| false))
    else {
        panic!("expected a breakable obstruction on the Munich replay approach");
    };
    assert_eq!(hit.fragment.part, 1);
    assert!(matches!(
        commander.asks(route(start, end, 0.65, 1.25, |_| true)),
        VehiclePath::Clear
    ));
    Ok(())
}

#[test]
fn prebattle_waypoints_follow_the_gameplay_mask_and_authored_team() -> Result<()> {
    use crate::pxml::{Element, Value, Vector};
    let directory = flat_map()?;
    let host = Actor::named("Host").who_can(ResourceBundle::open(directory.path())?);
    let geometry = "spaces/test";
    assert!(
        host.asks(|bundle| bundle.prebattle_markers(geometry, 7))?
            .is_empty()
    );
    let mut objects = Element::new();
    let position = Vec3::new(-350.00644, 1.982673, -43.315254);
    let matrix = Affine3A::from_translation(position).to_cols_array();
    for (visibility, team) in [(1, "both"), (2, "team2"), (2, "team1")] {
        let mut props = Element::new();
        props.add_children("Teams", Value::String(team.into()));
        props.add_children("LocationName", Value::String("Location".into()));
        let mut marker = Element::new();
        marker.add_children("visibilityMask", Value::Integer(visibility));
        marker.add_children(
            "transform",
            Value::Vector(Vector::from_smallvec(smallvec::SmallVec::from_slice(
                &matrix,
            ))),
        );
        marker.add_children("properties", Value::Element(Box::new(props)));
        objects.add_children("marker", Value::Element(Box::new(marker)));
    }
    crate::pxml::to_writer(
        fs::File::create(
            directory
                .path()
                .join("res/spaces/test/prebattle_markers.xml"),
        )?,
        &objects,
    )?;
    let standard = host.asks(|bundle| bundle.prebattle_markers(geometry, 7))?;
    assert_eq!(standard.len(), 1);
    assert_eq!(standard[0].teams, [true, true]);
    assert_eq!(standard[0].position, position);
    assert_eq!(standard[0].name, "Location");
    let encounter = host.asks(|bundle| bundle.prebattle_markers(geometry, (1 << 16) | 7))?;
    assert_eq!(
        encounter
            .iter()
            .map(|marker| marker.teams)
            .collect::<Vec<_>>(),
        [[false, true], [true, false]]
    );
    Ok(())
}
