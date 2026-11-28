use super::*;

const MAX_CONFIG: u64 = 8 * 1024 * 1024;

pub(super) fn exclusion(path: &Path, kind: FileType) -> Option<&'static str> {
    if path == Path::new("website/public") {
        return Some("tolab-skip-site-output");
    }
    let name = path.file_name()?.to_str()?;
    if name.ends_with(".synctex") || name.ends_with(".synctex.gz") {
        return Some("tolab-skip-generated");
    }
    if path.starts_with("lean") || path.starts_with("research") {
        let build_dir = kind == FileType::Directory
            && (matches!(name, ".lake-packages" | "lake-packages" | "_lake") || path.starts_with("lean") && name == "build");
        if build_dir || ["olean", "ilean"].iter().any(|ext| extension(path, ext))
            || name.ends_with(".olean.server") || name.ends_with(".olean.private")
        {
            return Some("tolab-skip-generated");
        }
    }
    None
}

pub(super) fn keep_ignore(path: &Path, kind: FileType) -> bool {
    kind == FileType::RegularFile && path.file_name() == Some(OsStr::new(".gitignore"))
        && (path == Path::new(".gitignore")
            || ["lean", "research", "website"].iter().any(|root| path.starts_with(root)))
}

fn files<'a>(inventory: &'a Inventory, root: &Path) -> Vec<&'a Path> {
    inventory.range(root.to_owned()..)
        .take_while(|(path, _)| path.starts_with(root))
        .filter(|(_, kind)| **kind == Kind::File)
        .map(|(path, _)| path.as_path())
        .collect()
}

fn copy_tree(inventory: &Inventory, plan: &mut Plan, root: &str, dest: &str) -> Result<()> {
    let root = Path::new(root);
    let paths = files(inventory, root);
    if let Some((a, b)) = aliased_paths(&paths) {
        bail!("{}", crate::l10n::cli_format("tolab-tree-collision", &[
            ("a", format!("{a:?}")), ("b", format!("{b:?}")),
        ]));
    }
    for path in paths {
        let target = Path::new(dest).join(path.strip_prefix(root)?);
        plan.copies.insert(target, path.to_owned());
    }
    Ok(())
}

pub(super) fn select(inventory: &Inventory, plan: &mut Plan) -> Result<()> {
    copy_tree(inventory, plan, "lean", "lean")?;
    copy_tree(inventory, plan, "research", "research")?;
    copy_tree(inventory, plan, "website", "website")?;
    copy_tree(inventory, plan, "writing/_template", "templates/manuscript")?;
    for path in files(inventory, Path::new("research/_template")) {
        plan.copies.remove(path);
    }
    copy_tree(inventory, plan, "research/_template", "templates/research")?;

    let research = Path::new("research");
    for (path, kind) in inventory.range(research.to_owned()..)
        .take_while(|(path, _)| path.starts_with(research))
    {
        if *kind != Kind::Directory || path.parent() != Some(research) || path.ends_with("_template") {
            continue;
        }
        plan.projects.push((path.clone(), path.clone()));
        if ["deck.toml", "cards.toml", "harness.toml"].iter()
            .all(|name| !plan.copies.contains_key(&path.join(name)))
        {
            let mut config = toml::Table::new();
            config.insert("kind".into(), "research".into());
            config.insert("title".into(), text(Path::new(path.file_name().unwrap())).into());
            if inventory.get(&path.join("cards")) != Some(&Kind::Directory) {
                // The old layout can place card documents among its working files.
                config.insert("dirs".into(), vec!["."].into());
            }
            for name in ["structure.yaml", "structure.yml"] {
                if plan.copies.contains_key(&path.join(name)) {
                    config.insert("structure".into(), name.into());
                    break;
                }
            }
            plan.generated.insert(path.join("deck.toml"), toml::to_string(&config)?);
        }
    }

    if plan.copies.contains_key(Path::new("website/generator/Cargo.toml")) {
        for (path, contents) in [
            ("website/recipes.server.toml", include_str!("website-recipes.toml")),
            ("website/scripts/fuzukue-local.sh", include_str!("website-local.sh")),
        ] {
            if plan.copies.keys().any(|copy| name_key(text(copy)) == name_key(path)) {
                bail!("{}", crate::l10n::cli_format("tolab-site-recipe-collision", &[("path", format!("{path:?}"))]));
            }
            plan.generated.insert(path.into(), contents.into());
        }
    }
    Ok(())
}

