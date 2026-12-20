mod config;
mod foldersync;
mod server;
mod software;
mod ui;
mod file_utils;
mod backup;

use std::{fs, io, process, path::PathBuf};
use std::time::Instant;
use anyhow::Result;
use colored::Colorize;
use config::{Config, ServerEntry};
use dialoguer::{Select, Confirm, Input};
use software::{Software, SoftwareManager};
use foldersync::{FolderLinks, LinkMode};
use file_utils::open_folder;

#[tokio::main]
async fn main() -> Result<()> {
    if !io::IsTerminal::is_terminal(&io::stdin()) { process::exit(1); }

    let mut config = Config::load()?;

    fs::create_dir_all(config.software_dir())?;
    fs::create_dir_all(config.servers_dir())?;

    loop {
        match main_menu(&mut config).await {
            Ok(true) => {}

            Ok(false) => break,

            Err(e) => {
                ui::err(&e.to_string());
                ui::pause("Press Enter to continue...");
            }
        }
    }

    Ok(())
}

async fn main_menu(config: &mut Config) -> Result<bool> {
    ui::banner();
    ui::title("Platform");

    let mut items: Vec<String> = config.servers.iter().map(|it| {
        format!("• {} {} {}", it.name.bright_green().bold(), format!("[{}]", it.software.as_str()).bright_cyan(), it.mc_version.dimmed())
    }).collect();

    let act = items.len();

    items.push("Add server".into());
    items.push("Folder Sync".into());
    items.push("Global Settings".into());
    items.push("Quit".into());

    match ui::menu("Select a server or action", &items, 0)? {
        i if i < act => server_menu(config, i).await?, // server entries!
        i if i == act => add_server_menu(config).await?,
        i if i == act + 1 => folder_sync_menu(config)?,
        i if i == act + 2 => global_settings(config)?,
        _ => {
            print!("\x1b[1A\x1b[2K\r");
            println!("Bye bye!");

            return Ok(false);
        }
    }

    Ok(true)
}

async fn server_menu(config: &mut Config, index: usize) -> Result<()> {
    loop {
        ui::banner();

        let server = &config.servers[index];

        println!(" {} {}", "Server:".dimmed(), server.name.bold().bright_white());
        println!(" {} {}", "Software:".dimmed(), server.software.as_str().bright_cyan());
        println!(" {} {}", "Version:".dimmed(), server.mc_version.bright_cyan());
        println!();

        match ui::menu("Actions", &["Start", "Software Menu", "Open folder", "Backups", "Edit settings", "Remove", "Back"], 0)? {
            0 => start_server(index).await?,
            1 => software_menu(config, index).await?,
            2 => open_folder(&config.servers[index].path.to_string_lossy()),
            3 => backup_menu(config, index)?,
            4 => server_settings(config, index)?,
            5 => {
                if remove_server(config, index)? {
                    return Ok(());
                }
            }
            _ => return Ok(())
        }
    }
}

async fn start_server(index: usize) -> Result<()> {
    let mut config = Config::load()?;
    let entry = config.servers[index].clone();
    let software = entry.software;
    let manager = SoftwareManager::new();

    let jar_path = if software == Software::Custom {
        server::get_custom_jar(&entry.path)?
    } else if let Some(ref jar_name) = entry.jar_name {
        manager.software_dir.join(software.as_str().to_lowercase()).join(jar_name)
    } else {
        println!();

        ui::info("Verifying jar...");

        match manager.ensure_jar(software, &entry.mc_version).await {
            Ok((path, jar_name)) => {
                config.servers[index].jar_name = Some(jar_name);
                config.save()?;

                path
            }

            Err(e) => {
                ui::err(&e.to_string());
                ui::pause("Press Enter...");

                return Ok(());
            }
        }
    };

    if software.is_installer() { server::set_serverstarter(manager.use_serverstarter().await?); }

    let servers = config.servers.clone();

    for group in config.folder_syncs.iter().filter(|it| it.servers.contains(&entry.id)) { // sync folder groups
        match foldersync::sync(group, &servers, &config) {
            Ok(r) => ui::ok(&format!("Synced {}! {r}", group.name)),
            Err(e) => ui::warn(&format!("Failed sync {}: {e}", group.name))
        }
    }

    ui::title(&format!("Platform: Running {}", config.servers[index].name));
    server::run_server(&mut config.servers[index], &jar_path)?;
    config.save()?;

    for group in config.folder_syncs.iter().filter(|it| it.servers.contains(&entry.id)) {
        match foldersync::unsync(group, &servers, &config) {
            Ok(n) => ui::ok(&format!("Unsynced {}! {n} link(s) removed", group.name)),
            Err(e) => ui::warn(&format!("Failed unsync {}: {e}", group.name))
        }
    }

    ui::title("Platform");

    Ok(())
}

