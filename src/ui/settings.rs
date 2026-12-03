//! Task settings and application settings windows.

use crate::app::{App, app};
use crate::config::settings::{CaptureBackend, TrayClickAction};
use crate::config::{
    AfterCaptureTasks, AfterUploadTasks, ExternalAction, ImageFormat, RecorderBackend, TaskSettings,
};
use crate::upload::Category;
use adw::prelude::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

type Shared<T> = Rc<RefCell<T>>;

// ---------------------------------------------------------------------------------------------
// Row helpers bound to a shared settings value.
// ---------------------------------------------------------------------------------------------

pub fn switch<T: 'static>(
    s: &Shared<T>,
    title: &str,
    subtitle: &str,
    get: fn(&T) -> bool,
    set: fn(&mut T, bool),
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .active(get(&s.borrow()))
        .build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    let s = s.clone();
    row.connect_active_notify(move |r| set(&mut s.borrow_mut(), r.is_active()));
    row
}

pub fn entry<T: 'static>(
    s: &Shared<T>,
    title: &str,
    get: fn(&T) -> String,
    set: fn(&mut T, String),
) -> adw::EntryRow {
    let row = adw::EntryRow::builder()
        .title(title)
        .text(get(&s.borrow()))
        .build();
    let s = s.clone();
    row.connect_changed(move |r| set(&mut s.borrow_mut(), r.text().to_string()));
    row
}

pub fn spin<T: 'static>(
    s: &Shared<T>,
    title: &str,
    min: f64,
    max: f64,
    step: f64,
    get: fn(&T) -> f64,
    set: fn(&mut T, f64),
) -> adw::SpinRow {
    // Built from an adjustment rather than with_range: with_range rows ignore the text that
    // `crate::tools::zero_means` puts in place of 0.
    let row = adw::SpinRow::builder()
        .title(title)
        .adjustment(&gtk::Adjustment::new(
            get(&s.borrow()),
            min,
            max,
            step,
            step * 10.0,
            0.0,
        ))
        .build();
    if step < 1.0 {
        row.set_digits(1);
    }
    let s = s.clone();
    row.connect_value_notify(move |r| set(&mut s.borrow_mut(), r.value()));
    row
}

pub fn combo<T: 'static, V: PartialEq + Copy + 'static>(
    s: &Shared<T>,
    title: &str,
    options: &[(V, &str)],
    get: fn(&T) -> V,
    set: fn(&mut T, V),
) -> adw::ComboRow {
    let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&labels))
        .build();
    let values: Vec<V> = options.iter().map(|(v, _)| *v).collect();
    if let Some(i) = values.iter().position(|v| *v == get(&s.borrow())) {
        row.set_selected(i as u32);
    }
    let s = s.clone();
    row.connect_selected_notify(move |r| {
        if let Some(v) = values.get(r.selected() as usize) {
            set(&mut s.borrow_mut(), *v);
        }
    });
    row
}

fn group(title: &str, desc: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    if !desc.is_empty() {
        g.set_description(Some(desc));
    }
    g
}

fn page(title: &str, icon: &str) -> adw::PreferencesPage {
    adw::PreferencesPage::builder()
        .title(title)
        .icon_name(icon)
        .build()
}

const FORMATS: &[(ImageFormat, &str)] = &[
    (ImageFormat::Png, "PNG"),
    (ImageFormat::Jpeg, "JPEG"),
    (ImageFormat::Webp, "WebP"),
    (ImageFormat::Bmp, "BMP"),
    (ImageFormat::Gif, "GIF"),
    (ImageFormat::Tiff, "TIFF"),
];

fn destination_row(s: &Shared<TaskSettings>, cat: Category) -> adw::ComboRow {
    let list = crate::upload::destinations_for(cat, &app().config.borrow().uploaders);
    let names: Vec<&str> = list.iter().map(|(_, n)| n.as_str()).collect();
    let row = adw::ComboRow::builder()
        .title(cat.label())
        .model(&gtk::StringList::new(&names))
        .expression(crate::ui::string_expression())
        .enable_search(true)
        .build();
    let current = {
        let d = &s.borrow().destinations;
        match cat {
            Category::Image => d.image.clone(),
            Category::Text => d.text.clone(),
            Category::File => d.file.clone(),
            Category::UrlShortener => d.url_shortener.clone(),
            Category::UrlSharing => d.url_sharing.clone(),
        }
    };
    if let Some(i) = list.iter().position(|(id, _)| *id == current) {
        row.set_selected(i as u32);
    }
    let s = s.clone();
    let ids: Vec<String> = list.into_iter().map(|(id, _)| id).collect();
    let mark = |r: &adw::ComboRow, id: &str| {
        let a = app();
        let config = a.config.borrow();
        let cfg = &config.uploaders;
        let ok = crate::upload::resolve(id, cfg).is_none_or(|res| {
            let svc = res.service();
            svc.is_configured(&cfg.service(svc.id()))
        });
        r.set_subtitle(if ok {
            ""
        } else {
            "Not configured – set it up in Destinations"
        });
    };
    mark(&row, &current);
    row.connect_selected_notify(move |r| {
        let Some(id) = ids.get(r.selected() as usize).cloned() else {
            return;
        };
        mark(r, &id);
        let d = &mut s.borrow_mut().destinations;
        match cat {
            Category::Image => d.image = id,
            Category::Text => d.text = id,
            Category::File => d.file = id,
            Category::UrlShortener => d.url_shortener = id,
            Category::UrlSharing => d.url_sharing = id,
        }
    });
    row
}

