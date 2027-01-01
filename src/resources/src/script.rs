mod results;
pub use results::{AvatarRows, BattleResultLayout, ResultRow};

use std::{collections::HashSet, io};

use crate::{ResourceBundle, pxml::Element};

/// Definitions in the order used to build the client script ABI.
pub enum ScriptDefinition {
    Aliases(Box<Element>),
    Interface {
        name: String,
        data: Box<Element>,
    },
    Entity {
        name: String,
        extension: Option<String>,
        data: Box<Element>,
    },
    Component {
        name: String,
        dynamic: bool,
        has_client_class: bool,
        data: Box<Element>,
    },
}

impl ResourceBundle {
    pub fn visit_script_definitions(
        &self,
        mut visit: impl FnMut(ScriptDefinition),
    ) -> io::Result<()> {
        visit(ScriptDefinition::Aliases(
            self.read_xml("scripts/entity_defs/alias.xml")?,
        ));
        self.visit_interfaces("scripts/entity_defs/interfaces", &mut visit)?;
        match self.visit_interfaces("scripts/component_defs/interfaces", &mut visit) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            result => result?,
        }

        let entities = self.read_xml("scripts/entities.xml")?;
        let names = entities
            .get_child_element("ClientServerEntities")
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Missing ClientServerEntities in scripts/entities.xml",
                )
            })?;
        self.visit_entities(names, None, &mut visit)?;
        let mut seen = HashSet::new();
        let components = self.read_xml("scripts/components.xml")?;
        self.visit_components(&components, None, &mut seen, &mut visit)?;

        let mut extensions = Vec::new();
        for entry in self.read_dir("")? {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && let Ok(name) = entry.file_name().into_string()
            {
                extensions.push(name);
            }
        }
        extensions.sort_unstable();
        for extension in extensions {
            let Some(descriptor) =
                self.optional_script_xml(&format!("{extension}/extension.xml"))?
            else {
                continue;
            };
            if let Some(components) = descriptor.get_child_element("Components") {
                self.visit_components(components, Some(&extension), &mut seen, &mut visit)?;
            }
            if let Some(names) = descriptor
                .get_child_element("Entities")
                .and_then(|entities| entities.get_child_element("ClientServerEntities"))
            {
                self.visit_entities(names, Some(&extension), &mut visit)?;
            }
        }
        Ok(())
    }

    /// An extension's entity definitions take precedence over the base game's definitions.
    pub fn script_parent_definition(
        &self,
        extension: Option<&str>,
        name: &str,
    ) -> io::Result<Option<Box<Element>>> {
        if let Some(extension) = extension
            && let Some(data) =
                self.optional_script_xml(&format!("{extension}/scripts/entity_defs/{name}.def"))?
        {
            return Ok(Some(data));
        }
        self.optional_script_xml(&format!("scripts/entity_defs/{name}.def"))
    }

    fn visit_interfaces(
        &self,
        directory: &str,
        visit: &mut impl FnMut(ScriptDefinition),
    ) -> io::Result<()> {
        let mut names = Vec::new();
        for entry in self.read_dir(directory)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && let Ok(file) = entry.file_name().into_string()
                && let Some(name) = file.strip_suffix(".def")
            {
                names.push(name.to_owned());
            }
        }
        names.sort_unstable();
        for name in names {
            let data = self.read_xml(&format!("{directory}/{name}.def"))?;
            visit(ScriptDefinition::Interface { name, data });
        }
        Ok(())
    }

    fn visit_entities(
        &self,
        names: &Element,
        extension: Option<&str>,
        visit: &mut impl FnMut(ScriptDefinition),
    ) -> io::Result<()> {
        for (name, _) in names.iter_children_all() {
            let path = script_path(extension, "entity_defs", name);
            visit(ScriptDefinition::Entity {
                name: name.clone(),
                extension: extension.map(str::to_owned),
                data: self.read_xml(&path)?,
            });
        }
        Ok(())
    }

    fn visit_components(
        &self,
        lists: &Element,
        extension: Option<&str>,
        seen: &mut HashSet<String>,
        visit: &mut impl FnMut(ScriptDefinition),
    ) -> io::Result<()> {
        for (list, dynamic) in [("StaticComponents", false), ("DynamicComponents", true)] {
            let Some(names) = lists.get_child_element(list) else {
                continue;
            };
            for (name, _) in names.iter_children_all() {
                if seen.insert(name.clone()) {
                    let path = script_path(extension, "component_defs", name);
                    visit(ScriptDefinition::Component {
                        name: name.clone(),
                        dynamic,
                        has_client_class: self.has_component_client_class(name),
                        data: self.read_xml(&path)?,
                    });
                }
            }
        }
        Ok(())
    }

    fn optional_script_xml(&self, path: &str) -> io::Result<Option<Box<Element>>> {
        match self.read_xml(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            result => result.map(Some),
        }
    }
}