pub(super) fn read_config(source: &OwnedFd, path: &Path) -> Result<Option<String>> {
    let mut input = String::new();
    let read = regular_file(source, path)?.take(MAX_CONFIG + 1).read_to_string(&mut input);
    match read {
        Ok(_) if input.len() as u64 <= MAX_CONFIG => Ok(Some(input)),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn warn_lean(plan: &mut Plan, path: &Path, reason: &'static str) {
    plan.warnings.push(LocalizedMessage::new(reason, [("path", format!("{path:?}"))]));
}

pub(super) fn configure_lean(
    source: &OwnedFd, inventory: &Inventory, plan: &mut Plan, config: &mut String,
) -> Result<()> {
    let locks = read_locks(source, plan)?;
    let lakefiles: Vec<_> = plan.copies.keys().filter(|path| {
        (path.starts_with("lean") || path.starts_with("research"))
            && (path.ends_with("lakefile.toml") || path.ends_with("lakefile.lean"))
    }).cloned().collect();
    let mut packages = BTreeMap::<String, BTreeSet<PathBuf>>::new();
    for lakefile in lakefiles {
        let package = lakefile.parent().unwrap();
        if lakefile.ends_with("lakefile.lean") {
            // Lake code is executable configuration. Use root module names without evaluating it.
            if !plan.copies.contains_key(&package.join("lakefile.toml")) {
                for module in files(inventory, package).into_iter().filter(|path| {
                    path.parent() == Some(package) && extension(path, "lean") && !path.ends_with("lakefile.lean")
                }) {
                    packages.entry(stem(module).to_owned()).or_default().insert(package.to_owned());
                }
            }
            continue;
        }
        let Some(mut lake) = read_config(source, &lakefile)?.and_then(|input| input.parse::<toml::Table>().ok()) else {
            warn_lean(plan, &lakefile, "tolab-lean-config");
            continue;
        };
        if let Some(libs) = lake.get("lean_lib").and_then(toml::Value::as_array) {
            for lib in libs {
                if let Some(name) = lib.get("name").and_then(toml::Value::as_str) {
                    packages.entry(name.to_owned()).or_default().insert(package.to_owned());
                }
            }
        }
        repair_lakefile(plan, &locks, &lakefile, &mut lake)?;
    }
    for (lock, data) in &locks {
        repair_lock(plan, &locks, lock, data)?;
    }
    let mut mappings = toml::Table::new();
    for (name, mut paths) in packages {
        let conventional = Path::new("lean").join(&name);
        if paths.contains(&conventional) {
            continue;
        }
        // Keep historical copies inside research from shadowing a workspace Lean package.
        if paths.iter().any(|path| path.starts_with("lean")) {
            paths.retain(|path| path.starts_with("lean"));
        }
        if paths.len() == 1 {
            let path = paths.into_iter().next().unwrap();
            mappings.insert(name, text(&path).into());
        } else {
            for path in paths {
                warn_lean(plan, &path, "tolab-lean-module-collision");
            }
        }
    }
    if !mappings.is_empty() {
        config.push_str("\n[lean.packages]\n");
        config.push_str(&toml::to_string(&mappings)?);
    }
    Ok(())
}

fn has_local_package(plan: &Plan, package: &Path, relative: &str) -> bool {
    selection::local_path(package, Path::new(relative)).is_some_and(|target| {
        ["lakefile.toml", "lakefile.lean"].iter().any(|name| {
            let path = target.join(name);
            plan.copies.contains_key(&path) || plan.generated.contains_key(&path)
        })
    })
}

type Locks = BTreeMap<PathBuf, serde_json::Value>;

fn read_locks(source: &OwnedFd, plan: &mut Plan) -> Result<Locks> {
    let paths: Vec<_> = plan.copies.keys().filter(|path| {
        (path.starts_with("lean") || path.starts_with("research")) && path.ends_with("lake-manifest.json")
    }).cloned().collect();
    let mut locks = BTreeMap::new();
    for path in paths {
        let data = read_config(source, &path)?.and_then(|input| serde_json::from_str(&input).ok());
        if let Some(data) = data {
            locks.insert(path, data);
        } else {
            warn_lean(plan, &path, "tolab-lean-config");
        }
    }
    Ok(locks)
}

fn pinned_dependency<'a>(
    locks: &'a Locks, package: &Path, path: &str, name: &str,
) -> Option<&'a serde_json::Value> {
    let target = selection::local_path(package, Path::new(path))?;
    let cache = target.parent()?;
    if target.file_name()?.to_str()? != name || !cache.ends_with(".lake/packages") {
        return None;
    }
    let owner = cache.parent()?.parent()?;
    locks.get(&owner.join("lake-manifest.json"))?["packages"].as_array()?.iter().find(|dep| {
        dep["type"] == "git" && dep["name"] == name && dep["subDir"].is_null()
            && dep["url"].as_str().is_some_and(|url| !url.is_empty())
            && dep["rev"].as_str().is_some_and(|rev| rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

fn repair_lakefile(plan: &mut Plan, locks: &Locks, file: &Path, lake: &mut toml::Table) -> Result<()> {
    let Some(deps) = lake.get_mut("require").and_then(toml::Value::as_array_mut) else { return Ok(()) };
    let package = file.parent().unwrap();
    let mut changed = false;
    let mut missing = false;
    for dep in deps.iter_mut().filter_map(toml::Value::as_table_mut) {
        let Some(path) = dep.get("path").and_then(toml::Value::as_str) else { continue };
        if has_local_package(plan, package, path) {
            continue;
        }
        let exact_pin = dep.get("name").and_then(toml::Value::as_str)
            .and_then(|name| pinned_dependency(locks, package, path, name));
        if let Some(pin) = exact_pin {
            dep.remove("path");
            dep.insert("git".into(), pin["url"].as_str().unwrap().into());
            dep.insert("rev".into(), pin["rev"].as_str().unwrap().into());
            changed = true;
        } else {
            missing = true;
        }
    }
    if changed {
        replace_lake_config(plan, file, toml::to_string(lake)?);
    }
    if missing {
        warn_lean(plan, file, "tolab-lean-dependency");
    }
    Ok(())
}

fn repair_lock(plan: &mut Plan, locks: &Locks, file: &Path, data: &serde_json::Value) -> Result<()> {
    let mut data = data.clone();
    let Some(deps) = data.get_mut("packages").and_then(serde_json::Value::as_array_mut) else { return Ok(()) };
    let package = file.parent().unwrap();
    let mut changed = false;
    let mut missing = false;
    for dep in deps.iter_mut().filter(|dep| dep["type"] == "path") {
        let Some(path) = dep["dir"].as_str() else { continue };
        if has_local_package(plan, package, path) {
            continue;
        }
        let exact_pin = dep["name"].as_str().and_then(|name| pinned_dependency(locks, package, path, name));
        if let Some(pin) = exact_pin {
            let inherited = dep["inherited"].clone();
            *dep = pin.clone();
            dep["inherited"] = inherited;
            dep["inputRev"] = dep["rev"].clone();
            changed = true;
        } else {
            missing = true;
        }
    }
    if changed {
        replace_lake_config(plan, file, serde_json::to_string_pretty(&data)? + "\n");
    }
    if missing {
        warn_lean(plan, file, "tolab-lean-dependency");
    }
    Ok(())
}

fn replace_lake_config(plan: &mut Plan, file: &Path, content: String) {
    let name = file.file_name().unwrap().to_str().unwrap();
    let archive = (0..).map(|i| {
        let archive = if i == 0 { format!("legacy-{name}") } else { format!("legacy-{i}-{name}") };
        file.with_file_name(archive)
    }).find(|path| !plan.copies.contains_key(path) && !plan.generated.contains_key(path)).unwrap();
    let original = plan.copies.remove(file).unwrap();
    plan.copies.insert(archive, original);
    plan.generated.insert(file.to_owned(), content);
    warn_lean(plan, file, "tolab-lean-cache-pin");
}

pub(super) fn link_research(source: &OwnedFd, inventory: &Inventory, plan: &mut Plan) -> Result<()> {
    let research = Path::new("research");
    let projects: BTreeMap<_, _> = plan.projects.iter().map(|(old, new)| (old.as_path(), new.as_path())).collect();
    let mut links = BTreeMap::<PathBuf, BTreeSet<PathBuf>>::new();
    let targets = regex::Regex::new(r"\]\(([^\s)]+)\)").unwrap();
    for path in files(inventory, research).into_iter().filter(|path| {
        path.parent() == Some(research) && extension(path, "md") && stem(path).starts_with("migration-")
    }) {
        let Some(input) = read_config(source, path)? else { continue };
        // Migration tables are historical records. Import only the explicit relative
        // paths in associations where the row identifies one research deck.
        for row in input.lines().filter(|line| line.trim_start().starts_with('|')) {
            let mut decks = BTreeSet::new();
            let mut papers = BTreeSet::new();
            for capture in targets.captures_iter(row) {
                let Some(target) = selection::local_path(research, Path::new(&capture[1])) else { continue };
                let Some(project) = target.ancestors().find_map(|path| projects.get(path).copied()) else { continue };
                if project.starts_with(research) && project.components().count() == 2 {
                    decks.insert(project);
                } else if project.starts_with("papers") && project.components().count() == 2 {
                    papers.insert(project);
                }
            }
            if decks.len() == 1 && !papers.is_empty() {
                let deck = decks.into_iter().next().unwrap();
                for paper in papers {
                    links.entry(deck.to_owned()).or_default()
                        .insert(fuzukue_cards::workspace_paths::relative(deck, paper)?);
                }
            }
        }
    }
    for (deck, papers) in links {
        let Some(config) = plan.generated.get_mut(&deck.join("deck.toml")) else { continue };
        let mut table: toml::Table = config.parse()?;
        let existing = table.entry("papers").or_insert_with(|| Vec::<toml::Value>::new().into());
        if let Some(existing) = existing.as_array_mut() {
            for paper in papers {
                let value = text(&paper).into();
                if !existing.contains(&value) {
                    existing.push(value);
                }
            }
        }
        *config = toml::to_string(&table)?;
    }
    Ok(())
}