fn flags_group<F: Clone + 'static>(
    s: &Shared<TaskSettings>,
    title: &str,
    labels: &'static [(&'static str, &'static str)],
    get: fn(&TaskSettings) -> &F,
    getf: fn(&F, &str) -> bool,
    set: fn(&mut TaskSettings, &str, bool),
) -> adw::PreferencesGroup {
    let g = group(title, "");
    for (id, label) in labels {
        let row = adw::SwitchRow::builder()
            .title(*label)
            .active(getf(get(&s.borrow()), id))
            .build();
        let s = s.clone();
        let id: &'static str = id;
        row.connect_active_notify(move |r| set(&mut s.borrow_mut(), id, r.is_active()));
        g.add(&row);
    }
    g
}

fn actions_group(s: &Shared<TaskSettings>) -> adw::PreferencesGroup {
    let g = group(
        "Actions",
        "Run external programs on the file (\"Perform actions\" task). $input = file path, $output = output path.",
    );
    let add = gtk::Button::from_icon_name("list-add-symbolic");
    add.add_css_class("flat");
    g.set_header_suffix(Some(&add));
    // Rows are tracked weakly and the rebuild refers to itself weakly: no Rc cycle through the
    // row signal handlers. `generation` changes whenever an action is removed, so rows built
    // before that (whose indices may be stale until the deferred rebuild) stop editing.
    let rows: Rc<RefCell<Vec<gtk::glib::WeakRef<adw::ExpanderRow>>>> = Rc::default();
    let generation: Rc<std::cell::Cell<u64>> = Rc::default();
    let r: Rc<dyn Fn()> = {
        let g = g.downgrade();
        let s = s.clone();
        crate::ui::self_ref_fn(move |me| {
            let Some(g) = g.upgrade() else { return };
            for row in rows.borrow_mut().drain(..) {
                if let Some(row) = row.upgrade() {
                    g.remove(&row);
                }
            }
            let built = generation.get();
            let count = s.borrow().actions.len();
            for i in 0..count {
                let a = s.borrow().actions[i].clone();
                let exp = adw::ExpanderRow::builder()
                    .title(
                        gtk::glib::markup_escape_text(if a.name.is_empty() {
                            "Action"
                        } else {
                            &a.name
                        })
                        .as_str(),
                    )
                    .subtitle(
                        gtk::glib::markup_escape_text(&format!("{} {}", a.command, a.args))
                            .as_str(),
                    )
                    .show_enable_switch(true)
                    .enable_expansion(a.enabled)
                    .build();
                // Apply `f` to this row's action if the list was not restructured since.
                let edit = {
                    let s = s.clone();
                    let generation = generation.clone();
                    Rc::new(move |f: &dyn Fn(&mut ExternalAction)| {
                        if generation.get() != built {
                            return;
                        }
                        if let Some(a) = s.borrow_mut().actions.get_mut(i) {
                            f(a);
                        }
                    })
                };
                {
                    let edit = edit.clone();
                    exp.connect_enable_expansion_notify(move |e| {
                        let v = e.enables_expansion();
                        edit(&|a| a.enabled = v);
                    });
                }
                let field = |title: &str, value: String, set: fn(&mut ExternalAction, String)| {
                    let row = adw::EntryRow::builder().title(title).text(value).build();
                    let edit = edit.clone();
                    row.connect_changed(move |r| {
                        let v = r.text().to_string();
                        edit(&|a| set(a, v.clone()));
                    });
                    row
                };
                exp.add_row(&field("Name", a.name.clone(), |a, v| a.name = v));
                exp.add_row(&field("Program", a.command.clone(), |a, v| a.command = v));
                exp.add_row(&field("Arguments", a.args.clone(), |a, v| a.args = v));
                exp.add_row(&field(
                    "Output extension (optional)",
                    a.output_extension.clone(),
                    |a, v| a.output_extension = v,
                ));
                let del = adw::ButtonRow::builder().title("Remove action").build();
                del.add_css_class("destructive-action");
                let s3 = s.clone();
                let generation = generation.clone();
                let rb = crate::ui::deferred(me);
                del.connect_activated(move |row| {
                    // The rebuild runs from idle; ignore further activations until then.
                    row.set_sensitive(false);
                    if generation.get() != built {
                        return;
                    }
                    let mut st = s3.borrow_mut();
                    if i < st.actions.len() {
                        st.actions.remove(i);
                        generation.set(built + 1);
                    }
                    drop(st);
                    rb();
                });
                exp.add_row(&del);
                g.add(&exp);
                rows.borrow_mut().push(exp.downgrade());
            }
        })
    };
    {
        let s = s.clone();
        let r = r.clone();
        add.connect_clicked(move |_| {
            s.borrow_mut().actions.push(ExternalAction {
                name: "New action".into(),
                enabled: true,
                ..Default::default()
            });
            r();
        });
    }
    r();
    g
}