async fn software_menu(config: &mut Config, index: usize) -> Result<()> {
    let soft_manager = SoftwareManager::new();

    loop {
        ui::banner();

        println!("{}", "Software Menu".bold().bright_magenta());
        println!("{}", "Change software and/or version for this server.".dimmed());
        println!();

        let (current_software, current_version, current_jar) = {
            let entry = &config.servers[index];

            (entry.software, entry.mc_version.clone(), entry.jar_name.clone())
        };

        println!(" {} {} {} {}", "Current:".dimmed(), current_software.as_str().bright_green(), current_version.bright_cyan(), current_jar.as_deref().unwrap_or("???").white().italic());
        println!();

        match ui::menu("Actions", &["Check for update", "Change software/version", "Back"], 0)? {
            0 => {
                if !current_software.auto_download() {
                    ui::warn("Custom software: Auto updates are not supported.");
                    ui::pause("Press Enter...");

                    continue;
                }

                ui::info(&format!("Checking {} {} for updates...", current_software.as_str(), current_version));

                match soft_manager.check_update(current_software, &current_version, current_jar.as_deref()).await? {
                    None => {
                        ui::ok("Already up to date.");
                        ui::pause("Press Enter...");
                    }

                    Some((current, latest)) => {
                        if let Some(c) = current { ui::info(&format!("Current: {c}")); }

                        ui::info(&format!("Latest: {}", latest.bold()));

                        if Confirm::new().with_prompt("Download update?").default(true).interact()? {
                            match soft_manager.ensure_jar(current_software, &current_version).await {
                                Ok((_, name)) => {
                                    let changed = current_jar.as_deref() != Some(name.as_str());

                                    config.servers[index].jar_name = Some(name);
                                    config.save()?;

                                    if changed { ui::ok("Updated."); } else { ui::info("Nothing changed."); }
                                }

                                Err(e) => ui::err(&e.to_string())
                            }
                        }

                        ui::pause("Press Enter...");
                    }
                }
            }

            1 => { // OH MY AAAAAAAAAAAAAAAAAAAAAAAA
                let Some((target_software, target_version)) = select_software(config, &soft_manager).await?
                else {
                    continue;
                };

                if target_software != current_software { ui::warn("This will change software! May require some reconfiguration."); }
                if target_version != current_version { ui::warn("This will change version!"); }

                if Confirm::new().with_prompt("Proceed?").default(false).interact()? {
                    let jar_name = if target_software == Software::Custom {
                        None
                    } else {
                        match soft_manager.ensure_jar(target_software, &target_version).await {
                            Ok((_, name)) => Some(name),

                            Err(e) => {
                                ui::err(&e.to_string());
                                ui::pause("Press Enter...");

                                continue;
                            }
                        }
                    };

                    let changed = target_software != current_software || target_version != current_version || current_jar != jar_name;

                    config.servers[index].software = target_software;
                    config.servers[index].mc_version = target_version;
                    config.servers[index].jar_name = jar_name;
                    config.servers[index].installed = false;
                    config.save()?;

                    if changed {
                        ui::ok("Changed.");
                    } else {
                        ui::info("Nothing changed.");
                    }

                    ui::pause("Press Enter...");
                }
            }

            _ => return Ok(())
        }
    }
}

