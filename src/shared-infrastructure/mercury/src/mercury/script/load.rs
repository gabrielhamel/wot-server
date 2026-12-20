//! Build the Mercury script ABI from the definitions in an extracted resource bundle.

use std::{
    collections::{HashMap, HashSet},
    io,
};

use tracing::debug;
use wot_resources::{ResourceBundle, script::ScriptDefinition};

use super::{
    def::{Component, Entity, Interface, Script},
    parse,
    ty::TySystem,
};

pub fn load(resources: &ResourceBundle) -> io::Result<Script> {
    let mut model = Script::default();
    resources.visit_script_definitions(|definition| match definition {
        ScriptDefinition::Aliases(data) => parse::parse_aliases(&data, &mut model.tys),
        ScriptDefinition::Interface { name, data } => {
            model
                .interfaces
                .push(parse::parse_interface(&data, &mut model.tys, name));
        }
        ScriptDefinition::Entity {
            name,
            extension,
            data,
        } => {
            let id = model.entities.len() + 1;
            model.entities.push(parse::parse_entity(
                &data,
                &mut model.tys,
                id,
                name,
                extension,
            ));
        }
        ScriptDefinition::Component {
            name,
            dynamic,
            has_client_class,
            data,
        } => {
            let component = Component {
                of_entities: parse::parse_of_entity(&data),
                interface: parse::parse_interface(&data, &mut model.tys, name.clone()),
                name: name.into(),
                has_client_class,
            };
            if dynamic {
                model.dynamic_components.push(component);
            } else {
                model.static_components.push(component);
            }
        }
    })?;
    let Script { tys, entities, .. } = &mut model;
    flatten_parents(entities, |name, ext_name| {
        read_external_parent(resources, tys, ext_name, name, &mut HashSet::new())
    })?;
    debug!("loaded {} types", model.tys.count());
    Ok(model)
}

/// Splice `parent`'s members in *front* of `child`'s, leaving `child`'s own name alone.
fn prepend_interface(child: &mut Interface, mut parent: Interface) {
    fn splice<T>(front: &mut Vec<T>, back: &mut Vec<T>) {
        front.append(back);
        std::mem::swap(front, back);
    }
    splice(&mut parent.implements, &mut child.implements);
    splice(&mut parent.temp_properties, &mut child.temp_properties);
    splice(&mut parent.properties, &mut child.properties);
    splice(&mut parent.client_methods, &mut child.client_methods);
    splice(&mut parent.base_methods, &mut child.base_methods);
    splice(&mut parent.cell_methods, &mut child.cell_methods);
}