/// All task settings pages for a shared TaskSettings value. `edited_later` is called after
/// edits that complete asynchronously (the image effects window), which may happen after the
/// settings dialog has been closed.
pub fn task_pages(
    s: &Shared<TaskSettings>,
    edited_later: Rc<dyn Fn()>,
) -> Vec<adw::PreferencesPage> {
    // Notifications and output ("General" is taken by Preferences).
    let general = page("Feedback", "preferences-system-notifications-symbolic");
    let g = group("Notifications", "");
    g.add(&switch(
        s,
        "Show notification after task",
        "",
        |t| t.show_notification,
        |t, v| t.show_notification = v,
    ));
    g.add(&switch(
        s,
        "Clicking the notification opens the URL",
        "Otherwise the file is opened",
        |t| t.notification_click_opens_url,
        |t, v| t.notification_click_opens_url = v,
    ));
    general.add(&g);
    let g = group("Output", "");
    g.add(&entry(
        s,
        "Screenshots folder override (empty = default)",
        |t| t.screenshots_folder.clone(),
        |t, v| t.screenshots_folder = v,
    ));
    general.add(&g);

    // Capture
    let cap = page("Capture", "camera-photo-symbolic");
    let g = group("Capture", "");
    g.add(&switch(
        s,
        "Show cursor in screenshots",
        "",
        |t| t.capture.show_cursor,
        |t, v| t.capture.show_cursor = v,
    ));
    g.add(&spin(
        s,
        "Capture delay (seconds)",
        0.0,
        60.0,
        0.5,
        |t| t.capture.delay_secs,
        |t, v| t.capture.delay_secs = v,
    ));
    g.add(&switch(
        s,
        "Play capture sound",
        "",
        |t| t.capture.play_sound,
        |t, v| t.capture.play_sound = v,
    ));
    cap.add(&g);
    let g = group("Region capture", "");
    g.add(&switch(
        s,
        "Freeze screen while selecting",
        "",
        |t| t.capture.freeze_screen,
        |t, v| t.capture.freeze_screen = v,
    ));
    g.add(&switch(
        s,
        "Detect windows",
        "Hover a window and click to capture it",
        |t| t.capture.region_detect_windows,
        |t, v| t.capture.region_detect_windows = v,
    ));
    g.add(&switch(
        s,
        "Show magnifier",
        "",
        |t| t.capture.region_show_magnifier,
        |t, v| t.capture.region_show_magnifier = v,
    ));
    g.add(&spin(
        s,
        "Magnifier zoom",
        2.0,
        32.0,
        1.0,
        |t| t.capture.region_magnifier_zoom as f64,
        |t, v| t.capture.region_magnifier_zoom = v as u32,
    ));
    g.add(&switch(
        s,
        "Show crosshair",
        "",
        |t| t.capture.region_show_crosshair,
        |t, v| t.capture.region_show_crosshair = v,
    ));
    g.add(&switch(
        s,
        "Show position and size info",
        "",
        |t| t.capture.region_show_info,
        |t, v| t.capture.region_show_info = v,
    ));
    g.add(&spin(
        s,
        "Background dim",
        0.0,
        1.0,
        0.05,
        |t| t.capture.region_shade_alpha,
        |t, v| t.capture.region_shade_alpha = v,
    ));
    cap.add(&g);
    let g = group("Scrolling capture", "");
    g.add(&spin(
        s,
        "Maximum frames",
        2.0,
        500.0,
        1.0,
        |t| t.capture.scrolling_max_frames as f64,
        |t, v| t.capture.scrolling_max_frames = v as u32,
    ));
    g.add(&spin(
        s,
        "Delay between frames (ms)",
        100.0,
        5000.0,
        50.0,
        |t| t.capture.scrolling_delay_ms as f64,
        |t, v| t.capture.scrolling_delay_ms = v as u64,
    ));
    cap.add(&g);
    let g = group("Auto capture", "");
    g.add(&spin(
        s,
        "Interval (seconds)",
        1.0,
        86400.0,
        1.0,
        |t| t.capture.auto_capture_interval_secs,
        |t, v| t.capture.auto_capture_interval_secs = v,
    ));
    g.add(&switch(
        s,
        "Repeat",
        "",
        |t| t.capture.auto_capture_repeat,
        |t, v| t.capture.auto_capture_repeat = v,
    ));
    cap.add(&g);
    let g = group("OCR", "Requires tesseract and its language data");
    g.add(&entry(
        s,
        "Language(s), e.g. eng or deu+eng",
        |t| t.capture.ocr_language.clone(),
        |t, v| t.capture.ocr_language = v,
    ));
    cap.add(&g);

    // Image
    let img = page("Image", "image-x-generic-symbolic");
    let g = group("Image format", "");
    g.add(&combo(
        s,
        "Format",
        FORMATS,
        |t| t.image.format,
        |t, v| t.image.format = v,
    ));
    g.add(&spin(
        s,
        "JPEG / WebP quality",
        1.0,
        100.0,
        1.0,
        |t| t.image.jpeg_quality as f64,
        |t, v| t.image.jpeg_quality = v as u8,
    ));
    let row = spin(
        s,
        "Use second format above size (KiB)",
        0.0,
        1_000_000.0,
        100.0,
        |t| t.image.image_size_limit_kb as f64,
        |t, v| t.image.image_size_limit_kb = v as u32,
    );
    crate::tools::zero_means(&row, "Off");
    g.add(&row);
    g.add(&combo(
        s,
        "Second format",
        FORMATS,
        |t| t.image.format2,
        |t, v| t.image.format2 = v,
    ));
    img.add(&g);
    let g = group("Thumbnail", "\"Save thumbnail image to file\" task");
    let row = spin(
        s,
        "Width",
        0.0,
        10000.0,
        10.0,
        |t| t.image.thumbnail_width as f64,
        |t, v| t.image.thumbnail_width = v as u32,
    );
    crate::tools::zero_means(&row, "Automatic");
    g.add(&row);
    let row = spin(
        s,
        "Height",
        0.0,
        10000.0,
        10.0,
        |t| t.image.thumbnail_height as f64,
        |t, v| t.image.thumbnail_height = v as u32,
    );
    crate::tools::zero_means(&row, "Automatic");
    g.add(&row);
    g.add(&entry(
        s,
        "File name suffix",
        |t| t.image.thumbnail_name_suffix.clone(),
        |t, v| t.image.thumbnail_name_suffix = v,
    ));
    img.add(&g);
    let g = group(
        "Effects",
        "Applied by the \"Add image effects / watermark\" task",
    );
    let btn = adw::ButtonRow::builder()
        .title("Configure image effects…")
        .build();
    {
        let s = s.clone();
        btn.connect_activated(move |_| {
            let preset = s.borrow().image.effects.clone();
            let sample = image::RgbaImage::from_fn(480, 300, |x, y| {
                image::Rgba([(x / 2) as u8, (y / 2) as u8, 180, 255])
            });
            let s = s.clone();
            let edited_later = edited_later.clone();
            crate::tools::effects::open_effects_window(&app().gtk, sample, preset, move |res| {
                if let Some((_, p)) = res {
                    s.borrow_mut().image.effects = p;
                    edited_later();
                }
            });
        });
    }
    g.add(&btn);
    img.add(&g);

    // Recording
    let rec = page("Recording", "media-record-symbolic");
    let g = group("Screen recorder", "");
    g.add(&combo(
        s,
        "Recorder",
        &[
            (RecorderBackend::Auto, "Automatic"),
            (RecorderBackend::WlScreenrec, "wl-screenrec"),
            (RecorderBackend::WfRecorder, "wf-recorder"),
            (RecorderBackend::GpuScreenRecorder, "gpu-screen-recorder"),
        ],
        |t| t.recording.backend,
        |t, v| t.recording.backend = v,
    ));
    g.add(&spin(
        s,
        "Frame rate",
        1.0,
        240.0,
        1.0,
        |t| t.recording.fps as f64,
        |t, v| t.recording.fps = v as u32,
    ));
    g.add(&entry(
        s,
        "Video file extension",
        |t| t.recording.video_extension.clone(),
        |t, v| t.recording.video_extension = v,
    ));
    g.add(&entry(
        s,
        "Codec (wf-recorder)",
        |t| t.recording.codec.clone(),
        |t, v| t.recording.codec = v,
    ));
    g.add(&switch(
        s,
        "Record audio",
        "",
        |t| t.recording.record_audio,
        |t, v| t.recording.record_audio = v,
    ));
    g.add(&switch(
        s,
        "Show cursor",
        "",
        |t| t.recording.show_cursor,
        |t, v| t.recording.show_cursor = v,
    ));
    g.add(&spin(
        s,
        "Start delay (seconds)",
        0.0,
        60.0,
        1.0,
        |t| t.recording.start_delay_secs as f64,
        |t, v| t.recording.start_delay_secs = v as u32,
    ));
    let row = spin(
        s,
        "Stop after (seconds)",
        0.0,
        36000.0,
        1.0,
        |t| t.recording.max_duration_secs as f64,
        |t, v| t.recording.max_duration_secs = v as u32,
    );
    crate::tools::zero_means(&row, "Never");
    g.add(&row);
    rec.add(&g);
    let g = group("GIF", "GIFs are encoded with ffmpeg (palettegen)");
    g.add(&spin(
        s,
        "GIF frame rate",
        1.0,
        50.0,
        1.0,
        |t| t.recording.gif_fps as f64,
        |t, v| t.recording.gif_fps = v as u32,
    ));
    let row = spin(
        s,
        "Maximum GIF width",
        0.0,
        4000.0,
        10.0,
        |t| t.recording.gif_width as f64,
        |t, v| t.recording.gif_width = v as u32,
    );
    crate::tools::zero_means(&row, "Original");
    g.add(&row);
    rec.add(&g);

    // Upload
    let up = page("Upload", "send-to-symbolic");
    let codes = crate::namepattern::CODES
        .iter()
        .map(|(c, d)| format!("{c} {d}"))
        .collect::<Vec<_>>()
        .join(" · ");
    let g = group("File naming", "");
    g.add(&entry(
        s,
        "Name pattern",
        |t| t.upload.name_pattern.clone(),
        |t, v| t.upload.name_pattern = v,
    ));
    g.add(&entry(
        s,
        "Name pattern for window captures",
        |t| t.upload.name_pattern_window.clone(),
        |t, v| t.upload.name_pattern_window = v,
    ));
    g.add(&switch(
        s,
        "Use name pattern for file uploads",
        "",
        |t| t.upload.file_upload_use_name_pattern,
        |t, v| t.upload.file_upload_use_name_pattern = v,
    ));
    g.add(&switch(
        s,
        "Replace problematic characters",
        "",
        |t| t.upload.replace_problematic_characters,
        |t, v| t.upload.replace_problematic_characters = v,
    ));
    let help = gtk::Label::builder()
        .label(codes)
        .wrap(true)
        .xalign(0.0)
        .margin_top(6)
        .build();
    help.add_css_class("caption");
    help.add_css_class("dim-label");
    g.add(&help);
    up.add(&g);
    let g = group(
        "Clipboard",
        "Variables: $result $url $shorturl $thumbnailurl $deletionurl $filename $filepath $folderpath",
    );
    g.add(&entry(
        s,
        "Clipboard text format",
        |t| t.upload.clipboard_format.clone(),
        |t, v| t.upload.clipboard_format = v,
    ));
    g.add(&switch(
        s,
        "Shorten URLs found in the clipboard upload",
        "",
        |t| t.upload.clipboard_url_shorten,
        |t, v| t.upload.clipboard_url_shorten = v,
    ));
    up.add(&g);
    let g = group("URL regex replace", "");
    g.add(&switch(
        s,
        "Enabled",
        "",
        |t| t.upload.url_regex_replace,
        |t, v| t.upload.url_regex_replace = v,
    ));
    g.add(&entry(
        s,
        "Pattern",
        |t| t.upload.url_regex_pattern.clone(),
        |t, v| t.upload.url_regex_pattern = v,
    ));
    g.add(&entry(
        s,
        "Replacement",
        |t| t.upload.url_regex_replacement.clone(),
        |t, v| t.upload.url_regex_replacement = v,
    ));
    up.add(&g);

    // Tasks & destinations
    let tasks = page("Tasks", "object-select-symbolic");
    let g = group("Destinations", "");
    for c in Category::ALL {
        g.add(&destination_row(s, *c));
    }
    tasks.add(&g);
    tasks.add(&flags_group(
        s,
        "After capture tasks",
        AfterCaptureTasks::LABELS,
        |t| &t.after_capture,
        |f, id| f.get(id),
        |t, id, v| t.after_capture.set(id, v),
    ));
    tasks.add(&flags_group(
        s,
        "After upload tasks",
        AfterUploadTasks::LABELS,
        |t| &t.after_upload,
        |f, id| f.get(id),
        |t, id, v| t.after_upload.set(id, v),
    ));

    let actions = page("Actions", "system-run-symbolic");
    actions.add(&actions_group(s));

    vec![tasks, general, cap, img, rec, up, actions]
}