fn server_settings(config: &mut Config, index: usize) -> Result<()> {
    let mut selected = 0;

    loop {
        ui::banner();

        println!("{}", "Server Settings".bold().bright_magenta());
        println!("{}", "Options that apply only to this server.".dimmed());
        println!();

        let entry = &config.servers[index];

        let ram = format!("RAM: {}", format!("{} MB", entry.ram_mb).bright_cyan().to_string());

        let extra_args = format!("Extra JVM args: {}",
            if entry.extra_jvm_args.is_empty() {
                "(not set)".dimmed().to_string()
            } else {
                entry.extra_jvm_args.join(" ").bright_cyan().to_string()
            }
        );

        let java_path = format!("Java path: {}",
            match entry.java_path.as_deref() {
                Some(path) if !path.trim().is_empty() => path.bright_cyan().to_string(),

                _ => "(Default)".dimmed().to_string()
            }
        );

        let select = Select::new().with_prompt("Settings").items(&[ram, extra_args, java_path, "Back".into()]).default(selected).interact()?;

        selected = select;

        match select {
            0 => {
                let current = config.servers[index].ram_mb.to_string();
                let ram = Input::<String>::new().with_prompt("RAM (MB)").default(current).interact_text()?;

                match ram.trim().parse::<u32>() {
                    Ok(value) => {
                        config.servers[index].ram_mb = value;
                        config.save()?;

                        ui::ok("RAM updated!");
                    }

                    Err(_) => ui::warn("Invalid value, keeping the previous setting.")
                }

                ui::pause("Press Enter...");
            }

            1 => {
                let current = config.servers[index].extra_jvm_args.join(" ");
                let args = Input::<String>::new().with_prompt("Extra JVM args").allow_empty(true).with_initial_text(current).interact_text()?;

                config.servers[index].extra_jvm_args = args.split_whitespace().map(String::from).collect();
                config.save()?;

                ui::ok("Extra JVM args updated!");
                ui::pause("Press Enter...");
            }

            2 => {
                let current = config.servers[index].java_path.clone().unwrap_or_default();
                let java = Input::<String>::new().with_prompt("Java path").allow_empty(true).with_initial_text(current).interact_text()?;
                let trimmed = java.trim();

                config.servers[index].java_path = if trimmed.is_empty() { None } else { Some(trimmed.to_string()) };

                config.save()?;

                ui::ok("Java path updated!");
                ui::pause("Press Enter...");
            }

            _ => return Ok(())
        }
    }
}

fn remove_server(config: &mut Config, index: usize) -> Result<bool> {
    let name = config.servers[index].name.clone();
    let warn = if config.app.remove_deletion { "This action cannot be undone!" } else { "Files won't be deleted." };

    if Confirm::new().with_prompt(format!("Remove \"{name}\"? {warn}")).default(false).interact()? {
        file_utils::remove_path(&config.servers[index].path)?;

        config.servers.remove(index);
        config.save()?;

        ui::ok(&format!("\"{name}\" removed."));
        ui::pause("Press Enter...");

        return Ok(true);
    }

    Ok(false)
}

async fn add_server_menu(config: &mut Config) -> Result<()> {
    ui::banner();

    let action = ui::menu("Actions", &["Create a new one", "Import existing folder", "Back"], 0)?;

    if action == 2 { return Ok(()); }
    let is_new = action == 0;

    let manager = SoftwareManager::new();
    let name: String = Input::new().with_prompt("Server name").interact_text()?;
    let id = slugify(&name);

    let Some((software, mc_version)) = select_software(config, &manager).await?
    else {
        return Ok(());
    };

    let ram_mb: u32 = 2048;

    let server_path = if is_new {
        let p = config.servers_dir().join(&id);

        fs::create_dir_all(&p)?;

        p
    } else {
        let raw: String = Input::new().with_prompt("Path to server folder").interact_text()?;
        let p = PathBuf::from(raw.trim());

        if !p.exists() {
            ui::err("Path not found.");
            ui::pause("Press Enter...");

            return Ok(());
        }

        p
    };

    let jar_name = if software == Software::Custom {
        None
    } else {
        let (_, name) = manager.ensure_jar(software, &mc_version).await?;

        Some(name)
    };

    config.servers.push(ServerEntry {
        id,
        name: name.clone(),
        path: server_path,
        software,
        mc_version,
        ram_mb,
        extra_jvm_args: vec![],
        jar_name,
        java_path: None,
        installed: false,
    });

    config.save()?;

    ui::ok(&format!("\"{name}\" added!"));
    ui::pause("Press Enter...");

    Ok(())
}

