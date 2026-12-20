#![forbid(unsafe_code)]

#[cfg(feature = "catalog")]
pub mod catalog;

pub mod gettext;
#[cfg(feature = "maps")]
pub mod maps;
pub mod pxml;
#[cfg(feature = "script")]
pub mod script;

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    path::Path,
    sync::Arc,
};

#[cfg(any(feature = "maps", feature = "catalog", feature = "script"))]
use std::{fs, path::PathBuf};

pub const NATIONS: &[&str] = &[
    "ussr", "germany", "usa", "china", "france", "uk", "japan", "czech", "sweden", "poland",
    "italy",
];

const MANIFEST: &str = "manifest.json";
const FORMAT_VERSION: u32 = 1;

/// A read-only view of an extracted resource bundle.
#[derive(Clone)]
pub struct ResourceBundle {
    #[cfg(any(feature = "maps", feature = "catalog", feature = "script"))]
    root: PathBuf,
    manifest: Arc<Manifest>,
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    format_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    game_version: Option<String>,
    component_client_classes: BTreeSet<String>,
}

impl ResourceBundle {
    pub fn open(root: &Path) -> io::Result<Self> {
        let path = root.join(MANIFEST);
        let file = File::open(&path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Open {}: {error}. Generate a resource bundle with wot-extract.",
                    path.display()
                ),
            )
        })?;
        let manifest: Manifest =
            serde_json::from_reader(BufReader::new(file)).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Read {}: {error}", path.display()),
                )
            })?;
        if manifest.format_version != FORMAT_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Unsupported bundle format {} at {} (expected {FORMAT_VERSION}). Regenerate with the matching wot-extract.",
                    manifest.format_version,
                    path.display()
                ),
            ));
        }
        Ok(Self {
            #[cfg(any(feature = "maps", feature = "catalog", feature = "script"))]
            root: root.join("res"),
            manifest: Arc::new(manifest),
        })
    }

    pub fn game_version(&self) -> Option<&str> {
        self.manifest.game_version.as_deref()
    }

    /// Write the manifest after the extracted files are ready.
    pub fn write_manifest(
        root: &Path,
        component_client_classes: BTreeSet<String>,
    ) -> io::Result<()> {
        Self::write_manifest_with_version(root, component_client_classes, None)
    }

    /// Include the source client's version.xml version when available.
    pub fn write_manifest_with_version(
        root: &Path,
        component_client_classes: BTreeSet<String>,
        game_version: Option<String>,
    ) -> io::Result<()> {
        let mut file = BufWriter::new(
            File::options()
                .write(true)
                .create_new(true)
                .open(root.join(MANIFEST))?,
        );
        serde_json::to_writer_pretty(
            &mut file,
            &Manifest {
                format_version: FORMAT_VERSION,
                game_version,
                component_client_classes,
            },
        )?;
        file.write_all(b"\n")?;
        file.flush()
    }
}

#[cfg(feature = "script")]
impl ResourceBundle {
    fn has_component_client_class(&self, name: &str) -> bool {
        self.manifest.component_client_classes.contains(name)
    }
}

#[cfg(any(feature = "maps", feature = "catalog", feature = "script"))]
impl ResourceBundle {
    fn read(&self, path: impl AsRef<str>) -> io::Result<File> {
        let path = path.as_ref();
        File::open(self.resolve(path)?)
            .map_err(|error| io::Error::new(error.kind(), format!("{path}: {error}")))
    }

    fn read_xml(&self, path: &str) -> io::Result<Box<pxml::Element>> {
        pxml::from_reader(BufReader::new(self.read(path)?))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{path}: {error}")))
    }

    #[cfg(any(feature = "maps", feature = "catalog"))]
    fn has_file(&self, path: &str) -> bool {
        self.resolve(path).is_ok_and(|path| path.is_file())
    }

    fn read_dir(&self, path: &str) -> io::Result<fs::ReadDir> {
        fs::read_dir(self.resolve(path)?)
    }

    fn resolve(&self, path: &str) -> io::Result<PathBuf> {
        if path.is_empty() {
            return Ok(self.root.clone());
        }
        validate_resource_path(path)?;
        Ok(self.root.join(path))
    }
}

/// Resource keys use slash-separated relative paths on every platform.
pub fn validate_resource_path(path: &str) -> io::Result<()> {
    if path.contains(['\\', ':', '\0'])
        || path
            .split('/')
            .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid resource path {path:?}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn manifest_round_trips_the_source_version_and_accepts_an_absent_version() {
        let mut publisher =
            Actor::named("Resource publisher").who_can(tempfile::tempdir().unwrap());
        publisher.attempts_to(|root| {
            ResourceBundle::write_manifest_with_version(
                root.path(),
                Default::default(),
                Some("source-version".into()),
            )
            .unwrap();
        });
        let open = |root: &tempfile::TempDir| ResourceBundle::open(root.path()).unwrap();
        assert_eq!(publisher.asks(open).game_version(), Some("source-version"));

        publisher.attempts_to(|root| {
            std::fs::write(
                root.path().join(MANIFEST),
                r#"{"format_version":1,"component_client_classes":[]}"#,
            )
            .unwrap();
        });
        assert_eq!(publisher.asks(open).game_version(), None);
    }
}