/// Write the fields the user changed (`edited` compared to `initial`) into `current` and keep
/// everything else as it is now, so changes made elsewhere while a settings dialog was open
/// (tray menu, main window menus, jobs, imports) are not overwritten with stale values.
/// Nested structs are merged field by field; lists are replaced as a whole when changed.
pub fn merge_changes<T: Serialize + DeserializeOwned + Clone>(
    initial: &T,
    edited: &T,
    current: &T,
) -> T {
    let (Ok(i), Ok(e), Ok(mut c)) = (
        serde_json::to_value(initial),
        serde_json::to_value(edited),
        serde_json::to_value(current),
    ) else {
        return edited.clone();
    };
    merge_value(&i, &e, &mut c);
    serde_json::from_value(c).unwrap_or_else(|_| edited.clone())
}

fn merge_value(initial: &Value, edited: &Value, current: &mut Value) {
    if initial == edited {
        return;
    }
    match (initial, edited, current) {
        (Value::Object(i), Value::Object(e), Value::Object(c)) => {
            for (k, ev) in e {
                match (i.get(k), c.get_mut(k)) {
                    (Some(iv), Some(cv)) => merge_value(iv, ev, cv),
                    _ => {
                        c.insert(k.clone(), ev.clone());
                    }
                }
            }
        }
        (_, e, c) => *c = e.clone(),
    }
}

