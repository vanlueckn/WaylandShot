//! Interactive prompts for uploaders running on worker threads (Jira "ask for issue", e-mail
//! "ask for recipient", custom uploader `{prompt:}` / `{select:}`). The dialog runs on the GTK
//! main thread while the worker blocks waiting for the answer.

use super::UploadContext;
use adw::prelude::*;
use gtk::glib;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

/// Add dialog-backed `prompt` / `select` callbacks to an upload context. Cancelling a dialog
/// cancels the upload (so it is neither retried nor asked again).
pub fn with_dialogs(ctx: UploadContext) -> UploadContext {
    let cancel = ctx.cancelled.clone();
    let cancel2 = ctx.cancelled.clone();
    UploadContext {
        prompt: Some(Arc::new(move |title: &str, default: &str| {
            let (title, default) = (title.to_string(), default.to_string());
            answer(
                &cancel,
                ask_on_main_thread(move || text_dialog(title, default)),
            )
        })),
        select: Some(Arc::new(move |options: &[String]| {
            let options = options.to_vec();
            answer(&cancel2, ask_on_main_thread(move || select_dialog(options)))
        })),
        ..ctx
    }
}

/// `Some(None)` (dialog cancelled) cancels the upload; `None` (no dialog possible) does not.
fn answer(cancel: &AtomicBool, r: Option<Option<String>>) -> Option<String> {
    if matches!(r, Some(None)) {
        cancel.store(true, Ordering::Relaxed);
    }
    r.flatten()
}

/// Run the dialog future `f` on the GTK main thread and block until it answers. Returns `None`
/// when no dialog can be shown, e.g. when called on the main thread itself (blocking there
/// would deadlock).
fn ask_on_main_thread<F, Fut>(f: F) -> Option<Option<String>>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = Option<String>> + 'static,
{
    let main = glib::MainContext::default();
    if main.is_owner() {
        log::warn!("Upload prompt requested on the main thread; using the default");
        return None;
    }
    let (tx, rx) = mpsc::channel();
    main.invoke(move || {
        glib::MainContext::default().spawn_local(async move {
            let _ = tx.send(f().await);
        });
    });
    rx.recv().ok()
}

fn dialog(heading: &str, child: &impl IsA<gtk::Widget>) -> adw::AlertDialog {
    let d = adw::AlertDialog::new(Some(heading), None);
    d.set_extra_child(Some(child));
    d.add_responses(&[("cancel", "Cancel"), ("ok", "OK")]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    d
}

async fn text_dialog(title: String, default: String) -> Option<String> {
    let entry = gtk::Entry::builder()
        .text(&default)
        .activates_default(true)
        .build();
    let d = dialog(&title, &entry);
    let r = d.choose_future(crate::ui::parent_window().as_ref()).await;
    (r == "ok").then(|| entry.text().to_string())
}

async fn select_dialog(options: Vec<String>) -> Option<String> {
    let strs: Vec<&str> = options.iter().map(String::as_str).collect();
    let dd = gtk::DropDown::from_strings(&strs);
    let d = dialog("Select a value", &dd);
    let r = d.choose_future(crate::ui::parent_window().as_ref()).await;
    if r != "ok" {
        return None;
    }
    options.get(dd.selected() as usize).cloned()
}