fn folder_sync_menu(config: &mut Config) -> Result<()> {
    loop {
        ui::banner();

        println!("{}", "Folder Groups".bold().bright_magenta());
        println!("{}\n", "Collections of folders/files that can be shared across servers.".dimmed());

        let mut items: Vec<String> = config.folder_syncs.iter().map(|l| {
            format!("• {}", l.name.bright_green().bold())
        }).collect();

        let act = items.len();

        items.push("Create a new one".into());
        items.push("Back".into());

        match ui::menu("Groups", &items, 0)? {
            i if i < act => link_action_menu(config, i)?, // entries!
            i if i == act => create_link_menu(config)?,
            _ => return Ok(())
        }
    }
}

fn link_action_menu(config: &mut Config, index: usize) -> Result<()> {
    loop {
        ui::banner();

        let link = config.folder_syncs[index].clone();

        println!("  {} {}", "Group:".dimmed(), link.name.bold().bright_magenta());
        println!("  {} {}", "Mode:".dimmed(), link.mode);
        println!("  {}", "Servers:".dimmed());

        let subscribed: Vec<String> = config.servers.iter().filter(|it| link.servers.contains(&it.id)).map(|it| format!("    ⯁ {}", it.name)).collect();

        if subscribed.is_empty() {
            println!("    None");
        } else {
            for s in &subscribed {
                println!("{s}");
            }
        }

        println!();

        match ui::menu("Actions", &["Open group folder", "Edit toggled servers", "Delete group", "Back"], 0)? {
            0 => open_folder(&config.foldersync_dir(&config.folder_syncs[index]).to_string_lossy().into_owned()),

            1 => {
                let labels: Vec<String> = config.servers.iter().map(|it| it.name.clone()).collect();
                let current_ids = config.folder_syncs[index].servers.clone();
                let defaults: Vec<bool> = config.servers.iter().map(|it| current_ids.contains(&it.id)).collect();
                let sel = dialoguer::MultiSelect::new().with_prompt("Toggled servers (space to toggle)").items(&labels).defaults(&defaults).interact()?;

                config.folder_syncs[index].servers = sel.into_iter().map(|it| config.servers[it].id.clone()).collect();
                config.save()?;

                ui::ok("Subscriptions updated.");
                ui::pause("Press Enter...");
            }

            2 => {
                let warn = if config.app.remove_deletion { "This action cannot be undone!" } else { "Files won't be deleted." };

                if Confirm::new().with_prompt(format!("Delete group? {warn}")).default(false).interact()? {
                    if config.app.remove_deletion {
                        file_utils::remove_path(&config.foldersync_dir(&config.folder_syncs[index]))?;
                    }

                    config.folder_syncs.remove(index);
                    config.save()?;

                    ui::ok("Deleted.");
                    ui::pause("Press Enter...");

                    return Ok(());
                }
            }

            _ => return Ok(())
        }
    }
}