/// Edit the default task settings (`workflow = None`) or a workflow's settings.
pub fn open_task_settings(a: &App, workflow: Option<usize>) {
    let key = match workflow {
        Some(i) => format!("task-settings-{i}"),
        None => "task-settings".to_string(),
    };
    if crate::ui::present_existing(&key) {
        return;
    }
    // The workflow's job identifies the entry when writing back: if the list changed while the
    // dialog was open, a different workflow at the same index is not overwritten.
    let (initial, job) = {
        let cfg = a.config.borrow();
        match workflow {
            Some(i) => match cfg.hotkeys.hotkeys.get(i) {
                Some(h) => (h.task.clone(), Some(h.job)),
                None => return,
            },
            None => (cfg.app.default_task.clone(), None),
        }
    };
    let baseline = Rc::new(RefCell::new(initial.clone()));
    let s = Rc::new(RefCell::new(initial));
    // Write the changes made since the last commit back into the configuration.
    let commit: Rc<dyn Fn()> = {
        let s = s.clone();
        Rc::new(move || {
            let edited = s.borrow().clone();
            let mut base = baseline.borrow_mut();
            if *base == edited {
                return;
            }
            let a = app();
            {
                let mut cfg = a.config.borrow_mut();
                let target = match workflow {
                    Some(i) => match cfg.hotkeys.hotkeys.get_mut(i) {
                        Some(h) if Some(h.job) == job => &mut h.task,
                        _ => {
                            drop(cfg);
                            crate::notify::error(
                                "Workflow task settings not saved",
                                &format!("Workflow #{} was changed or removed meanwhile.", i + 1),
                            );
                            return;
                        }
                    },
                    None => &mut cfg.app.default_task,
                };
                *target = merge_changes(&base, &edited, target);
            }
            *base = edited;
            drop(base);
            a.save_config();
        })
    };
    let win = adw::PreferencesDialog::builder()
        .title(match workflow {
            Some(_) => "Workflow task settings",
            None => "Task settings",
        })
        .content_width(760)
        .content_height(720)
        .search_enabled(true)
        .build();
    // Edits that finish after the dialog was closed (image effects window) are committed too.
    for p in task_pages(&s, commit.clone()) {
        win.add(&p);
    }
    win.connect_closed(move |_| commit());
    crate::ui::register_dialog(&key, &win);
    win.present(crate::ui::parent_window().as_ref());
}