fn script_path(extension: Option<&str>, directory: &str, name: &str) -> String {
    match extension {
        Some(extension) => format!("{extension}/scripts/{directory}/{name}.def"),
        None => format!("scripts/{directory}/{name}.def"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pxml;
    use std::{fs, path::Path};
    use wot_screenplay::Actor;

    fn document(children: &[(&str, Element)]) -> Element {
        let mut document = Element::new();
        for (name, value) in children {
            document.push_child(
                (*name).into(),
                pxml::Value::Element(Box::new(value.clone())),
            );
        }
        document
    }

    fn write(root: &Path, path: &str, data: &Element) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        pxml::to_writer(fs::File::create(path).unwrap(), data).unwrap();
    }

    #[test]
    fn visits_extensions_in_abi_order_and_resolves_inherited_definitions() {
        let directory = tempfile::tempdir().unwrap();
        ResourceBundle::write_manifest(
            directory.path(),
            ["Repeated".to_owned()].into(),
            "fixture".into(),
        )
        .unwrap();
        let root = directory.path().join("res");
        let empty = Element::new();
        fs::create_dir_all(root.join("scripts/entity_defs/interfaces")).unwrap();
        write(&root, "scripts/entity_defs/alias.xml", &empty);
        write(
            &root,
            "scripts/entities.xml",
            &document(&[("ClientServerEntities", document(&[("Base", empty.clone())]))]),
        );
        write(&root, "scripts/entity_defs/Base.def", &empty);
        write(
            &root,
            "scripts/components.xml",
            &document(&[("StaticComponents", document(&[("Repeated", empty.clone())]))]),
        );
        write(&root, "scripts/component_defs/Repeated.def", &empty);
        for (extension, entity) in [
            ("z_extension", "FirstOnDisk"),
            ("a_extension", "FirstInRegistry"),
        ] {
            let entities =
                document(&[("ClientServerEntities", document(&[(entity, empty.clone())]))]);
            let components = document(&[(
                "DynamicComponents",
                document(&[("Repeated", empty.clone())]),
            )]);
            write(
                &root,
                &format!("{extension}/extension.xml"),
                &document(&[("Entities", entities), ("Components", components)]),
            );
            write(
                &root,
                &format!("{extension}/scripts/entity_defs/{entity}.def"),
                &empty,
            );
        }
        write(
            &root,
            "a_extension/scripts/entity_defs/Base.def",
            &document(&[("Override", empty)]),
        );
        let loader =
            Actor::named("Loader").who_can(ResourceBundle::open(directory.path()).unwrap());
        let mut entities = Vec::new();
        let mut components = Vec::new();
        loader
            .asks(|resources| {
                resources.visit_script_definitions(|definition| match definition {
                    ScriptDefinition::Entity { name, .. } => entities.push(name),
                    ScriptDefinition::Component {
                        name,
                        dynamic,
                        has_client_class,
                        ..
                    } => components.push((name, dynamic, has_client_class)),
                    _ => {}
                })
            })
            .unwrap();
        assert_eq!(entities, ["Base", "FirstInRegistry", "FirstOnDisk"]);
        assert_eq!(components, [("Repeated".into(), false, true)]);
        let extension = loader
            .asks(|resources| resources.script_parent_definition(Some("a_extension"), "Base"))
            .unwrap()
            .unwrap();
        assert!(extension.get_child("Override").is_some());
        let base = loader
            .asks(|resources| resources.script_parent_definition(Some("z_extension"), "Base"))
            .unwrap()
            .unwrap();
        assert!(base.get_child("Override").is_none());
    }
}
