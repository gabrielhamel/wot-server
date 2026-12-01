use std::io::{self, Read, Seek};

use wot_platform::mercury::script::{ScriptEntry, ScriptSource};

use crate::ResourceBundle;

impl ScriptSource for ResourceBundle {
    fn open(&self, path: &str) -> io::Result<impl Read + Seek> {
        self.read(path)
    }

    fn entries(&self, path: &str) -> io::Result<impl Iterator<Item = io::Result<ScriptEntry>>> {
        Ok(self.read_dir(path)?.filter_map(|entry| {
            entry
                .and_then(|entry| {
                    let kind = entry.file_type()?;
                    let Ok(name) = entry.file_name().into_string() else {
                        return Ok(None);
                    };
                    if kind.is_file() {
                        Ok(Some(ScriptEntry::File(name)))
                    } else if kind.is_dir() {
                        Ok(Some(ScriptEntry::Directory(name)))
                    } else {
                        Ok(None)
                    }
                })
                .transpose()
        }))
    }

    fn has_component_client_class(&self, name: &str) -> bool {
        ResourceBundle::has_component_client_class(self, name)
    }
}