fn autostart_path() -> std::path::PathBuf {
    dirs::config_dir()
        .unwrap_or_default()
        .join("autostart")
        .join("waylandshot.desktop")
}

/// Quote one argument of a desktop entry `Exec` key (Desktop Entry spec, "The Exec key"):
/// arguments with reserved characters are double-quoted with `"`, `` ` ``, `$` and `\`
/// backslash-escaped; then the general string escaping doubles every backslash, and `%` is
/// written as `%%` since it introduces field codes.
fn desktop_exec_arg(arg: &str) -> String {
    const RESERVED: &[char] = &[
        ' ', '\t', '\n', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(',
        ')', '`',
    ];
    let quoted = if arg.is_empty() || arg.contains(RESERVED) {
        let mut q = String::from("\"");
        for c in arg.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                q.push('\\');
            }
            q.push(c);
        }
        q.push('"');
        q
    } else {
        arg.to_string()
    };
    let mut out = String::with_capacity(quoted.len());
    for c in quoted.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out
}

fn autostart_entry(exe: &str, icon: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=WaylandShot\nExec={} --background\nIcon={icon}\nX-GNOME-Autostart-enabled=true\n",
        desktop_exec_arg(exe)
    )
}

fn set_autostart(on: bool) {
    let p = autostart_path();
    if on {
        let exe = std::env::current_exe()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "waylandshot".into());
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(&p, autostart_entry(&exe, crate::config::app_icon_name()));
    } else {
        let _ = std::fs::remove_file(p);
    }
}

