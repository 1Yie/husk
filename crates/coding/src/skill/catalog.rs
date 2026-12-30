//! One catalog for the composer, session prompt and agent. Disk manifests
//! always win over bundled instructions and are read fresh at invocation.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use agent_skills::{
    loader::{self, LoadedSkill, SkillArguments},
    prompt,
    scanner::{self, SkillMetadata},
};

struct Builtin {
    tool: &'static str,
    source: &'static str,
    meta: SkillMetadata,
    body: String,
}

static BUILTINS: LazyLock<[Builtin; 2]> = LazyLock::new(|| {
    [
        (
            "computer",
            include_str!("../../skills/computer-control/SKILL.md"),
        ),
        (
            "browser_snapshot",
            include_str!("../../skills/browser-control/SKILL.md"),
        ),
    ]
    .map(|(tool, source)| {
        let parsed = scanner::parse_manifest(source);
        Builtin {
            tool,
            source,
            meta: SkillMetadata {
                name: parsed.name.expect("bundled skill name"),
                description: parsed.description.expect("bundled skill description"),
                // The scanner always supplies a real manifest path. An empty
                // path identifies an in-memory source, never a file to open.
                path: PathBuf::new(),
                global: true,
                arguments: parsed.arguments,
            },
            body: parsed.body,
        }
    })
});

fn builtin(meta: &SkillMetadata) -> Option<&'static Builtin> {
    if !meta.path.as_os_str().is_empty() {
        return None;
    }
    BUILTINS.iter().find(|b| b.meta.name == meta.name)
}

pub fn builtin_tool(meta: &SkillMetadata) -> Option<&'static str> {
    builtin(meta).map(|b| b.tool)
}

pub(super) fn builtin_tools() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().map(|b| b.tool)
}

/// Only bundled instructions are trusted for the live system message.
/// Named user invocations still resolve disk overrides through Catalog.
pub fn computer_instructions() -> &'static str {
    instructions("computer")
}

pub fn browser_instructions() -> &'static str {
    instructions("browser_snapshot")
}

fn instructions(tool: &str) -> &'static str {
    &BUILTINS
        .iter()
        .find(|b| b.tool == tool)
        .expect("bundled device skill")
        .body
}

pub fn builtin_source(meta: &SkillMetadata) -> Option<&'static str> {
    builtin(meta).map(|b| b.source)
}

fn line(meta: &SkillMetadata, limit: usize) -> String {
    let line = prompt::line(meta, limit);
    if builtin(meta).is_some() {
        line.replacen("(global", "(built-in", 1)
    } else {
        line
    }
}

pub fn catalog_line(meta: &SkillMetadata) -> String {
    line(meta, usize::MAX)
}

pub struct Catalog {
    root: PathBuf,
}

impl Catalog {
    pub fn new(root: &Path) -> Self {
        Self { root: root.into() }
    }

    pub fn list(&self) -> Vec<SkillMetadata> {
        merge(scanner::scan_all_skills(&self.root))
    }

    pub fn load(&self, name: &str, arguments: Option<&str>) -> Result<LoadedSkill, String> {
        load_from(self.list().into_iter(), name, arguments)
    }

    pub fn catalog_listing(&self) -> String {
        let skills = self.list();
        let lines: Vec<_> = skills.iter().map(|s| line(s, prompt::DESC_CHARS)).collect();
        format!(
            "{} skills — `/name` or `$name` to invoke, `skill {{\"name\": …}}` to load:\n- {}",
            skills.len(),
            lines.join("\n- ")
        )
    }
}

pub(super) fn merge(mut installed: Vec<SkillMetadata>) -> Vec<SkillMetadata> {
    // The scanner sorts by name across both scopes. Preserve workspace
    // precedence even for case variants, matching the loader's lookup.
    installed.sort_by_key(|s| s.global);
    let mut seen = HashSet::new();
    installed.retain(|s| seen.insert(s.name.to_ascii_lowercase()));
    for b in BUILTINS.iter() {
        if seen.insert(b.meta.name.to_ascii_lowercase()) {
            installed.push(b.meta.clone());
        }
    }
    installed
}

pub(super) fn load_from(
    mut skills: impl Iterator<Item = SkillMetadata>,
    name: &str,
    arguments: Option<&str>,
) -> Result<LoadedSkill, String> {
    let name = name.trim();
    let Some(meta) = skills.find(|s| s.name.eq_ignore_ascii_case(name)) else {
        return Err(format!(
            "Unknown or unavailable skill `{name}`. Check `skill` with list=true and use only an exact name returned there. If none matches, continue without a skill."
        ));
    };
    let Some(b) = builtin(&meta) else {
        return loader::load(&meta, arguments).map_err(|err| err.to_string());
    };
    let arguments = arguments
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| SkillArguments::from_text_for(text, &meta.arguments));
    Ok(LoadedSkill {
        name: meta.name,
        description: meta.description,
        path: meta.path,
        global: meta.global,
        declared: meta.arguments,
        body: b.body.clone(),
        arguments,
    })
}