/// Fold every entity's `<Parent>` chain into its own interface.
///
/// BigWorld's `EntityDescription::parse` reads `<Parent>` before anything else and
/// recursively parses the parent's whole def into the *same* description, only then
/// running `parseInterface` on the child's own section
/// (`lib/entitydef/entity_description.cpp:194`). So an entity inherits its parent's
/// `Implements`, properties and methods, and every inherited member comes *first* in
/// declaration order -- which is what the size-sorted exposed-id tables break ties on.
///
/// Nothing in `scripts/entities.xml` hints that this is happening. `SPGZone`, type id
/// 0x32 from `story_mode`, has `<Parent>AreaOfEffect</Parent>` as its entire def: without
/// inheritance its method table is empty, yet the server calls
/// `AreaOfEffect::playEffect(STRING, VECTOR3, FLOAT32)` on it as exposed method 0. 15
/// entities in the current client use `<Parent>`, chained up to three deep (`HeroTank` ->
/// `ClientSelectableCameraVehicle` -> `ClientSelectableCameraObject` ->
/// `ClientSelectableObject`).
///
/// Run as a fixpoint over the already-parsed entities rather than by walking each child's
/// chain back to the root: an ancestor is then flattened once and reused by every
/// descendant (`AreaOfEffect` alone has four), instead of being re-read and re-parsed per
/// child, per level.
fn flatten_parents(
    entities: &mut [Entity],
    mut read_external: impl FnMut(&str, Option<&str>) -> io::Result<Option<Interface>>,
) -> io::Result<()> {
    let index_of: HashMap<String, usize> = entities
        .iter()
        .enumerate()
        .map(|(index, entity)| (entity.interface.name.to_string(), index))
        .collect();

    // Parents read through `read_external`, cached so a name is only ever read once even
    // when several entities inherit it.
    let mut external: HashMap<String, Interface> = HashMap::new();

    // "Flat" = this entity's interface already holds everything it inherits. Parentless
    // entities start out flat; every other becomes flat once its parent is, so repeated
    // sweeps resolve one generation each, whatever order the entities are declared in.
    let mut flat: HashSet<String> = entities
        .iter()
        .filter(|entity| entity.parent.is_none())
        .map(|entity| entity.interface.name.to_string())
        .collect();

    while flat.len() < entities.len() {
        let mut progressed = false;

        for index in 0..entities.len() {
            let name = entities[index].interface.name.to_string();
            if flat.contains(&name) {
                continue;
            }

            // Not flat implies a parent: the parentless are all flat from the start.
            let parent_name = entities[index].parent.clone().unwrap();

            let parent = if let Some(&parent_index) = index_of.get(&parent_name) {
                if !flat.contains(&parent_name) {
                    continue; // Wait for a later sweep to flatten the parent first.
                }
                entities[parent_index].interface.clone()
            } else {
                // Not an entity type: read its def, on demand and once. `RepairBase` is
                // the only one in the current client -- see `read_external_parent`.
                if !external.contains_key(&parent_name) {
                    let ext_name = entities[index].from_extension.clone();
                    match read_external(&parent_name, ext_name.as_deref())? {
                        Some(parent) => {
                            external.insert(parent_name.clone(), parent);
                        }
                        None => {
                            debug!(
                                "entity {name} declares <Parent>{parent_name}</Parent> \
                                    but no such def exists"
                            );
                            flat.insert(name);
                            progressed = true;
                            continue;
                        }
                    }
                }
                external[&parent_name].clone()
            };

            debug!("entity {name} inherits {}", parent.name);
            prepend_interface(&mut entities[index].interface, parent);
            flat.insert(name);
            progressed = true;
        }

        if !progressed {
            // Every entity left is waiting on a parent that is itself waiting: a
            // `<Parent>` cycle. Leave them unflattened rather than spinning forever.
            let stuck: Vec<&str> = entities
                .iter()
                .map(|entity| &*entity.interface.name)
                .filter(|name| !flat.contains(*name))
                .collect();
            debug!("cyclic <Parent> chain among {stuck:?}, left unresolved");
            break;
        }
    }

    Ok(())
}