pub fn open_app_settings(a: &App) {
    const KEY: &str = "app-settings";
    if crate::ui::present_existing(KEY) {
        return;
    }
    let initial = a.config.borrow().app.clone();
    let s: Shared<crate::config::ApplicationConfig> = Rc::new(RefCell::new(initial.clone()));
    let win = adw::PreferencesDialog::builder()
        .title("Preferences")
        .content_width(720)
        .content_height(680)
        .build();

    let general = page("General", "applications-system-symbolic");
    let g = group("Startup and tray", "");
    let auto = adw::SwitchRow::builder()
        .title("Start on login")
        .active(autostart_path().exists())
        .build();
    auto.connect_active_notify(|r| set_autostart(r.is_active()));
    g.add(&auto);
    g.add(&switch(
        &s,
        "Show tray icon",
        "Requires a StatusNotifier host (Waybar, KDE, …); restart to apply",
        |c| c.show_tray,
        |c, v| c.show_tray = v,
    ));
    g.add(&combo(
        &s,
        "Tray icon click",
        &[
            (TrayClickAction::RectangleRegion, "Capture region"),
            (TrayClickAction::PrintScreen, "Capture entire screen"),
            (TrayClickAction::OpenMainWindow, "Open main window"),
            (TrayClickAction::Nothing, "Nothing"),
        ],
        |c| c.tray_left_click,
        |c, v| c.tray_left_click = v,
    ));
    g.add(&switch(
        &s,
        "Start minimized",
        "Do not show the main window on start",
        |c| c.start_minimized,
        |c, v| c.start_minimized = v,
    ));
    g.add(&switch(
        &s,
        "Keep running in the background",
        "Closing the window keeps hotkeys and tray active",
        |c| c.run_in_background,
        |c, v| c.run_in_background = v,
    ));
    general.add(&g);
    let g = group("Appearance", "");
    g.add(&combo(
        &s,
        "Theme",
        &[
            (None, "Follow system"),
            (Some(false), "Light"),
            (Some(true), "Dark"),
        ],
        |c| c.dark_mode,
        |c, v| c.dark_mode = v,
    ));
    general.add(&g);

    let paths = page("Paths", "folder-symbolic");
    let g = group("Screenshots", "");
    g.add(&entry(
        &s,
        "Screenshots folder",
        |c| c.screenshots_folder.clone(),
        |c, v| c.screenshots_folder = v,
    ));
    g.add(&entry(
        &s,
        "Sub folder pattern (e.g. %y-%mo)",
        |c| c.sub_folder_pattern.clone(),
        |c, v| c.sub_folder_pattern = v,
    ));
    let open_cfg = adw::ButtonRow::builder()
        .title("Open configuration folder")
        .build();
    open_cfg.connect_activated(|_| {
        crate::notify::open_uri(&crate::config::config_dir().to_string_lossy())
    });
    g.add(&open_cfg);
    paths.add(&g);

    let capture = page("Screen", "video-display-symbolic");
    let g = group(
        "Screen capture backend",
        &format!(
            "Detected desktop: {} · automatic backend: {}",
            crate::capture::Compositor::detect().name(),
            crate::capture::backend::Backend::detect().name()
        ),
    );
    g.add(&combo(
        &s,
        "Backend",
        &[
            (CaptureBackend::Auto, "Automatic"),
            (
                CaptureBackend::Grim,
                "grim (wlr-screencopy: Hyprland, Sway, …)",
            ),
            (CaptureBackend::Portal, "XDG desktop portal (KDE, GNOME, …)"),
            (CaptureBackend::Spectacle, "Spectacle (KDE)"),
            (CaptureBackend::GnomeScreenshot, "gnome-screenshot"),
        ],
        |c| c.capture_backend,
        |c, v| c.capture_backend = v,
    ));
    capture.add(&g);
    let g = group("Screen color picker", "");
    let formats: Vec<_> = crate::tools::color::ColorFormat::ALL
        .iter()
        .map(|f| (*f, f.label()))
        .collect();
    g.add(&combo(
        &s,
        "Copy colour as",
        &formats,
        |c| c.screen_color_format,
        |c, v| c.screen_color_format = v,
    ));
    capture.add(&g);
    let g = group("Hotkeys", "");
    g.add(&switch(
        &s,
        "Register hotkeys with the GlobalShortcuts portal",
        "KDE, Hyprland (xdg-desktop-portal-hyprland), GNOME",
        |c| c.register_portal_shortcuts,
        |c, v| c.register_portal_shortcuts = v,
    ));
    capture.add(&g);

    let upload = page("Network", "network-transmit-receive-symbolic");
    let g = group("Connection", "");
    g.add(&entry(
        &s,
        "Proxy (e.g. socks5://127.0.0.1:9050)",
        |c| c.proxy.clone(),
        |c, v| c.proxy = v,
    ));
    g.add(&spin(
        &s,
        "Upload timeout (seconds)",
        10.0,
        3600.0,
        10.0,
        |c| c.upload_timeout_secs as f64,
        |c, v| c.upload_timeout_secs = v as u64,
    ));
    g.add(&spin(
        &s,
        "Retry failed uploads",
        0.0,
        10.0,
        1.0,
        |c| c.retry_upload_count as f64,
        |c, v| c.retry_upload_count = v as u32,
    ));
    upload.add(&g);
    let g = group(
        "Secondary uploaders",
        "Used when the primary destination fails (comma-separated destination ids)",
    );
    g.add(&switch(
        &s,
        "Use secondary uploaders",
        "",
        |c| c.use_secondary_uploaders,
        |c, v| c.use_secondary_uploaders = v,
    ));
    g.add(&entry(
        &s,
        "Image",
        |c| c.secondary_image_uploaders.join(", "),
        |c, v| c.secondary_image_uploaders = split_list(&v),
    ));
    g.add(&entry(
        &s,
        "Text",
        |c| c.secondary_text_uploaders.join(", "),
        |c, v| c.secondary_text_uploaders = split_list(&v),
    ));
    g.add(&entry(
        &s,
        "File",
        |c| c.secondary_file_uploaders.join(", "),
        |c, v| c.secondary_file_uploaders = split_list(&v),
    ));
    upload.add(&g);

    let history = page("History", "document-open-recent-symbolic");
    let g = group("History", "");
    g.add(&switch(
        &s,
        "Save history",
        "",
        |c| c.history_save,
        |c, v| c.history_save = v,
    ));
    g.add(&spin(
        &s,
        "Maximum history items",
        10.0,
        1_000_000.0,
        100.0,
        |c| c.history_max_items as f64,
        |c, v| c.history_max_items = v as usize,
    ));
    g.add(&spin(
        &s,
        "Tasks shown in the main window",
        5.0,
        1000.0,
        5.0,
        |c| c.recent_tasks_count as f64,
        |c, v| c.recent_tasks_count = v as usize,
    ));
    history.add(&g);

    for p in [general, paths, capture, upload, history] {
        win.add(&p);
    }
    win.connect_closed(move |_| {
        let a = app();
        {
            let mut cfg = a.config.borrow_mut();
            // Only write what was changed here; keep values changed elsewhere while the
            // window was open (default task settings, last region, …).
            cfg.app = merge_changes(&initial, &*s.borrow(), &cfg.app);
        }
        a.save_config();
    });
    crate::ui::register_dialog(KEY, &win);
    win.present(crate::ui::parent_window().as_ref());
}