fn create_link_menu(config: &mut Config) -> Result<()> {
    ui::banner();

    println!("  {}", "New Folder group".bold().bright_magenta());
    println!("  {}", "Server files with the same name are never overwritten.".dimmed());
    println!();

    let name: String = Input::new().with_prompt("Group name").interact_text()?;
    let labels: Vec<String> = config.servers.iter().map(|it| it.name.clone()).collect();
    let sel = dialoguer::MultiSelect::new().with_prompt("Toggle for servers [SPACE to toggle, ENTER to confirm]").items(&labels).interact()?;
    let server_ids: Vec<String> = sel.into_iter().map(|it| config.servers[it].id.clone()).collect();

    let mode_sel = ui::menu("Sync mode", &["Symlink (recommended)", "Copy"], 0)?;
    let mode = if mode_sel == 0 { LinkMode::Symlink } else { LinkMode::Copy };

    let link = FolderLinks {
        name: name.clone(),
        servers: server_ids,
        mode
    };

    let group_dir = config.foldersync_dir(&link);

    fs::create_dir_all(&group_dir)?;
    ui::ok(&format!("Group folder created: {}", group_dir.display()));

    open_folder(&group_dir.to_string_lossy());

    config.folder_syncs.push(link);
    config.save()?;

    ui::info("Drop folders and/or files into the group folder!");
    ui::pause("Press Enter...");

    Ok(())
}

fn global_settings(config: &mut Config) -> Result<()> {
    let mut selected = 0;

    loop {
        ui::banner();

        println!("{}", "Global Settings".bold().bright_magenta());
        println!("{}", "Options that apply globally to the app and all servers.".dimmed());
        println!();

        let java_path = format!("Java path: {}",
            if config.app.java_path.trim().is_empty() {
                "(not set)".dimmed().to_string()
            } else {
                config.app.java_path.bright_cyan().to_string()
            }
        );

        let fancier_logs = format!("Fancier logs: {}", ui::toggleable(config.app.cleaner_log));
        let remove_deletion = format!("Remove deletion: {}", ui::toggleable(config.app.remove_deletion));
        let unstable_ware = format!("Unstable Minecraft/software versions: {}", ui::toggleable(config.app.unstable_ware));
        let move_data = format!("Realocate data folder: {}", config.app.data_dir.to_string_lossy().bright_cyan());

        let select = Select::new().with_prompt("Settings").items(&[java_path, fancier_logs, remove_deletion, unstable_ware, move_data, "Clear software cache".into(), "Open main folder".into(), "Open config folder".into(), "Back".into()]).default(selected).interact()?;

        selected = select;

        match select {
            0 => {
                config.app.java_path = dialoguer::Input::new().with_prompt("Java path").default(config.app.java_path.clone()).interact_text()?.trim().to_string();
                config.save()?;

                ui::pause(format!("{}\nPress Enter...", " Java path updated. ".on_yellow().black().dimmed().bold()));
            }

            1 => {
                config.app.cleaner_log = !config.app.cleaner_log;
                config.save()?;
            }

            2 => {
                config.app.remove_deletion = !config.app.remove_deletion;
                config.save()?;
            }

            3 => {
                config.app.unstable_ware = !config.app.unstable_ware;
                config.save()?;
            }

            4 => {
                let current = config.app.data_dir.to_string_lossy().to_string();
                let new_path = PathBuf::from(Input::new().with_prompt("New data folder location").default(current).interact_text()?.trim());

                if new_path == config.app.data_dir {
                    ui::pause("Same path, nothing changed.\nPress Enter...");
                } else if new_path.exists() && fs::read_dir(&new_path)?.next().is_some() {
                    ui::warn("Target folder exists and is not empty, aborting.");
                    ui::pause("Press Enter...");
                } else if Confirm::new().with_prompt(format!("Move data to \"{}\"?", new_path.display())).default(false).interact()? {
                    match file_utils::move_path(&config.app.data_dir, &new_path) {
                        Ok(()) => {
                            config.app.data_dir = new_path;
                            config.save()?;

                            ui::ok("Data folder moved!");
                        }

                        Err(e) => ui::err(&format!("Move failed, original data is safe: {e}"))
                    }

                    ui::pause("Press Enter...");
                }
            }

            5 => {
                SoftwareManager::new().cleanup_unused(config.servers.as_slice())?;

                ui::pause(format!("{}\nPress Enter...", " Software cache cleared. ".on_yellow().black().dimmed().bold()));
            }

            6 => open_folder(&config.app.data_dir.to_string_lossy()),

            7 => open_folder(&Config::config_dir().to_string_lossy()),

            _ => return Ok(())
        }
    }
}