/// Read a `<Parent>` that is not itself an entity type, from its def file, with its own
/// `<Parent>` chain already folded in. `Ok(None)` when no def exists under either root.
///
/// A parent need not be an entity type at all: BigWorld resolves `<Parent>` by filename
/// (`getDefsDir() + "/" + name + ".def"`), never through the entity registry, so a def can
/// exist purely to be inherited. `RepairBase` is the only one in the current client -- 51
/// def files against 50 registered types -- and it is `StepRepairPoint`'s parent.
///
/// `seen` guards against a `<Parent>` cycle among such defs, which would otherwise recurse
/// forever; [`flatten_parents`] handles cycles among real entities separately.
fn read_external_parent(
    resources: &ResourceBundle,
    tys: &mut TySystem,
    ext_name: Option<&str>,
    name: &str,
    seen: &mut HashSet<String>,
) -> io::Result<Option<Interface>> {
    if !seen.insert(name.to_string()) {
        debug!("cyclic <Parent> chain at {name}, left unresolved");
        return Ok(None);
    }

    let Some(elt) = resources.script_parent_definition(ext_name, name)? else {
        return Ok(None);
    };

    let mut interface = parse::parse_interface(&elt, tys, name.to_string());

    // An external parent's own parent is resolved the same way, from disk: it is outside
    // the entity list too, or -- not seen in any shipped def so far -- an entity type that
    // the fixpoint may not have flattened yet, which reading the def sidesteps.
    if let Some(grandparent) = elt
        .get_child("Parent")
        .and_then(wot_resources::pxml::Value::as_string)
        && let Some(grandparent) =
            read_external_parent(resources, tys, ext_name, grandparent, seen)?
    {
        prepend_interface(&mut interface, grandparent);
    }

    Ok(Some(interface))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mercury::script::def::{Method, Property, PropertyFlags, VariableHeaderSize};
    use crate::mercury::script::ty::TyKind;
    use wot_resources::pxml::{self, Value};
    use wot_screenplay::Actor;

    #[test]
    fn loads_definitions_and_component_metadata_from_a_bundle() {
        let directory = tempfile::tempdir().unwrap();
        ResourceBundle::write_manifest(
            directory.path(),
            ["ExampleComponent".to_string()].into(),
            "fixture".into(),
        )
        .unwrap();
        let root = directory.path().join("res");
        std::fs::create_dir_all(root.join("scripts/entity_defs/interfaces")).unwrap();
        let empty = pxml::Element::new;
        let mut entities = empty();
        entities.push_child(
            "ClientServerEntities".into(),
            Value::Element(Box::new(empty())),
        );
        let mut component_names = empty();
        component_names.push_child("ExampleComponent".into(), Value::default());
        let mut components = empty();
        components.push_child(
            "StaticComponents".into(),
            Value::Element(Box::new(component_names)),
        );
        for (path, definition) in [
            ("scripts/entity_defs/alias.xml", empty()),
            ("scripts/entities.xml", entities),
            ("scripts/components.xml", components),
            ("scripts/component_defs/ExampleComponent.def", empty()),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            pxml::to_writer(std::fs::File::create(path).unwrap(), &definition).unwrap();
        }
        let client =
            Actor::named("Client").who_can(ResourceBundle::open(directory.path()).unwrap());
        let model = client.asks(load).unwrap();
        assert!(model.entities.is_empty());
        let [component] = model.static_components.as_slice() else {
            panic!("expected one loaded component");
        };
        assert_eq!(component.name.as_ref(), "ExampleComponent");
        assert!(component.has_client_class);
    }

    fn iface(name: &str, implements: &[&str], property: &str, method: &str) -> Interface {
        let mut tys = TySystem::default();
        let ty = tys.register(None, TyKind::UInt8);
        Interface {
            name: name.into(),
            implements: implements.iter().map(|s| s.to_string()).collect(),
            properties: vec![Property {
                name: property.into(),
                ty,
                persistent: false,
                identifier: false,
                indexed: false,
                database_len: None,
                default: None,
                flags: PropertyFlags::AllClients,
                volatile: false,
                detail_level: None,
            }],
            temp_properties: vec![format!("temp_{name}")],
            client_methods: vec![Method {
                name: method.into(),
                exposed_to_all_clients: true,
                exposed_to_own_client: true,
                variable_header_size: VariableHeaderSize::Variable8,
                args: Vec::new(),
            }],
            base_methods: Vec::new(),
            cell_methods: Vec::new(),
        }
    }

    fn entity(id: usize, interface: Interface, parent: Option<&str>) -> Entity {
        Entity {
            interface,
            parent: parent.map(str::to_string),
            id,
            from_extension: None,
        }
    }

    /// `EntityDescription::parse` recurses into `<Parent>` *before* parsing the child's own
    /// section, so every inherited member precedes the child's in declaration order --
    /// which is what the size-sorted exposed-id tables break ties on. Grandparents
    /// therefore come before parents, and the child stays last.
    #[test]
    fn parents_are_folded_in_ahead_of_the_child() {
        let mut loader = Actor::named("Interface loader").who_can(iface(
            "HeroTank",
            &["ChildIface"],
            "vehicleGunPitch",
            "childMethod",
        ));

        // Applied the way a chain resolves: nearest ancestor first, each prepend pushing
        // the older generation further to the front.
        loader.attempts_to(|child| {
            prepend_interface(
                child,
                iface(
                    "ClientSelectableCameraVehicle",
                    &["ParentIface"],
                    "modelName",
                    "parentMethod",
                ),
            )
        });
        loader.attempts_to(|child| {
            prepend_interface(
                child,
                iface(
                    "ClientSelectableObject",
                    &["GrandIface"],
                    "edgeMode",
                    "grandMethod",
                ),
            )
        });

        let child = loader.into_ability();
        assert_eq!(
            &*child.name, "HeroTank",
            "folding must not rename the child"
        );
        assert_eq!(
            child.implements,
            ["GrandIface", "ParentIface", "ChildIface"]
        );
        assert_eq!(
            child
                .properties
                .iter()
                .map(|p| &*p.name)
                .collect::<Vec<_>>(),
            ["edgeMode", "modelName", "vehicleGunPitch"]
        );
        assert_eq!(
            child
                .client_methods
                .iter()
                .map(|m| &*m.name)
                .collect::<Vec<_>>(),
            ["grandMethod", "parentMethod", "childMethod"]
        );
        assert_eq!(
            child.temp_properties,
            [
                "temp_ClientSelectableObject",
                "temp_ClientSelectableCameraVehicle",
                "temp_HeroTank"
            ]
        );
    }

    /// The fixpoint resolves a chain whatever order the entities are declared in -- a
    /// child may well precede its parent in `scripts/entities.xml` (live:
    /// `ClientSelectableCameraObject` is id 14, three slots *before* nothing it needs, but
    /// `HeroTank` at 20 depends on `ClientSelectableCameraVehicle` at 15) -- and reuses a
    /// shared ancestor rather than re-reading it per descendant.
    #[test]
    fn flatten_resolves_chains_in_any_declaration_order() {
        // Deliberately declared child-first, deepest-first.
        let mut loader = Actor::named("Entity loader").who_can(vec![
            entity(
                1,
                iface("HeroTank", &[], "vehicleGunPitch", "childMethod"),
                Some("CameraVehicle"),
            ),
            entity(
                2,
                iface("CameraVehicle", &[], "modelName", "parentMethod"),
                Some("Selectable"),
            ),
            entity(3, iface("Selectable", &[], "edgeMode", "grandMethod"), None),
            entity(
                4,
                iface("Sibling", &[], "siblingProp", "siblingMethod"),
                Some("Selectable"),
            ),
        ]);

        // No entity here has an out-of-`entities` parent, so the resolver is never called.
        loader
            .attempts_to(|entities| {
                flatten_parents(entities, |name, _| {
                    panic!("unexpected external parent {name}")
                })
            })
            .unwrap();

        let entities = loader.into_ability();
        assert_eq!(
            entities[0]
                .interface
                .client_methods
                .iter()
                .map(|m| &*m.name)
                .collect::<Vec<_>>(),
            ["grandMethod", "parentMethod", "childMethod"],
            "a two-deep chain must resolve outermost-ancestor-first"
        );
        assert_eq!(
            entities[3]
                .interface
                .client_methods
                .iter()
                .map(|m| &*m.name)
                .collect::<Vec<_>>(),
            ["grandMethod", "siblingMethod"],
            "a shared ancestor must be folded into every descendant"
        );
        assert_eq!(
            entities[2]
                .interface
                .client_methods
                .iter()
                .map(|m| &*m.name)
                .collect::<Vec<_>>(),
            ["grandMethod"],
            "a parentless entity must be left alone"
        );
    }
}
