use crate::{ResourceBundle, pxml::Element};
use anyhow::{Context, Result, ensure};

impl ResourceBundle {
    /// The starting background and engraving that the client resolves on a battle Vehicle.
    pub fn starting_dog_tag(&self) -> Result<[i32; 2]> {
        let catalog = self.read_xml("scripts/item_defs/dog_tags/dog_tags.xml")?;
        starting_components(&catalog)
    }
}

fn starting_components(catalog: &Element) -> Result<[i32; 2]> {
    let mut ids = catalog
        .get_child_element("startingComponents")
        .and_then(|starting| starting.get_child_string("components"))
        .context("Missing starting dog tag components")?
        .split_whitespace();
    let (Some(first), Some(second), None) = (ids.next(), ids.next(), ids.next()) else {
        anyhow::bail!("Expected two starting dog tag components");
    };
    let ids = [first.parse::<i32>()?, second.parse::<i32>()?];
    ensure!(ids[0] != ids[1], "Duplicate starting dog tag component");
    let find = |view| {
        catalog
            .iter_child_elements()
            .filter(|(name, component)| {
                *name == "component"
                    && component.get_child_string("viewType") == Some(view)
                    && super::xml_flag(component, "isDefault")
                    && !super::xml_flag(component, "isHidden")
            })
            .filter_map(|(_, component)| {
                i32::try_from(component.get_child_integer("componentId")?).ok()
            })
            .find(|id| ids.contains(id))
            .with_context(|| format!("Missing starting dog tag {view}"))
    };
    Ok([find("background")?, find("engraving")?])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pxml::Value;
    use wot_screenplay::Actor;

    fn catalog(selected: &str, hidden: bool) -> Element {
        let mut catalog = Element::new();
        let mut starting = Element::new();
        starting.add_children("components", Value::String(selected.to_owned()));
        catalog.add_children("startingComponents", Value::Element(Box::new(starting)));
        for (id, view) in [(7, "engraving"), (5, "background"), (13, "background")] {
            let mut component = Element::new();
            component.add_children("componentId", Value::Integer(id));
            component.add_children("viewType", Value::String(view.to_owned()));
            component.add_children("isDefault", Value::Boolean(id != 5));
            component.add_children("isHidden", Value::Boolean(id == 7 && hidden));
            catalog.add_children("component", Value::Element(Box::new(component)));
        }
        catalog
    }

    #[test]
    fn resolves_the_client_starting_background_and_engraving() {
        let player = Actor::named("Player").who_can(starting_components);
        assert_eq!(player.reads(&catalog("7 13", false)).unwrap(), [13, 7]);
        for invalid in ["", "7", "7 13 5", "5 13", "7 5", "7 7", "7 999", "seven 13"] {
            assert!(player.reads(&catalog(invalid, false)).is_err(), "{invalid}");
        }
        assert!(player.reads(&catalog("13 7", true)).is_err());
    }
}