async fn select_software(config: &mut Config, soft_manager: &SoftwareManager) -> Result<Option<(Software, String)>> {
    let labels = Software::menu_labels();

    let mut label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    label_refs.push("Back");

    let softare_sel = ui::menu("Software", &label_refs, 0)?;
    if softare_sel == label_refs.len() - 1 { // Back
        return Ok(None);
    }

    let software = Software::EVERYTHING[softare_sel].0;
    let mc_version = if software.auto_download() {
        ui::info("Fetching Minecraft versions...");

        match soft_manager.minecraft_releases(usize::MAX, config.app.unstable_ware, false).await {
            Ok(versions) => {
                let mut version_labels = versions.clone();
                version_labels.push("Back".into());

                let version_sel = ui::menu("Minecraft version", &version_labels, 0)?;
                if version_sel == version_labels.len() - 1 { // Back
                    return Ok(None);
                }

                versions[version_sel].clone()
            }

            Err(_) => Input::new().with_prompt("Minecraft version").interact_text()?
        }
    } else {
        Input::new().with_prompt("Minecraft version").interact_text()?
    };

    Ok(Some((software, mc_version)))
}

fn backup_menu(config: &mut Config, index: usize) -> Result<()> {
    let mut selected = 0;

    loop {
        ui::banner();

        println!(" {} {}", "Backups:".dimmed(), config.servers[index].name.bold().bright_white());
        println!();

        let backups = backup::list(config, &config.servers[index])?;
        let mut items = vec!["Create".to_string()];

        items.extend(backups.iter().map(|backup| {
            format!("{} ({})", backup.name, file_utils::format_size(backup.size))
        }));
        items.push("Back".into());

        if selected >= items.len() {
            selected = items.len() - 1;
        }

        let choice = ui::menu("Actions", &items, selected)?;

        selected = choice;

        if choice == 0 {
            ui::info("Compressing files...");

            let time = Instant::now();

            match backup::create(config, &config.servers[index]) {
                Ok(path) => ui::ok(&format!("Created: {} ({:.1}s)", path.file_name().unwrap_or_default().to_string_lossy(), time.elapsed().as_secs_f64())),
                Err(e) => ui::err(&format!("Failed: {e}"))
            }

            ui::pause("Press Enter...");
            continue;
        }

        if choice == items.len() - 1 {
            return Ok(());
        }

        backup_actions(config, index, &backups[choice - 1])?;
    }
}

fn backup_actions(config: &mut Config, index: usize, backup: &backup::Backup) -> Result<()> {
    loop {
        ui::banner();

        let server = &config.servers[index];

        println!(" {} {}", "Server:".dimmed(), server.name.bold().bright_white());
        println!(" {} {}", "Backup:".dimmed(), backup.name.bright_cyan());
        println!(" {} {}", "Size:".dimmed(), file_utils::format_size(backup.size));
        println!();

        match ui::menu("Actions", &["Restore", "Delete", "Back"], 0)? {
            0 => {
                if !Confirm::new().with_prompt("Restore this backup? Current server files will be replaced.").default(false).interact()? {
                    continue;
                }

                match backup::restore_backup(server, backup) {
                    Ok(()) => ui::ok("Backup restored."),
                    Err(e) => ui::err(&format!("Restore failed: {e}"))
                }

                ui::pause("Press Enter...");
            }

            1 => if Confirm::new().with_prompt("Delete this backup?").default(false).interact()? {
                backup::remove(backup)?;

                ui::ok("Backup deleted.");
                ui::pause("Press Enter...");

                return Ok(());
            }

            _ => return Ok(())
        }
    }
}

fn slugify(string: &str) -> String {
    string.to_lowercase().chars().map(|char| if char.is_alphanumeric() { char } else { '_' }).collect::<String>().split('_').filter(|it| !it.is_empty()).collect::<Vec<_>>().join("_")
}