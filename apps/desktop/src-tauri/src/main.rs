#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Desktop shell. The interface has no direct access to files, processes or the vault:
//! it can only call the commands below, and those talk to the local service.
use std::{fs, path::PathBuf, str::FromStr, sync::Mutex};

use openpeak_core::{
    api::default_home,
    error::{Code, Error, Result, err},
    vault::write_private,
};
use openpeak_daemon::Client;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;

const DEFAULT_KEYS: &str = "CmdOrCtrl+Shift+Space";

#[derive(Default)]
struct Keys(Mutex<(String, Option<String>)>);

fn service(method: &str, params: Value) -> Result<Value> {
    let program = std::env::current_exe()?.with_file_name("openpeak");
    Client::connect_or_start(&default_home()?, &program)?.call(method, params)
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error {
        code: Code::Internal,
        message: e.to_string(),
    }
}

/// One connection per call, so a slow request never blocks the others.
#[tauri::command]
async fn rpc(method: String, params: Value) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || service(&method, params))
        .await
        .map_err(failed)?
}

/// Shows a conversation's folder. The path comes from the service, never from the interface.
#[tauri::command]
async fn reveal(app: AppHandle, id: i64) -> Result<()> {
    let c = rpc("conversation.resume".into(), json!({"id": id})).await?;
    match c["cwd"].as_str().map(PathBuf::from) {
        Some(p) if p.is_dir() => app.opener().reveal_item_in_dir(p).map_err(failed),
        _ => err(Code::NotFound, "The folder no longer exists"),
    }
}

#[tauri::command]
async fn export_conversation(app: AppHandle, id: i64) -> Result<Option<PathBuf>> {
    let text = rpc("conversation.export".into(), json!({"id": id})).await?;
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name("conversation.md")
            .add_filter("Markdown", &["md"])
            .blocking_save_file()
    });
    let Some(path) = picked.await.map_err(failed)? else {
        return Ok(None);
    };
    let path = path.into_path().map_err(failed)?;
    fs::write(&path, text["markdown"].as_str().unwrap_or_default())?;
    Ok(Some(path))
}

fn keys_file() -> Result<PathBuf> {
    Ok(default_home()?.join("shortcut"))
}

fn register(app: &AppHandle, keys: &str) -> Result<()> {
    let s = Shortcut::from_str(keys).or_else(|_| err(Code::InvalidInput, "Write a shortcut such as CmdOrCtrl+Shift+Space"))?;
    if s.mods.is_empty() {
        return err(Code::InvalidInput, "Include a key such as Cmd, Ctrl or Option");
    }
    app.global_shortcut()
        .on_shortcut(s, |app, _, e| {
            if e.state == ShortcutState::Pressed
                && let Some(w) = app.get_webview_window("main")
            {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
                let _ = app.emit("open-search", ());
            }
        })
        .or_else(|_| {
            err(
                Code::Conflict,
                "Another app already uses this shortcut. Choose a different one.",
            )
        })
}

#[tauri::command]
fn get_shortcut(keys: State<Keys>) -> Value {
    let k = keys.0.lock().unwrap_or_else(|e| e.into_inner());
    json!({"keys": k.0, "error": k.1})
}

#[tauri::command]
fn set_shortcut(app: AppHandle, state: State<Keys>, keys: String) -> Result<()> {
    let mut k = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if k.0 == keys && k.1.is_none() {
        return Ok(());
    }
    // The old shortcut is released only once the new one works.
    register(&app, &keys)?;
    if k.1.is_none() {
        let _ = app.global_shortcut().unregister(k.0.as_str());
    }
    write_private(&keys_file()?, keys.as_bytes())?;
    *k = (keys, None);
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(Keys::default())
        .invoke_handler(tauri::generate_handler![
            rpc,
            reveal,
            export_conversation,
            get_shortcut,
            set_shortcut
        ])
        .setup(|app| {
            let keys = keys_file()
                .ok()
                .and_then(|f| fs::read_to_string(f).ok())
                .unwrap_or_else(|| DEFAULT_KEYS.into());
            let error = register(app.handle(), &keys).err().map(|e| e.message);
            *app.state::<Keys>().0.lock().unwrap_or_else(|e| e.into_inner()) = (keys, error);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("OpenPeak could not start");
}
