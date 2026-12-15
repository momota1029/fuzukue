use anyhow::{bail, Context, Result};

use super::{legacy_harness_yaml, read, truthy, Harness, Yaml};

#[derive(Default)]
pub(super) struct Structure {
    pub title: String,
    pub sections: Vec<Section>,
    pub items: Vec<Item>,
    pub external: Vec<String>,
}

pub(super) struct Section {
    pub title: String,
    pub label: String,
    pub numbered: bool,
}

pub(super) struct Item {
    pub section: Option<usize>,
    pub id: String,
    pub proof: String,
    pub proof_only: bool,
    pub subsection: Option<String>,
    pub label: String,
}

impl Structure {
    pub fn load(h: &Harness) -> Result<Option<Self>> {
        let path = h.path("structure", "structure.yaml");
        if !path.exists() {
            return Ok(None);
        }
        let value = legacy_harness_yaml(&read(&path)?)
            .with_context(|| format!("parse {}", path.display()))?;
        if !truthy(&value) {
            return Ok(None);
        }
        if !value.is_mapping() {
            bail!("structure: expected a mapping");
        }

        let mut structure = Self {
            title: text(&value, "title").to_owned(),
            external: sequence(&value["external"], "external")?
                .iter().filter_map(Yaml::as_str).map(str::to_owned).collect(),
            ..Self::default()
        };
        for (index, section) in sequence(&value["sections"], "sections")?.iter().enumerate() {
            structure.sections.push(Section {
                title: text(section, "title").to_owned(),
                label: text(section, "label").to_owned(),
                numbered: section["numbered"].as_bool() != Some(false),
            });
            for item in sequence(&section["items"], "items")? {
                structure.items.push(Item::parse(item, Some(index))?);
            }
        }
        for item in sequence(&value["appendix"], "appendix")? {
            structure.items.push(Item::parse(item, None)?);
        }
        Ok(Some(structure))
    }
}

impl Item {
    fn parse(value: &Yaml, section: Option<usize>) -> Result<Self> {
        let mut item = Self {
            section,
            id: String::new(),
            proof: String::new(),
            proof_only: false,
            subsection: None,
            label: String::new(),
        };
        if let Some(id) = value.as_str() {
            item.id = id.to_owned();
        } else if section.is_some() && value.get("subsection").is_some() {
            item.subsection = Some(text(value, "subsection").to_owned());
            item.label = text(value, "label").to_owned();
        } else if section.is_some() && value.get("proof_of").is_some() {
            item.id = text(value, "proof_of").to_owned();
            item.proof_only = true;
        } else {
            item.id = value["card"].as_str().context("structure: expected a card ID in item")?.to_owned();
            item.proof = text(value, "proof").to_owned();
        }
        Ok(item)
    }

    pub fn heading(&self) -> Option<&str> {
        self.subsection.as_deref().filter(|heading| !heading.is_empty())
    }
}

fn text<'a>(value: &'a Yaml, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn sequence<'a>(value: &'a Yaml, key: &str) -> Result<&'a [Yaml]> {
    if !truthy(value) {
        return Ok(&[]);
    }
    value.as_sequence().map(Vec::as_slice).with_context(|| format!("structure: {key} must be a list"))
}
