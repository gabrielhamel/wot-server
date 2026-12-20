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
    game_version: String,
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
        if manifest.game_version.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Empty game_version in {}", path.display()),
            ));
        }
        Ok(Self {
            #[cfg(any(feature = "maps", feature = "catalog", feature = "script"))]
            root: root.join("res"),
            manifest: Arc::new(manifest),
        })
    }

    pub fn game_version(&self) -> &str {
        &self.manifest.game_version
    }

    /// Write the manifest after the extracted files are ready.
    pub fn write_manifest(
        root: &Path,
        component_client_classes: BTreeSet<String>,
        game_version: String,
    ) -> io::Result<()> {
        if game_version.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A game version is required to write a resource manifest",
            ));
        }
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
    fn manifest_requires_a_nonempty_source_version() {
        let mut publisher =
            Actor::named("Resource publisher").who_can(tempfile::tempdir().unwrap());
        publisher.attempts_to(|root| {
            assert!(
                ResourceBundle::write_manifest(root.path(), Default::default(), " ".into())
                    .is_err()
            );
            ResourceBundle::write_manifest(
                root.path(),
                Default::default(),
                "source-version".into(),
            )
            .unwrap();
        });
        let open = |root: &tempfile::TempDir| ResourceBundle::open(root.path());
        assert_eq!(
            publisher.asks(open).unwrap().game_version(),
            "source-version"
        );
        for manifest in [
            r#"{"format_version":1,"component_client_classes":[]}"#,
            r#"{"format_version":1,"game_version":" ","component_client_classes":[]}"#,
        ] {
            publisher
                .attempts_to(|root| std::fs::write(root.path().join(MANIFEST), manifest).unwrap());
            assert!(
                matches!(publisher.asks(open), Err(error) if error.kind() == io::ErrorKind::InvalidData)
            );
        }
    }
}
