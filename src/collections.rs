//! Named sets of models for the object browser, kept in one text file.
use std::path::PathBuf;

pub const FAVORITES: &str = "Favorites";

#[derive(Clone, PartialEq, Debug)]
pub struct Collection {
    pub name: String,
    pub models: Vec<String>,
}

#[derive(Default)]
pub struct Collections {
    list: Option<Vec<Collection>>,
}

fn file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("ParaWorldEditor").join("collections.txt"))
}

/// One line per model, `name<TAB>path`; an empty path keeps an empty set.
fn parse(text: &str) -> Vec<Collection> {
    let mut list = vec![Collection { name: FAVORITES.into(), models: Vec::new() }];
    for line in text.lines() {
        let Some((name, path)) = line.split_once('\t') else { continue };
        let at = list.iter().position(|c| c.name == name).unwrap_or_else(|| {
            list.push(Collection { name: name.into(), models: Vec::new() });
            list.len() - 1
        });
        if !path.is_empty() && !list[at].models.iter().any(|m| m == path) {
            list[at].models.push(path.into());
        }
    }
    list
}

fn text(list: &[Collection]) -> String {
    list.iter().map(|c| {
        if c.models.is_empty() { return format!("{}\t\n", c.name); }
        c.models.iter().map(|m| format!("{}\t{m}\n", c.name)).collect()
    }).collect()
}

impl Collections {
    fn list_mut(&mut self) -> &mut Vec<Collection> {
        self.list.get_or_insert_with(|| parse(&file()
            .and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default()))
    }

    pub fn all(&mut self) -> &[Collection] { self.list_mut() }

    pub fn models(&mut self, name: &str) -> &[String] {
        self.list_mut().iter().find(|c| c.name == name).map_or(&[], |c| c.models.as_slice())
    }

    fn save(&mut self) -> Result<(), String> {
        let file = file().ok_or("No settings folder")?;
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(file, text(self.list_mut())).map_err(|e| e.to_string())
    }

    /// Returns false for an empty or taken name.
    pub fn create(&mut self, name: &str) -> Result<bool, String> {
        let name = name.replace(['\t', '\n', '\r'], " ").trim().to_string();
        let list = self.list_mut();
        if name.is_empty() || list.iter().any(|c| c.name.eq_ignore_ascii_case(&name)) { return Ok(false); }
        list.push(Collection { name, models: Vec::new() });
        self.save().map(|_| true)
    }

    /// Favorites stays; every other set can go.
    pub fn delete(&mut self, name: &str) -> Result<(), String> {
        self.list_mut().retain(|c| c.name == FAVORITES || c.name != name);
        self.save()
    }

    pub fn add(&mut self, name: &str, model: &str) -> Result<(), String> {
        if let Some(c) = self.list_mut().iter_mut().find(|c| c.name == name)
            && !c.models.iter().any(|m| m == model) {
            c.models.push(model.into());
        }
        self.save()
    }

    pub fn remove(&mut self, name: &str, model: &str) -> Result<(), String> {
        if let Some(c) = self.list_mut().iter_mut().find(|c| c.name == name) {
            c.models.retain(|m| m != model);
        }
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collections_survive_the_text_file() {
        let list = parse("Trees\tart/a.m3\nTrees\tart/b.m3\nEmpty\t\n");
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, FAVORITES);
        assert_eq!(list[1].models.len(), 2);
        assert_eq!(parse(&text(&list)), list);
    }
}