fn split_list(v: &str) -> Vec<String> {
    v.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_concurrent_changes() {
        let initial = TaskSettings::default();
        let mut edited = initial.clone();
        edited.destinations.image = "catbox".into();
        edited.capture.delay_secs = 3.0;
        // Changed elsewhere (tray / main window menu) while the dialog was open.
        let mut current = initial.clone();
        current.after_capture.upload_image_to_host = !initial.after_capture.upload_image_to_host;
        current.destinations.text = "hastebin".into();

        let merged = merge_changes(&initial, &edited, &current);
        assert_eq!(merged.destinations.image, "catbox");
        assert_eq!(merged.capture.delay_secs, 3.0);
        assert_eq!(merged.destinations.text, "hastebin");
        assert_eq!(
            merged.after_capture.upload_image_to_host,
            current.after_capture.upload_image_to_host
        );
    }

    #[test]
    fn merge_edit_wins_on_same_field_and_lists_replace() {
        let initial = TaskSettings::default();
        let mut edited = initial.clone();
        edited.destinations.image = "imgbb".into();
        edited.actions.clear();
        let mut current = initial.clone();
        current.destinations.image = "catbox".into();
        let merged = merge_changes(&initial, &edited, &current);
        assert_eq!(merged.destinations.image, "imgbb");
        assert!(merged.actions.is_empty());
    }

    #[test]
    fn merge_without_edits_returns_current() {
        let initial = TaskSettings::default();
        let mut current = initial.clone();
        current.show_notification = !initial.show_notification;
        assert_eq!(merge_changes(&initial, &initial, &current), current);
    }

    #[test]
    fn exec_arg_plain_path_unquoted() {
        assert_eq!(
            desktop_exec_arg("/usr/bin/waylandshot"),
            "/usr/bin/waylandshot"
        );
    }

    #[test]
    fn exec_arg_quotes_spaces_and_escapes() {
        assert_eq!(
            desktop_exec_arg("/home/me/My Apps/waylandshot"),
            "\"/home/me/My Apps/waylandshot\""
        );
        // `$` and `"` get one backslash inside quotes, which the string escaping doubles.
        assert_eq!(desktop_exec_arg("/a$b"), "\"/a\\\\$b\"");
        assert_eq!(desktop_exec_arg("/a\"b"), "\"/a\\\\\"b\"");
        // A literal backslash becomes four backslashes.
        assert_eq!(desktop_exec_arg("/a\\b"), "\"/a\\\\\\\\b\"");
        assert_eq!(desktop_exec_arg("/100%/x"), "/100%%/x");
    }

    #[test]
    fn autostart_entry_has_quoted_exec() {
        let e = autostart_entry("/opt/Wayland Shot/waylandshot", "waylandshot");
        assert!(e.contains("\nExec=\"/opt/Wayland Shot/waylandshot\" --background\n"));
    }
}
